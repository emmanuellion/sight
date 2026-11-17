//! Appel vocal côté client, partagé par le client terminal et l'appli Android.

use crate::*;
use chacha20poly1305::ChaCha20Poly1305;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, DeviceId, ErrorKind, SampleFormat, StreamConfig, SupportedBufferSize,
    SupportedStreamConfigRange,
};
use nnnoiseless::DenoiseState;
use std::{
    collections::{HashMap, hash_map::Entry},
    error::Error,
    net::{SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// Voice gate stays open 300 ms after the last loud frame so word endings are not cut.
const HANG_FRAMES: u32 = 30;
/// Short, so the receive thread notices the hang-up.
const RECV_TIMEOUT: Duration = Duration::from_millis(500);
/// After the server forgot us: how long to try rejoining before the call is over.
const REJOIN_FOR: Duration = Duration::from_secs(5);

type Speakers = Arc<Mutex<HashMap<[u8; 8], Speaker>>>;

/// What the audio callbacks and the network thread share. It outlives a device switch,
/// so the packet sequence continues and other players hear no gap.
struct Shared {
    sock: UdpSocket,
    server: SocketAddr,
    cipher: ChaCha20Poly1305,
    id: [u8; 8],
    seq: AtomicU32,
    /// Loudest frame RMS since the last `take_level`, as f32 bits (non-negative floats order like their bits).
    level: AtomicU32,
    /// Voice gate threshold (RMS), as f32 bits.
    threshold: AtomicU32,
    talking: AtomicBool,
    /// Mic muted: nothing is sent, but the level still shows, so the player sees the mic works.
    muted: AtomicBool,
    /// Sound off: voice is still received and decoded (buffers stay in step), just not played.
    deafened: AtomicBool,
    /// Audio glitches (WASAPI discontinuities, overloads), counted rather than printed.
    glitches: AtomicU32,
    peers: Mutex<Vec<SocketAddr>>,
    stop: AtomicBool,
    /// The server stopped answering: restarted with a new invite, or unreachable.
    lost: AtomicBool,
    /// The server forgot us (network drop) and we are rejoining: the peer list is empty meanwhile.
    reconnecting: AtomicBool,
    /// Last failure of the mic [0] and output [1] streams (e.g. headset unplugged): that stream
    /// is dead until it is rebuilt.
    failed: [Mutex<Option<String>>; 2],
}

impl Shared {
    fn new(
        sock: UdpSocket,
        server: SocketAddr,
        voice: &Key,
        peers: Vec<SocketAddr>,
        threshold: f32,
    ) -> Shared {
        Shared {
            sock,
            server,
            cipher: cipher(voice),
            id: random(),
            seq: AtomicU32::new(0),
            level: AtomicU32::new(0),
            threshold: AtomicU32::new(threshold.to_bits()),
            talking: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            glitches: AtomicU32::new(0),
            peers: Mutex::new(peers),
            stop: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            reconnecting: AtomicBool::new(false),
            failed: Default::default(),
        }
    }
}

/// A running call; dropping it hangs up (the server forgets us after its member timeout).
pub struct Session {
    shared: Arc<Shared>,
    speakers: Speakers,
    input: cpal::Stream,
    output: cpal::Stream,
    /// Devices in use, mic [0] and output [1], so `recover` tries the dead one last.
    devices: [Option<DeviceId>; 2],
    next_try: [Instant; 2],
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
    }
}

impl Session {
    pub fn start(
        invite: &str,
        mic: &cpal::Device,
        out: &cpal::Device,
        threshold: f32,
    ) -> Result<Session, Box<dyn Error>> {
        let (server, secret) =
            parse_invite(invite).ok_or("invitation mal formée (attendu : ip:port/clé)")?;
        let (auth, voice) = derive(&secret);
        let server: SocketAddr = server
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.next())
            .ok_or("adresse du serveur introuvable")?;
        let sock = UdpSocket::bind(if server.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        voice_priority(&sock);

        let first_peers = join(&sock, server, &auth, Duration::from_secs(5))
            .ok_or("invitation invalide ou serveur injoignable")?;
        sock.set_read_timeout(Some(RECV_TIMEOUT))?;
        let rx = sock.try_clone()?;
        let shared = Arc::new(Shared::new(sock, server, &voice, first_peers, threshold));
        let speakers = Speakers::default();
        let input = build_input(mic, &shared)?;
        let output = build_output(out, &speakers, &shared)?;

        let (sh, mix) = (shared.clone(), speakers.clone());
        std::thread::spawn(move || receive(rx, &sh, &auth, &mix));

        Ok(Session {
            shared,
            speakers,
            input,
            output,
            devices: [mic.id().ok(), out.id().ok()],
            next_try: [Instant::now(); 2],
        })
    }

    /// Switches microphone mid-call; on error the previous one keeps working.
    pub fn set_mic(&mut self, mic: &cpal::Device) -> Result<(), Box<dyn Error>> {
        self.input = build_input(mic, &self.shared)?;
        *self.shared.failed[0].lock().unwrap() = None;
        self.devices[0] = mic.id().ok();
        Ok(())
    }

    /// Switches speakers/headphones mid-call; on error the previous ones keep working.
    pub fn set_output(&mut self, out: &cpal::Device) -> Result<(), Box<dyn Error>> {
        self.output = build_output(out, &self.speakers, &self.shared)?;
        *self.shared.failed[1].lock().unwrap() = None;
        self.devices[1] = out.id().ok();
        Ok(())
    }

    /// A device failure nothing could replace yet, e.g. "micro : device not available".
    pub fn audio_error(&self) -> Option<String> {
        let [mic, out] = &self.shared.failed;
        mic.lock()
            .unwrap()
            .clone()
            .or_else(|| out.lock().unwrap().clone())
    }

    /// Moves a dead mic (`input`) or output stream (device unplugged, driver reset…) to the system
    /// default, else to the first other device that opens, the dead one last. Returns the device
    /// now in use, None if nothing changed. Retried every 2 s while nothing opens, so a headset
    /// plugged back in is picked up. Cheap when nothing failed: call it as often as the display.
    pub fn recover(&mut self, input: bool) -> Option<cpal::Device> {
        let side = !input as usize;
        if self.shared.failed[side].lock().unwrap().is_none()
            || Instant::now() < self.next_try[side]
        {
            return None;
        }
        self.next_try[side] = Instant::now() + Duration::from_secs(2);
        let host = cpal::default_host();
        let all = if input {
            host.input_devices().ok()
        } else {
            host.output_devices().ok()
        };
        let mut candidates: Vec<_> = default_device(input)
            .into_iter()
            .chain(all.into_iter().flatten())
            .collect();
        let dead = self.devices[side].clone();
        candidates.sort_by_key(|d| d.id().ok() == dead); // stable: default stays first
        candidates.into_iter().find(|d| {
            if input {
                self.set_mic(d).is_ok()
            } else {
                self.set_output(d).is_ok()
            }
        })
    }

    pub fn take_level(&self) -> f32 {
        f32::from_bits(self.shared.level.swap(0, Relaxed))
    }

    pub fn set_threshold(&self, t: f32) {
        self.shared.threshold.store(t.to_bits(), Relaxed);
    }

    /// Mic on/off. Lasts until hang-up, across device switches.
    pub fn set_muted(&self, on: bool) {
        self.shared.muted.store(on, Relaxed);
    }

    pub fn muted(&self) -> bool {
        self.shared.muted.load(Relaxed)
    }

    /// Hearing the others on/off. Lasts until hang-up, across device switches.
    pub fn set_deafened(&self, on: bool) {
        self.shared.deafened.store(on, Relaxed);
    }

    pub fn deafened(&self) -> bool {
        self.shared.deafened.load(Relaxed)
    }

    pub fn talking(&self) -> bool {
        self.shared.talking.load(Relaxed)
    }

    /// True once the server stopped answering; the call is over, start a new one.
    pub fn lost(&self) -> bool {
        self.shared.lost.load(Relaxed)
    }

    /// Rejoining after a network drop (up to 5 s): show it instead of the player count.
    pub fn reconnecting(&self) -> bool {
        self.shared.reconnecting.load(Relaxed)
    }

    pub fn glitches(&self) -> u32 {
        self.shared.glitches.load(Relaxed)
    }

    /// Players in the call, us included. Follows the server's list: a newcomer shows up
    /// within a keepalive (2 s), a departure after the server's member timeout (6 s).
    pub fn players(&self) -> usize {
        self.shared.peers.lock().unwrap().len() + 1
    }
}

/// The system's default mic (`input`) or output.
pub fn default_device(input: bool) -> Option<cpal::Device> {
    let host = cpal::default_host();
    if input {
        host.default_input_device()
    } else {
        host.default_output_device()
    }
}

/// Receive thread: peer list updates from the server, voice from peers or relay.
/// Keepalives go out from the same thread.
fn receive(rx: UdpSocket, sh: &Shared, auth: &Key, mix: &Speakers) {
    let mut buf = [0; 1500];
    let (mut last_keepalive, mut last_peers) = (Instant::now(), Instant::now());
    while !sh.stop.load(Relaxed) {
        // The server answers every keepalive. Silence means it forgot us: a network drop (Wi-Fi,
        // phone switching to 4G…), or a revoked invite. Stop the direct traffic first, or a kicked
        // player keeps hearing us, then rejoin with the same invite: only a revoked one fails.
        if last_peers.elapsed() > MEMBER_TIMEOUT {
            sh.peers.lock().unwrap().clear();
            sh.reconnecting.store(true, Relaxed);
            let rejoined = join(&rx, sh.server, auth, REJOIN_FOR);
            sh.reconnecting.store(false, Relaxed);
            let Some(p) = rejoined else {
                sh.lost.store(true, Relaxed);
                return;
            };
            *sh.peers.lock().unwrap() = p;
            last_peers = Instant::now();
            let _ = rx.set_read_timeout(Some(RECV_TIMEOUT)); // join() set its own
        }
        if last_keepalive.elapsed() >= KEEPALIVE_EVERY {
            let _ = rx.send_to(&[KEEPALIVE], sh.server);
            last_keepalive = Instant::now();
        }
        let Ok((n, from)) = rx.recv_from(&mut buf) else {
            continue;
        };
        let pkt = &mut buf[..n];
        if from == sh.server && pkt.first() == Some(&PEERS) {
            if let Some(p) = parse_peers(auth, pkt) {
                *sh.peers.lock().unwrap() = p;
                last_peers = Instant::now();
            }
            continue;
        }
        let Some((id, seq, payload)) = open_voice(&sh.cipher, pkt) else {
            continue;
        };
        // shortcut: departed speakers are never removed (~15 KB each), fine for a game session.
        let mut speakers = mix.lock().unwrap();
        let sp = match speakers.entry(id) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let Ok(sp) = Speaker::new() else { continue };
                e.insert(sp)
            }
        };
        push_voice(sp, seq, payload);
    }
}

