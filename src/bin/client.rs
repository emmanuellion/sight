use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, SampleFormat, StreamConfig, SupportedBufferSize, SupportedStreamConfigRange,
};
use std::{
    collections::HashMap,
    error::Error,
    net::{SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use voix::*;

/// Voice gate stays open 300 ms after the last loud frame so word endings are not cut.
const HANG_FRAMES: u32 = 30;

fn main() {
    if let Err(e) = run() {
        eprintln!("Erreur : {e}");
        // Keep the window open when launched by double-click on Windows.
        println!("Appuie sur Entrée pour fermer.");
        let _ = std::io::stdin().read_line(&mut String::new());
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().collect();
    let invite = match args.get(1) {
        Some(s) => s.clone(),
        None => {
            print!("Colle l'invitation puis appuie sur Entrée : ");
            std::io::Write::flush(&mut std::io::stdout())?;
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            line
        }
    };
    let (server, secret) =
        parse_invite(&invite).ok_or("invitation mal formée (attendu : ip:port/clé)")?;
    let threshold: f32 = args.get(2).map(|s| s.parse()).transpose()?.unwrap_or(0.01);
    let host = cpal::default_host();
    let mic = choose(
        "Micro",
        host.input_devices()?.collect(),
        host.default_input_device(),
    )?;
    let out = choose(
        "Sortie audio",
        host.output_devices()?.collect(),
        host.default_output_device(),
    )?;
    let (auth, voice) = derive(&secret);
    let server: SocketAddr = server
        .to_socket_addrs()?
        .next()
        .ok_or("adresse du serveur introuvable")?;
    let sock = UdpSocket::bind(if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })?;
    voice_priority(&sock);

    let first_peers = join(&sock, server, &auth, Duration::from_secs(5))
        .ok_or("invitation invalide ou serveur injoignable")?;
    println!("Connecté. Ctrl+C pour quitter.");
    let peers = Arc::new(Mutex::new(first_peers));
    let speakers = Arc::new(Mutex::new(HashMap::<[u8; 8], Speaker>::new()));
    sock.set_read_timeout(None)?;

    let in_cfg = pick_config(mic.supported_input_configs()?)?;
    let out_cfg = pick_config(out.supported_output_configs()?)?;
    if out_cfg.sample_rate != RATE {
        return Err("la sortie audio ne supporte pas 48 kHz".into());
    }

    // Capture → gate → Opus → encrypt → send to server (relay) and to each peer directly.
    // Receivers keep whichever copy arrives first, so the fastest path always wins.
    let mut encoder = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay)?;
    encoder.set_bitrate(opus::Bitrate::Bits(32_000))?;
    let c = cipher(&voice);
    let id: [u8; 8] = random();
    let (tx, tx_peers) = (sock.try_clone()?, peers.clone());
    // Loudest frame RMS since the last redraw, as f32 bits (non-negative floats order like their bits).
    let level = Arc::new(AtomicU32::new(0));
    let talking = Arc::new(AtomicBool::new(false));
    let glitches = Arc::new(AtomicU32::new(0));
    let (lvl, talk) = (level.clone(), talking.clone());
    let (mut frame, mut seq, mut hang, ch) = (
        Vec::with_capacity(FRAME),
        0u32,
        0u32,
        in_cfg.channels as usize,
    );
    let mut rs = Resampler {
        step: in_cfg.sample_rate as f32 / RATE as f32,
        t: 0.0,
        prev: 0.0,
    };
    let input = mic.build_input_stream(
        in_cfg,
        move |data: &[f32], _: &_| {
            for s in data.chunks(ch) {
                rs.push(s[0], |y| {
                    frame.push(y);
                    if frame.len() < FRAME {
                        return;
                    }
                    let rms = (frame.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
                    hang = if rms > threshold {
                        HANG_FRAMES
                    } else {
                        hang.saturating_sub(1)
                    };
                    lvl.fetch_max(rms.to_bits(), Relaxed);
                    talk.store(hang > 0, Relaxed);
                    if hang > 0 {
                        let mut pkt = [0; HEADER + MAX_OPUS + TAG];
                        if let Ok(n) =
                            encoder.encode_float(&frame, &mut pkt[HEADER..HEADER + MAX_OPUS])
                        {
                            let len = seal_voice(&c, id, seq, &mut pkt, n);
                            seq = seq.wrapping_add(1);
                            let _ = tx.send_to(&pkt[..len], server);
                            for p in tx_peers.lock().unwrap().iter() {
                                let _ = tx.send_to(&pkt[..len], p);
                            }
                        }
                    }
                    frame.clear();
                });
            }
        },
        audio_error("micro", glitches.clone()),
        None,
    )?;

    // Mix every speaker; decoding happens here, just in time (see Speaker).
    let (mix, och) = (speakers.clone(), out_cfg.channels as usize);
    let mut mono = Vec::with_capacity(8192);
    let output = out.build_output_stream(
        out_cfg,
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
        audio_error("haut-parleur", glitches.clone()),
        None,
    )?;
    input.play()?;
    output.play()?;

    // Receive: peer list updates from the server, voice from peers or relay.
    let (rx, c) = (sock.try_clone()?, cipher(&voice));
    std::thread::spawn(move || {
        let mut buf = [0; 1500];
        loop {
            let Ok((n, from)) = rx.recv_from(&mut buf) else {
                continue;
            };
            let pkt = &mut buf[..n];
            if from == server && pkt[0] == PEERS {
                if let Some(p) = parse_peers(&auth, pkt) {
                    *peers.lock().unwrap() = p;
                }
                continue;
            }
            let Some((id, seq, opus)) = open_voice(&c, pkt) else {
                continue;
            };
            let mut speakers = speakers.lock().unwrap();
            // shortcut: departed speakers are never removed (~15 KB each), fine for a game session.
            if !speakers.contains_key(&id) {
                let Ok(sp) = Speaker::new() else { continue };
                speakers.insert(id, sp);
            }
            speakers.get_mut(&id).unwrap().push(seq, opus);
        }
    });

    let mut last_keepalive = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(50));
        if last_keepalive.elapsed() >= KEEPALIVE_EVERY {
            let _ = sock.send_to(&[KEEPALIVE], server);
            last_keepalive = Instant::now();
        }
        let rms = f32::from_bits(level.swap(0, Relaxed));
        print!(
            "\r{}",
            meter(
                rms,
                threshold,
                talking.load(Relaxed),
                glitches.load(Relaxed)
            )
        );
        std::io::Write::flush(&mut std::io::stdout())?;
    }
}

