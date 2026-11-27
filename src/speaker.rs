//! Réception côté client (absent du serveur, qui n'a pas besoin d'Opus).

use crate::{FRAME, MAX_OPUS, RATE};

const SLOTS: usize = 32;
const MAX_TARGET: usize = 8;
/// Longest wait for a player's video (`set_floor`), in packets: with MAX_TARGET, within SLOTS.
const MAX_FLOOR: usize = 20;

#[derive(Clone, Copy)]
struct Slot {
    seen: Option<u32>,
    len: usize,
    data: [u8; MAX_OPUS],
}

/// Adaptive jitter buffer for one speaker, holding Opus packets (not audio) and decoding
/// just in time in the audio thread, so a missing packet is concealed exactly when it is needed.
/// Depth starts at 1 packet (10 ms), grows when a packet arrives too late, shrinks back after 5 s
/// without lateness, and slack nobody needed for 1 s is dropped so latency never creeps up.
pub struct Speaker {
    decoder: opus::Decoder,
    slots: [Slot; SLOTS],
    next: Option<u32>, // None = idle, resync on the next packet
    /// Highest sequence number received: anything a whole buffer older is a replay.
    newest: Option<u32>,
    playing: bool,
    pub target: usize,
    /// The least `target` goes down to: 1, or the wait for this player's video (set_floor).
    floor: usize,
    concealed: u32,
    pcm: [f32; FRAME],
    pos: usize,
    avail: usize,
    frames: u32,
    low: usize,
    calm: u32,
}

impl Speaker {
    pub fn new() -> opus::Result<Self> {
        Ok(Speaker {
            decoder: opus::Decoder::new(RATE, opus::Channels::Mono)?,
            slots: [Slot {
                seen: None,
                len: 0,
                data: [0; MAX_OPUS],
            }; SLOTS],
            next: None,
            newest: None,
            playing: false,
            target: 1,
            floor: 1,
            concealed: 0,
            pcm: [0.0; FRAME],
            pos: 0,
            avail: 0,
            frames: 0,
            low: usize::MAX,
            calm: 0,
        })
    }

    pub fn push(&mut self, seq: u32, opus: &[u8]) {
        let slot = seq as usize % SLOTS;
        if self.slots[slot].seen == Some(seq) || opus.len() > MAX_OPUS {
            return; // the copy from the other path already arrived
        }
        // Encryption proves a packet belongs to the call, not that it is new: someone on the
        // network could record packets and send them again, to replay old words or inflate the
        // buffer. Those within the window are caught as duplicates just above, older ones here.
        match self.newest {
            Some(m) if seq.wrapping_sub(m) as i32 <= -(SLOTS as i32) => return,
            Some(m) if (seq.wrapping_sub(m) as i32) < 0 => {}
            _ => self.newest = Some(seq),
        }
        match self.next {
            Some(n) if (seq.wrapping_sub(n) as i32) < 0 => {
                // Arrived after we concealed it: the network jitters more than our buffer.
                self.target = (self.target + 1).min(self.floor + MAX_TARGET);
                self.calm = 0;
                // Marked as seen (nothing to play) so a replayed copy is a duplicate, not another
                // late packet. The slot holds nothing newer: that would have made this one too old.
                self.slots[slot].seen = Some(seq);
                self.slots[slot].len = 0;
                return;
            }
            Some(n) if seq.wrapping_sub(n) < SLOTS as u32 => {}
            _ => {
                self.next = Some(seq);
                self.playing = false;
            }
        }
        self.slots[slot] = Slot {
            seen: Some(seq),
            len: opus.len(),
            data: [0; MAX_OPUS],
        };
        self.slots[slot].data[..opus.len()].copy_from_slice(opus);
    }

    /// Plays at least `packets` late (10 ms each), so this voice waits for the same player's
    /// video and both stay in sync; 0 or 1: as soon as it can (voice only). Their video starting,
    /// playback pauses once until that much is there; later changes wait for the next pause in
    /// their talk (small ones are ignored); lowered, the extra goes 10 ms a second (unheard).
    pub fn set_floor(&mut self, packets: usize) {
        let floor = packets.clamp(1, MAX_FLOOR);
        if floor == self.floor || (floor > 1 && self.floor > 1 && floor.abs_diff(self.floor) < 3) {
            return;
        }
        if self.floor == 1 && floor > self.target {
            self.playing = false;
        }
        self.target = if floor < self.floor { floor } else { self.target.max(floor) };
        self.floor = floor;
    }