/// Removes steady background noise (fan, keyboard hum, street) from a 10 ms mic frame into `clean`,
/// so the gate and the encoder only see the voice. RNNoise delays the sound by one frame (10 ms).
/// `frame` is scaled in place: RNNoise works on 16-bit sample values.
fn denoise_frame(st: &mut DenoiseState, frame: &mut [f32], clean: &mut [f32; FRAME]) {
    const _: () = assert!(DenoiseState::FRAME_SIZE == FRAME);
    frame.iter_mut().for_each(|x| *x *= 32768.0);
    st.process_frame(clean, frame);
    clean.iter_mut().for_each(|x| *x /= 32768.0);
}

/// Voice payload: this frame's length (2 bytes), this frame, then the previous frame again, so
/// a lost packet is replayed from the next one (like WebRTC's RED) instead of concealed.
/// `pkt[HEADER + 2..][..n]` holds the new frame; writes the rest, returns the payload length
/// and keeps the frame in `prev` for the next packet.
fn pack_frames(pkt: &mut [u8], n: usize, prev: &mut Vec<u8>) -> usize {
    let body = HEADER + 2;
    pkt[HEADER..body].copy_from_slice(&(n as u16).to_be_bytes());
    pkt[body + n..][..prev.len()].copy_from_slice(prev);
    let len = 2 + n + prev.len();
    prev.clear();
    prev.extend_from_slice(&pkt[body..body + n]); // within capacity: no allocation in the audio thread
    len
}

