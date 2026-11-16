//! Réception côté client (absent du serveur, qui n'a pas besoin d'Opus).

use crate::{FRAME, MAX_OPUS, RATE};

const SLOTS: usize = 32;
const MAX_TARGET: usize = 8;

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
    playing: bool,
    pub target: usize,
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
            playing: false,
            target: 1,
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
        match self.next {
            Some(n) if (seq.wrapping_sub(n) as i32) < 0 => {
                // Arrived after we concealed it: the network jitters more than our buffer.
                self.target = (self.target + 1).min(MAX_TARGET);
                self.calm = 0;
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

    /// Adds this speaker's audio to `out` (mono, 48 kHz).
    pub fn mix_into(&mut self, out: &mut [f32]) {
        for o in out {
            if self.pos == self.avail && !self.next_frame() {
                return;
            }
            *o += self.pcm[self.pos];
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
            if self.calm >= 5 && self.target > 1 {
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
            r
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
                    .map(|i| ((k * FRAME + i) as f32 * 440.0 * 6.283 / RATE as f32).sin() * 0.5)
                    .collect();
                let mut out = [0; MAX_OPUS];
                let n = enc.encode_float(&f, &mut out).unwrap();
                out[..n].to_vec()
            })
            .collect()
    }

    fn pull(sp: &mut Speaker) -> f32 {
        let mut out = [0.0; FRAME];
        sp.mix_into(&mut out);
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
}