    /// Adds this speaker's audio to `out` (mono, 48 kHz), times `gain` (their volume).
    pub fn mix_into(&mut self, out: &mut [f32], gain: f32) {
        for o in out {
            // `>=`: a frame that decoded to nothing (avail 0) must not be read past its end.
            if self.pos >= self.avail && !self.next_frame() {
                return;
            }
            *o += self.pcm[self.pos] * gain;
            self.pos += 1;
        }
    }

    fn has(&self, seq: u32) -> bool {
        let s = &self.slots[seq as usize % SLOTS];
        s.seen == Some(seq) && s.len > 0
    }

    fn next_frame(&mut self) -> bool {
        let Some(mut n) = self.next else { return false };
        let depth = (0..SLOTS as u32)
            .filter(|&i| self.has(n.wrapping_add(i)))
            .count();
        if !self.playing {
            if depth < self.target {
                return false;
            }
            self.playing = true;
        }
        self.low = self.low.min(depth);
        self.frames += 1;
        if self.frames == 100 {
            if self.low > self.target && self.has(n) {
                self.slots[n as usize % SLOTS].len = 0; // drop 10 ms of unused slack
                n = n.wrapping_add(1);
            }
            self.calm += 1;
            if self.calm >= 5 && self.target > self.floor {
                self.target -= 1;
                self.calm = 0;
            }
            self.frames = 0;
            self.low = usize::MAX;
        }
        let decoded = if self.has(n) {
            self.concealed = 0;
            let s = &mut self.slots[n as usize % SLOTS];
            let r = self
                .decoder
                .decode_float(&s.data[..s.len], &mut self.pcm, false);
            s.len = 0;
            // Undecodable (e.g. a 20 ms frame from another version): concealed like a lost one.
            r.or_else(|_| self.decoder.decode_float(&[], &mut self.pcm, false))
        } else if self.has_after(n) || self.concealed < 3 {
            // Lost or late: Opus synthesizes the missing 10 ms now instead of leaving a hole.
            self.concealed += 1;
            self.decoder.decode_float(&[], &mut self.pcm, false)
        } else {
            // Nothing for 30 ms: the speaker stopped talking.
            self.next = None;
            self.playing = false;
            self.concealed = 0;
            return false;
        };
        self.next = Some(n.wrapping_add(1));
        self.avail = decoded.unwrap_or(0).min(FRAME);
        self.pos = 0;
        true
    }