/// Reads a payload made by `pack_frames`; a malformed one is dropped.
fn push_voice(sp: &mut Speaker, seq: u32, p: &[u8]) {
    let Some((len, rest)) = p.split_first_chunk::<2>() else {
        return;
    };
    let Some((opus, prev)) = rest.split_at_checked(u16::from_be_bytes(*len) as usize) else {
        return;
    };
    // The copy first: it fills the slot of a lost packet (or resyncs a speaker one frame earlier).
    if !prev.is_empty() {
        sp.push(seq.wrapping_sub(1), prev);
    }
    sp.push(seq, opus);
}

/// Capture → gate → Opus → encrypt → send to server (relay) and to each peer directly.
/// Receivers keep whichever copy arrives first, so the fastest path always wins.
fn build_input(mic: &cpal::Device, shared: &Arc<Shared>) -> Result<cpal::Stream, Box<dyn Error>> {
    let cfg = pick_config(mic.supported_input_configs()?)?;
    let mut tx = Sender::new(shared.clone())?;
    let (mut frame, ch) = (Vec::with_capacity(FRAME), cfg.channels as usize);
    let mut rs = Resampler {
        step: cfg.sample_rate as f32 / RATE as f32,
        t: 0.0,
        prev: 0.0,
    };
    let stream = mic.build_input_stream(
        cfg,
        move |data: &[f32], _: &_| {
            for s in data.chunks(ch) {
                rs.push(s[0], |y| {
                    frame.push(y);
                    if frame.len() == FRAME {
                        tx.frame(&mut frame);
                        frame.clear();
                    }
                });
            }
        },
        audio_error(0, shared.clone()),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// What becomes of each 10 ms of mic sound, once at 48 kHz: noise removed, voice gate, Opus,
/// encryption, sent.
struct Sender {
    sh: Arc<Shared>,
    encoder: opus::Encoder,
    denoise: Box<DenoiseState<'static>>,
    clean: [f32; FRAME],
    /// Last frame sent, repeated in the next packet.
    prev: Vec<u8>,
    /// Frames left before the gate closes.
    hang: u32,
}

impl Sender {
    fn new(sh: Arc<Shared>) -> Result<Sender, Box<dyn Error>> {
        let mut encoder =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay)?;
        encoder.set_bitrate(opus::Bitrate::Bits(32_000))?;
        Ok(Sender {
            sh,
            encoder,
            denoise: DenoiseState::new(),
            clean: [0.0; FRAME],
            prev: Vec::with_capacity(MAX_OPUS),
            hang: 0,
        })
    }

    fn frame(&mut self, frame: &mut [f32]) {
        let sh = &*self.sh;
        denoise_frame(&mut self.denoise, frame, &mut self.clean);
        let rms = (self.clean.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
        self.hang = if rms > f32::from_bits(sh.threshold.load(Relaxed)) {
            HANG_FRAMES
        } else {
            self.hang.saturating_sub(1)
        };
        sh.level.fetch_max(rms.to_bits(), Relaxed);
        let send = self.hang > 0 && !sh.muted.load(Relaxed);
        sh.talking.store(send, Relaxed);
        if !send {
            // The next packet starts a new sentence: its copy must not replay words from before
            // the silence, nor what was said while muted.
            self.prev.clear();
            return;
        }
        let mut pkt = [0; HEADER + 2 + 2 * MAX_OPUS + TAG];
        let body = HEADER + 2;
        let Ok(n) = self
            .encoder
            .encode_float(&self.clean, &mut pkt[body..body + MAX_OPUS])
        else {
            return;
        };
        let payload = pack_frames(&mut pkt, n, &mut self.prev);
        let seq = sh.seq.fetch_add(1, Relaxed);
        let len = seal_voice(&sh.cipher, sh.id, seq, &mut pkt, payload);
        let _ = sh.sock.send_to(&pkt[..len], sh.server);
        for p in sh.peers.lock().unwrap().iter() {
            let _ = sh.sock.send_to(&pkt[..len], p);
        }
    }
}

/// Mix every speaker; decoding happens here, just in time (see Speaker).
fn build_output(
    out: &cpal::Device,
    speakers: &Speakers,
    shared: &Arc<Shared>,
) -> Result<cpal::Stream, Box<dyn Error>> {
    let cfg = pick_config(out.supported_output_configs()?)?;
    if cfg.sample_rate != RATE {
        return Err("la sortie audio ne supporte pas 48 kHz".into());
    }
    let (mix, och, sh) = (speakers.clone(), cfg.channels as usize, shared.clone());
    let mut mono = Vec::with_capacity(8192);
    let stream = out.build_output_stream(
        cfg,
        move |data: &mut [f32], _: &_| {
            mono.clear();
            mono.resize(data.len() / och, 0.0);
            for sp in mix.lock().unwrap().values_mut() {
                sp.mix_into(&mut mono);
            }
            if sh.deafened.load(Relaxed) {
                mono.fill(0.0);
            }
            for (f, s) in data.chunks_mut(och).zip(&mono) {
                f.fill(s.clamp(-1.0, 1.0));
            }
        },
        audio_error(1, shared.clone()),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// `side`: 0 = mic, 1 = output, as in `Shared::failed`.
fn audio_error(side: usize, shared: Arc<Shared>) -> impl FnMut(cpal::Error) {
    move |e| match e.kind() {
        ErrorKind::Xrun => {
            shared.glitches.fetch_add(1, Relaxed);
        }
        // The stream keeps running: rerouted to the new default device, or no real-time priority.
        ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {}
        _ => {
            let what = ["micro", "haut-parleur"][side];
            eprintln!("\n{what} : {e}");
            *shared.failed[side].lock().unwrap() = Some(format!("{what} : {e}"));
        }
    }
}

/// Opus works at 48 kHz: prefer a device config that runs at 48 kHz natively, else the closest rate.
/// Streams are always opened as f32: float configs come first, but Android lists many devices
/// as 16-bit only while AAudio converts to float anyway. Smallest sane device buffer for latency.
fn pick_config(
    configs: impl Iterator<Item = SupportedStreamConfigRange>,
) -> Result<StreamConfig, Box<dyn Error>> {
    let c = configs
        .min_by_key(|c| {
            (
                c.sample_format() != SampleFormat::F32,
                !(c.min_sample_rate() <= RATE && RATE <= c.max_sample_rate()),
                c.channels(),
            )
        })
        .ok_or("périphérique audio sans configuration utilisable")?;
    let c = c.with_sample_rate(RATE.clamp(c.min_sample_rate(), c.max_sample_rate()));
    let mut cfg = c.config();
    if let SupportedBufferSize::Range { min, max } = *c.buffer_size() {
        cfg.buffer_size = BufferSize::Fixed((cfg.sample_rate / 200).clamp(min, max)); // 5 ms
    }
    Ok(cfg)
}

/// Windows mics only open at their native rate (often 44.1 kHz, 16 kHz for Bluetooth headsets):
/// linear resampling to 48 kHz, plenty for voice. At 48 kHz it passes samples through.
struct Resampler {
    step: f32,
    t: f32,
    prev: f32,
}

impl Resampler {
    fn push(&mut self, x: f32, mut out: impl FnMut(f32)) {
        while self.t < 1.0 {
            out(self.prev + (x - self.prev) * self.t);
            self.t += self.step;
        }
        self.t -= 1.0;
        self.prev = x;
    }
}

/// Diffuse noise (fan, room, street: mostly low-pitched) comes out at least 20 dB quieter, under
/// the default gate threshold, while a voice-like sound (harmonics of 150 Hz, syllables at 4 Hz)
/// keeps most of its level. Mic samples scaled wrong, the voice would be wiped out too.
#[test]
fn background_noise_is_removed_not_the_voice() {
    // Average level in dB over the last 3 s of 5 s, once RNNoise has learnt the noise.
    let level = |sample: &mut dyn FnMut(usize) -> f32| {
        let (mut st, mut clean) = (DenoiseState::new(), [0.0; FRAME]);
        let (mut before, mut after) = (0.0, 0.0);
        for k in 0..500 {
            let mut frame: Vec<f32> = (0..FRAME).map(|i| sample(k * FRAME + i)).collect();
            let rms = |f: &[f32]| (f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
            let r = rms(&frame);
            denoise_frame(&mut st, &mut frame, &mut clean);
            if k >= 200 {
                before += r / 300.0;
                after += rms(&clean) / 300.0;
            }
        }
        (20.0 * f32::log10(before), 20.0 * f32::log10(after))
    };
    let (mut seed, mut low) = (1u32, 0.0f32);
    let (noise_in, noise_out) = level(&mut |_| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        low = 0.98 * low + 0.02 * ((seed >> 8) as f32 / (1 << 24) as f32 - 0.5);
        low
    });
    assert!(
        noise_out < noise_in - 20.0,
        "noise {noise_in} dB -> {noise_out} dB"
    );
    assert!(noise_out < -40.0); // the default gate threshold (0.01)
    let (voice_in, voice_out) = level(&mut |n| {
        let t = n as f32 / RATE as f32;
        let syllables = (std::f32::consts::TAU * 4.0 * t).sin().max(0.0);
        let harmonics: f32 = (1..20)
            .map(|h| (std::f32::consts::TAU * 150.0 * h as f32 * t).sin() / h as f32)
            .sum();
        0.05 * syllables * harmonics
    });
    assert!(
        voice_out > voice_in - 6.0,
        "voice {voice_in} dB -> {voice_out} dB"
    );
}

/// Nothing said while muted leaves the computer: no packet, and the first packet after unmuting
/// carries no copy of the previous (muted) frame.
#[test]
fn muted_mic_sends_nothing() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let voice = random();
    let sh = Arc::new(Shared::new(
        sock,
        server.local_addr().unwrap(),
        &voice,
        vec![],
        0.0, // any sound opens the gate
    ));
    let mut tx = Sender::new(sh.clone()).unwrap();
    let speech = |k: usize| -> Vec<f32> {
        (0..FRAME)
            .map(|i| ((k * FRAME + i) as f32 * 0.02).sin() * 0.3)
            .collect()
    };
    let mut buf = [0; 1500];
    let mut received = || {
        std::thread::sleep(Duration::from_millis(20));
        let mut payloads = vec![];
        while let Ok(n) = server.recv(&mut buf) {
            let (_, _, p) = open_voice(&cipher(&voice), &mut buf[..n]).unwrap();
            payloads.push(p.to_vec());
        }
        payloads
    };
    for k in 0..3 {
        tx.frame(&mut speech(k)); // talking normally first: copies are on
    }
    assert_eq!(received().len(), 3);
    sh.muted.store(true, Relaxed);
    for k in 3..50 {
        tx.frame(&mut speech(k));
    }
    assert!(received().is_empty(), "sent while muted");
    assert!(!sh.talking.load(Relaxed));
    sh.muted.store(false, Relaxed);
    tx.frame(&mut speech(50));
    tx.frame(&mut speech(51));
    let sent = received();
    assert_eq!(sent.len(), 2);
    let copy_len = |p: &[u8]| p.len() - 2 - u16::from_be_bytes([p[0], p[1]]) as usize;
    assert_eq!(
        copy_len(&sent[0]),
        0,
        "muted speech repeated after unmuting"
    );
    assert!(copy_len(&sent[1]) > 0); // copies resume from there
}

/// Packet 6 is lost on the way, yet the listener hears exactly what the sender said: the copy
/// in packet 7 arrives before frame 6 is due.
#[test]
fn lost_packet_is_replayed_from_the_next_one() {
    let mut enc =
        opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay).unwrap();
    let mut prev = Vec::with_capacity(MAX_OPUS);
    let payloads: Vec<Vec<u8>> = (0..12)
        .map(|k| {
            let f: Vec<f32> = (0..FRAME)
                .map(|i| ((k * FRAME + i) as f32 * 0.06).sin() * 0.5)
                .collect();
            let mut pkt = [0; HEADER + 2 + 2 * MAX_OPUS + TAG];
            let n = enc
                .encode_float(&f, &mut pkt[HEADER + 2..HEADER + 2 + MAX_OPUS])
                .unwrap();
            let len = pack_frames(&mut pkt, n, &mut prev);
            pkt[HEADER..HEADER + len].to_vec()
        })
        .collect();
    let (mut all, mut lossy) = (Speaker::new().unwrap(), Speaker::new().unwrap());
    let (mut heard, mut sent) = (Vec::new(), Vec::new());
    for (k, p) in payloads.iter().enumerate() {
        push_voice(&mut all, k as u32, p);
        if k != 6 {
            push_voice(&mut lossy, k as u32, p);
        }
        if k >= 3 {
            let (mut a, mut b) = ([0.0; FRAME], [0.0; FRAME]);
            all.mix_into(&mut a);
            lossy.mix_into(&mut b);
            sent.extend(a);
            heard.extend(b);
        }
    }
    assert!(sent.iter().any(|&x| x != 0.0));
    assert_eq!(heard, sent);
    push_voice(&mut lossy, 12, &[0, 99, 1]); // length past the end: ignored, no panic
}

/// A member hears from the server at every keepalive. When the server forgets us, the client
/// drops its peers (a kicked player must not keep exchanging voice with us) and rejoins: that
/// works after a network drop, and fails for good once the invite is revoked.
#[test]
fn call_survives_a_network_drop_but_not_a_revoked_invite() {
    let (auth, voice) = derive(&random());
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server
        .set_read_timeout(Some(MEMBER_TIMEOUT + Duration::from_secs(2)))
        .unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(RECV_TIMEOUT)).unwrap();
    let peer: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let sh = Arc::new(Shared::new(
        sock.try_clone().unwrap(),
        server.local_addr().unwrap(),
        &voice,
        vec![peer],
        0.01,
    ));
    let t0 = Instant::now();
    let rx_sh = sh.clone();
    std::thread::spawn(move || receive(sock, &rx_sh, &auth, &Speakers::default()));
    let mut buf = [0; 128];
    let mut wait_for = |len: usize| loop {
        let (n, from) = server.recv_from(&mut buf).unwrap();
        if n == len {
            break from; // keepalives (1 byte) are skipped
        }
    };

    // The server never answers the keepalives, as after a network drop: the client rejoins.
    let client = wait_for(HELLO_LEN);
    assert!(t0.elapsed() >= MEMBER_TIMEOUT);
    assert!(sh.peers.lock().unwrap().is_empty());
    assert!(sh.reconnecting.load(Relaxed));
    server.send_to(&[CHALLENGE; 33], client).unwrap();
    wait_for(65); // JOIN
    let members = HashMap::from([(peer, Instant::now()), (client, Instant::now())]);
    send_peers(&server, &auth, &members, client);
    while sh.peers.lock().unwrap().is_empty() {
        assert!(t0.elapsed() < MEMBER_TIMEOUT * 2, "rejoin ignored");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!sh.lost.load(Relaxed) && !sh.reconnecting.load(Relaxed));

    // Silence again, and the rejoin gets no answer (revoked invite): the call is over.
    while !sh.lost.load(Relaxed) {
        assert!(t0.elapsed() < Duration::from_secs(25), "call never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(t0.elapsed() >= MEMBER_TIMEOUT * 2 + REJOIN_FOR);
    assert!(sh.peers.lock().unwrap().is_empty());
}

/// Only a dead stream may trigger a device switch: notices that the stream survives must not,
/// or `recover` rebuilds it over and over (Android reports RealtimeDenied at every start).
#[test]
fn only_dead_streams_count_as_failures() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let sh = Arc::new(Shared::new(sock, addr, &random(), vec![], 0.01));
    let mut mic = audio_error(0, sh.clone());
    for kind in [
        ErrorKind::DeviceChanged,
        ErrorKind::RealtimeDenied,
        ErrorKind::Xrun,
    ] {
        mic(kind.into());
    }
    assert_eq!(sh.glitches.load(Relaxed), 1);
    assert!(sh.failed.iter().all(|f| f.lock().unwrap().is_none()));
    mic(ErrorKind::DeviceNotAvailable.into());
    assert!(sh.failed[0].lock().unwrap().is_some());
    assert!(sh.failed[1].lock().unwrap().is_none());
}

#[test]
fn resampler_outputs_48k() {
    for rate in [16_000, 44_100, 48_000] {
        let mut rs = Resampler {
            step: rate as f32 / RATE as f32,
            t: 0.0,
            prev: 0.0,
        };
        let mut n = 0;
        (0..rate).for_each(|_| rs.push(1.0, |_| n += 1));
        assert!((n - RATE as i32).abs() <= 2, "{rate} Hz -> {n}");
    }
}