/// Numbered device list; Enter keeps the system default.
fn choose(
    label: &str,
    mut devices: Vec<cpal::Device>,
    default: Option<cpal::Device>,
) -> Result<cpal::Device, Box<dyn Error>> {
    if devices.is_empty() {
        return Err(format!("{label} : aucun périphérique").into());
    }
    let def = default
        .and_then(|d| d.id().ok())
        .and_then(|id| devices.iter().position(|d| d.id().ok() == Some(id.clone())));
    println!("\n{label} :");
    for (i, d) in devices.iter().enumerate() {
        let tag = if Some(i) == def {
            "  (par défaut)"
        } else {
            ""
        };
        println!("  {}. {d}{tag}", i + 1);
    }
    loop {
        print!(
            "Numéro{} : ",
            if def.is_some() {
                " (Entrée = par défaut)"
            } else {
                ""
            }
        );
        std::io::Write::flush(&mut std::io::stdout())?;
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line)? == 0 {
            return Err("entrée fermée".into());
        }
        let pick = match line.trim() {
            "" => def,
            s => s.parse::<usize>().ok().and_then(|n| n.checked_sub(1)),
        };
        if let Some(i) = pick.filter(|&i| i < devices.len()) {
            return Ok(devices.swap_remove(i));
        }
    }
}

/// Glitches (WASAPI discontinuities, overloads) are counted on the status line instead of
/// printed, so they don't break the level meter; real errors still print.
fn audio_error(what: &'static str, glitches: Arc<AtomicU32>) -> impl FnMut(cpal::Error) {
    move |e| {
        if e.kind() == cpal::ErrorKind::Xrun {
            glitches.fetch_add(1, Relaxed);
        } else {
            eprintln!("\n{what} : {e}");
        }
    }
}

/// Status line: mic level on a -60..0 dB bar, `|` marks the voice gate threshold.
fn meter(rms: f32, threshold: f32, talking: bool, glitches: u32) -> String {
    const W: usize = 30;
    let pos =
        |x: f32| (((20.0 * x.max(1e-6).log10() + 60.0) / 60.0).clamp(0.0, 1.0) * W as f32) as usize;
    let (n, t) = (pos(rms), pos(threshold).min(W - 1));
    let bar: String = (0..W)
        .map(|i| match i {
            _ if i == t => '|',
            _ if i < n => '█',
            _ => '·',
        })
        .collect();
    let state = if talking {
        "● voix envoyée"
    } else {
        "○ silence     "
    };
    let glitch = if glitches > 0 {
        format!("  coupures : {glitches}")
    } else {
        String::new()
    };
    format!("micro {bar} {state}{glitch}  ")
}

#[test]
fn meter_scales_level() {
    let silent = meter(0.0, 0.01, false, 0);
    assert!(!silent.contains('█') && silent.contains('|') && silent.contains("silence"));
    let loud = meter(1.0, 0.01, true, 2);
    assert_eq!(loud.matches('█').count(), 29); // full bar minus the threshold mark
    assert!(loud.contains("voix envoyée") && loud.contains("coupures : 2"));
}

/// Opus works at 48 kHz: prefer a device config that runs at 48 kHz natively, else the closest rate.
/// Smallest sane device buffer for latency.
fn pick_config(
    configs: impl Iterator<Item = SupportedStreamConfigRange>,
) -> Result<StreamConfig, Box<dyn Error>> {
    let c = configs
        .filter(|c| c.sample_format() == SampleFormat::F32)
        .min_by_key(|c| {
            (
                !(c.min_sample_rate() <= RATE && RATE <= c.max_sample_rate()),
                c.channels(),
            )
        })
        .ok_or("périphérique audio incompatible (format float requis)")?;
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
