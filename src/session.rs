//! Appel vocal côté client, partagé par le client terminal et l'appli Android.

use crate::*;
use chacha20poly1305::ChaCha20Poly1305;
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{
    BufferSize, SampleFormat, StreamConfig, SupportedBufferSize, SupportedStreamConfigRange,
};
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
    /// Audio glitches (WASAPI discontinuities, overloads), counted rather than printed.
    glitches: AtomicU32,
    peers: Mutex<Vec<SocketAddr>>,
    stop: AtomicBool,
    /// The server stopped answering: restarted with a new invite, or unreachable.
    lost: AtomicBool,
    /// Last device failure (e.g. headset unplugged): that stream is dead until the device is switched.
    audio_error: Mutex<Option<String>>,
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
            glitches: AtomicU32::new(0),
            peers: Mutex::new(peers),
            stop: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            audio_error: Mutex::new(None),
        }
    }
}

/// A running call; dropping it hangs up (the server forgets us after its member timeout).
pub struct Session {
    shared: Arc<Shared>,
    speakers: Speakers,
    input: cpal::Stream,
    output: cpal::Stream,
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
        // Short timeout so the receive thread notices the hang-up.
        sock.set_read_timeout(Some(Duration::from_millis(500)))?;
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
        })
    }

    /// Switches microphone mid-call; on error the previous one keeps working.
    pub fn set_mic(&mut self, mic: &cpal::Device) -> Result<(), Box<dyn Error>> {
        self.input = build_input(mic, &self.shared)?;
        *self.shared.audio_error.lock().unwrap() = None;
        Ok(())
    }

    /// Switches speakers/headphones mid-call; on error the previous ones keep working.
    pub fn set_output(&mut self, out: &cpal::Device) -> Result<(), Box<dyn Error>> {
        self.output = build_output(out, &self.speakers, &self.shared)?;
        *self.shared.audio_error.lock().unwrap() = None;
        Ok(())
    }

    /// Last device failure since the last successful switch, e.g. "micro : device not available".
    pub fn audio_error(&self) -> Option<String> {
        self.shared.audio_error.lock().unwrap().clone()
    }

    pub fn take_level(&self) -> f32 {
        f32::from_bits(self.shared.level.swap(0, Relaxed))
    }

    pub fn set_threshold(&self, t: f32) {
        self.shared.threshold.store(t.to_bits(), Relaxed);
    }

    pub fn talking(&self) -> bool {
        self.shared.talking.load(Relaxed)
    }

    /// True once the server stopped answering; the call is over, start a new one.
    pub fn lost(&self) -> bool {
        self.shared.lost.load(Relaxed)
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

/// Receive thread: peer list updates from the server, voice from peers or relay.
/// Keepalives go out from the same thread.
fn receive(rx: UdpSocket, sh: &Shared, auth: &Key, mix: &Speakers) {
    let mut buf = [0; 1500];
    let (mut last_keepalive, mut last_peers) = (Instant::now(), Instant::now());
    while !sh.stop.load(Relaxed) {
        // The server answers every keepalive. Silence means we are no longer a member (e.g. the
        // invite was revoked): stop the direct traffic too, or a kicked player keeps hearing us.
        if last_peers.elapsed() > MEMBER_TIMEOUT {
            sh.peers.lock().unwrap().clear();
            sh.lost.store(true, Relaxed);
            return;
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
        let Some((id, seq, opus)) = open_voice(&sh.cipher, pkt) else {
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
        sp.push(seq, opus);
    }
}

/// Capture → gate → Opus → encrypt → send to server (relay) and to each peer directly.
/// Receivers keep whichever copy arrives first, so the fastest path always wins.
fn build_input(mic: &cpal::Device, shared: &Arc<Shared>) -> Result<cpal::Stream, Box<dyn Error>> {
    let cfg = pick_config(mic.supported_input_configs()?)?;
    let mut encoder = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay)?;
    encoder.set_bitrate(opus::Bitrate::Bits(32_000))?;
    let (mut frame, mut hang, ch) = (Vec::with_capacity(FRAME), 0u32, cfg.channels as usize);
    let mut rs = Resampler {
        step: cfg.sample_rate as f32 / RATE as f32,
        t: 0.0,
        prev: 0.0,
    };
    let sh = shared.clone();
    let stream = mic.build_input_stream(
        cfg,
        move |data: &[f32], _: &_| {
            for s in data.chunks(ch) {
                rs.push(s[0], |y| {
                    frame.push(y);
                    if frame.len() < FRAME {
                        return;
                    }
                    let rms = (frame.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
                    hang = if rms > f32::from_bits(sh.threshold.load(Relaxed)) {
                        HANG_FRAMES
                    } else {
                        hang.saturating_sub(1)
                    };
                    sh.level.fetch_max(rms.to_bits(), Relaxed);
                    sh.talking.store(hang > 0, Relaxed);
                    if hang > 0 {
                        let mut pkt = [0; HEADER + MAX_OPUS + TAG];
                        if let Ok(n) =
                            encoder.encode_float(&frame, &mut pkt[HEADER..HEADER + MAX_OPUS])
                        {
                            let seq = sh.seq.fetch_add(1, Relaxed);
                            let len = seal_voice(&sh.cipher, sh.id, seq, &mut pkt, n);
                            let _ = sh.sock.send_to(&pkt[..len], sh.server);
                            for p in sh.peers.lock().unwrap().iter() {
                                let _ = sh.sock.send_to(&pkt[..len], p);
                            }
                        }
                    }
                    frame.clear();
                });
            }
        },
        audio_error("micro", shared.clone()),
        None,
    )?;
    stream.play()?;
    Ok(stream)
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
    let (mix, och) = (speakers.clone(), cfg.channels as usize);
    let mut mono = Vec::with_capacity(8192);
    let stream = out.build_output_stream(
        cfg,
        move |data: &mut [f32], _: &_| {
            mono.clear();
            mono.resize(data.len() / och, 0.0);
            for sp in mix.lock().unwrap().values_mut() {
                sp.mix_into(&mut mono);
            }
            for (f, s) in data.chunks_mut(och).zip(&mono) {
                f.fill(s.clamp(-1.0, 1.0));
            }
        },
        audio_error("haut-parleur", shared.clone()),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

fn audio_error(what: &'static str, shared: Arc<Shared>) -> impl FnMut(cpal::Error) {
    move |e| {
        if e.kind() == cpal::ErrorKind::Xrun {
            shared.glitches.fetch_add(1, Relaxed);
        } else {
            eprintln!("\n{what} : {e}");
            *shared.audio_error.lock().unwrap() = Some(format!("{what} : {e}"));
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

/// A member hears from the server at every keepalive; once the server goes silent (revoked
/// invite), the client must drop its peers, or a kicked player keeps exchanging voice with us.
#[test]
fn silent_server_ends_the_call_and_direct_traffic() {
    let (auth, voice) = derive(&random());
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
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

    // Answer the first keepalive only, as a server would.
    let mut buf = [0; 64];
    let (n, client) = server.recv_from(&mut buf).unwrap();
    assert_eq!(&buf[..n], &[KEEPALIVE]);
    let members = HashMap::from([(peer, Instant::now()), (client, Instant::now())]);
    send_peers(&server, &auth, &members, client);

    // That answer extends the call past the timeout counted from the start...
    std::thread::sleep(MEMBER_TIMEOUT + Duration::from_secs(1) - t0.elapsed());
    assert!(!sh.lost.load(Relaxed));
    assert_eq!(*sh.peers.lock().unwrap(), vec![peer]);
    // ...then silence ends it.
    while !sh.lost.load(Relaxed) {
        assert!(t0.elapsed() < Duration::from_secs(12), "call never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(sh.peers.lock().unwrap().is_empty());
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
        assert!((n as i32 - RATE as i32).abs() <= 2, "{rate} Hz -> {n}");
    }
}