    fn has_after(&self, n: u32) -> bool {
        (1..SLOTS as u32).any(|i| self.has(n.wrapping_add(i)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real Opus packets of a 440 Hz tone.
    fn tone(count: usize) -> Vec<Vec<u8>> {
        let mut enc =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay).unwrap();
        (0..count)
            .map(|k| {
                let f: Vec<f32> = (0..FRAME)
                    .map(|i| {
                        ((k * FRAME + i) as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin()
                            * 0.5
                    })
                    .collect();
                let mut out = [0; MAX_OPUS];
                let n = enc.encode_float(&f, &mut out).unwrap();
                out[..n].to_vec()
            })
            .collect()
    }

    fn pull(sp: &mut Speaker) -> f32 {
        let mut out = [0.0; FRAME];
        sp.mix_into(&mut out, 1.0);
        out.iter().map(|x| x.abs()).sum()
    }

    #[test]
    fn jitter_buffer_plays_dedups_conceals_adapts_and_idles() {
        let p = tone(10);
        let mut sp = Speaker::new().unwrap();
        // Both paths deliver: duplicates are ignored, playback starts after 1 packet.
        sp.push(0, &p[0]);
        sp.push(0, &p[0]);
        assert!(pull(&mut sp) > 0.0);
        // Packet 1 is missing while 2 is here: concealed, playback continues.
        sp.push(2, &p[2]);
        assert!(pull(&mut sp) > 0.0);
        assert_eq!(sp.target, 1);
        // 1 shows up after its turn: buffer grows to absorb that jitter.
        sp.push(1, &p[1]);
        assert_eq!(sp.target, 2);
        assert!(pull(&mut sp) > 0.0);
        // Speaker stops: a few concealed frames fade out, then silence and resync.
        for _ in 0..3 {
            pull(&mut sp);
        }
        assert_eq!(pull(&mut sp), 0.0);
        assert!(sp.next.is_none());
        sp.push(3, &p[3]);
        sp.push(4, &p[4]);
        assert!(pull(&mut sp) > 0.0);
    }

    /// With a video to wait for, the voice starts that much later; without, at once again.
    #[test]
    fn floor_delays_the_voice() {
        let packets = tone(40);
        let mut sp = Speaker::new().unwrap();
        sp.set_floor(6);
        for (seq, p) in packets.iter().enumerate().take(5) {
            sp.push(seq as u32, p);
        }
        assert_eq!(pull(&mut sp), 0.0); // 5 packets: still waiting for the 6th
        sp.push(5, &packets[5]);
        assert!(pull(&mut sp) > 0.0);
        sp.set_floor(0);
        assert_eq!(sp.target, 1);
    }

    fn depth(sp: &Speaker) -> usize {
        let n = sp.next.unwrap();
        (0..SLOTS as u32)
            .filter(|&i| sp.has(n.wrapping_add(i)))
            .count()
    }

    /// Latency must come back down once the network is calm: target 1 packet, no idle slack.
    #[test]
    fn jitter_buffer_shrinks_back() {
        let p = tone(10);
        let mut sp = Speaker::new().unwrap();
        // One late packet: the buffer grows to 2 packets (see the test above).
        sp.push(0, &p[0]);
        pull(&mut sp);
        sp.push(2, &p[2]);
        pull(&mut sp);
        sp.push(1, &p[1]);
        assert_eq!(sp.target, 2);
        // Then 2 extra packets of slack, and 6 s of steady arrival, one packet per frame played.
        sp.push(3, &p[3]);
        sp.push(4, &p[4]);
        for seq in 5..605 {
            sp.push(seq, &p[seq as usize % 10]);
            assert!(pull(&mut sp) > 0.0, "gap at {seq}");
        }
        assert_eq!(sp.target, 1);
        assert_eq!(depth(&sp), 0, "unneeded slack kept");
    }

    /// A packet the decoder rejects (here 20 ms, too big for our 10 ms frames) is concealed,
    /// instead of reading past the decoded audio and crashing the audio thread.
    #[test]
    fn undecodable_packet_is_concealed() {
        let mut enc =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay).unwrap();
        let mut big = [0; MAX_OPUS];
        let n = enc.encode_float(&[0.1; 2 * FRAME], &mut big).unwrap();
        let p = tone(3);
        let mut sp = Speaker::new().unwrap();
        sp.push(0, &big[..n]);
        sp.push(1, &p[1]);
        pull(&mut sp);
        assert!(pull(&mut sp) > 0.0); // the next packet plays normally
    }

    #[test]
    fn replayed_packets_are_ignored() {
        let p = tone(10);
        let mut sp = Speaker::new().unwrap();
        sp.push(40, &p[0]);
        pull(&mut sp);
        // 41 arrives late once (buffer grows), then sent again and again: counted once.
        sp.push(42, &p[2]);
        pull(&mut sp);
        for _ in 0..7 {
            sp.push(41, &p[1]);
        }
        assert_eq!(sp.target, 2);
        // A recorded old packet sent again while the speaker talks: not taken for a late one.
        sp.push(5, &p[1]);
        assert_eq!(sp.target, 2);
        // Nor replayed once the speaker went quiet.
        for _ in 0..5 {
            pull(&mut sp);
        }
        assert!(sp.next.is_none());
        sp.push(6, &p[2]);
        assert_eq!(pull(&mut sp), 0.0);
        assert!(sp.next.is_none());
    }
}
