//! Mesure acoustique de la latence bouche-oreille d'une appli vocale (sight, Discord, TeamSpeak…).
//! Méthode et résultats : LATENCE.md.
//!
//! `cargo run --release --example latence` : joue 10 bips sur la sortie par défaut, enregistre le micro
//! par défaut et mesure l'écart entre chaque bip direct et son écho revenu par l'appli testée.
//! `cargo run --release --example latence -- renvoi` : référence sans appli, renvoie le micro vers la
//! sortie (tampons de 5 ms comme sight) pendant 25 s ; lancer la mesure dans un autre terminal.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, Device};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

const CHIRPS: usize = 10;
const GAP: f32 = 1.5; // s between chirps: the echo loop dies out in between
const LEAD: f32 = 0.5; // s before the first one

fn main() {
    let host = cpal::default_host();
    let mic = host.default_input_device().expect("aucun micro");
    let out = host.default_output_device().expect("aucune sortie audio");
    if std::env::args().nth(1).as_deref() == Some("renvoi") {
        passthrough(&mic, &out);
    } else {
        measure(&mic, &out);
    }
}

/// 20 ms sweep 500 Hz → 3 kHz with a Hann window: sharp correlation peak, survives Opus.
fn chirp(rate: f32) -> Vec<f32> {
    let n = (0.020 * rate) as usize;
    let (f0, f1, len) = (500.0f32, 3000.0f32, 0.020f32);
    (0..n)
        .map(|i| {
            let t = i as f32 / rate;
            let phase = std::f32::consts::TAU * (f0 * t + (f1 - f0) * t * t / (2.0 * len));
            let window = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
            phase.sin() * window * 0.8
        })
        .collect()
}

fn measure(mic: &Device, out: &Device) {
    let icfg = mic.default_input_config().unwrap();
    let ocfg = out.default_output_config().unwrap();
    let (irate, ich) = (icfg.sample_rate() as f32, icfg.channels() as usize);
    let (orate, och) = (ocfg.sample_rate() as f32, ocfg.channels() as usize);
    println!("micro : {mic}, sortie : {out}");

    let rec = Arc::new(Mutex::new(Vec::<f32>::new()));
    let r = rec.clone();
    let input = mic
        .build_input_stream(
            icfg.config(),
            move |d: &[f32], _: &_| r.lock().unwrap().extend(d.chunks(ich).map(|f| f[0])),
            |e| eprintln!("micro : {e}"),
            None,
        )
        .unwrap();
    let (sig, mut pos) = (chirp(orate), 0usize);
    let output = out
        .build_output_stream(
            ocfg.config(),
            move |d: &mut [f32], _: &_| {
                for f in d.chunks_mut(och) {
                    let t = pos as f32 / orate - LEAD;
                    let k = (t / GAP).floor();
                    let i = ((t - k * GAP) * orate) as usize;
                    let on = t >= 0.0 && (k as usize) < CHIRPS && i < sig.len();
                    f.fill(if on { sig[i] } else { 0.0 });
                    pos += 1;
                }
            },
            |e| eprintln!("sortie : {e}"),
            None,
        )
        .unwrap();
    input.play().unwrap();
    output.play().unwrap();
    std::thread::sleep(Duration::from_secs_f32(LEAD + GAP * CHIRPS as f32 + 0.5));
    drop((input, output));

    let rec = rec.lock().unwrap();
    let tpl = chirp(irate);
    let energy: f32 = tpl.iter().map(|x| x * x).sum();
    let corr =
        |n: usize| (tpl.iter().zip(&rec[n..]).map(|(a, b)| a * b).sum::<f32>() / energy).abs();
    let at = |s: f32| ((s * irate) as usize).min(rec.len().saturating_sub(tpl.len()));
    let peak = |a: usize, b: usize| {
        (a..b)
            .map(|n| (n, corr(n)))
            .fold((a, 0.0), |m, x| if x.1 > m.1 { x } else { m })
    };
    let mut lat = vec![];
    for k in 0..CHIRPS {
        let t = LEAD + k as f32 * GAP;
        let (direct, dv) = peak(at(t - 0.05), at(t + 0.3));
        let noise = peak(at(t - 0.45), at(t - 0.1)).1;
        // Echo: after the direct chirp and its room tail, the earliest peak at half the window max
        // (later ones are the echo going round the loop again).
        let (a, b) = (
            direct + at(0.015),
            (direct + at(0.4)).min(rec.len() - tpl.len()),
        );
        let max = peak(a, b).1;
        let first = (a..b).find(|&n| corr(n) >= 0.5 * max).unwrap_or(a);
        let (echo, ev) = peak(first, (first + at(0.003)).min(b));
        let ms = (echo - direct) as f32 / irate * 1000.0;
        if dv > 0.05 && ev > 0.02 && ev > 4.0 * noise {
            println!("bip {k} : {ms:.1} ms (direct {dv:.2}, écho {ev:.2})");
            lat.push(ms);
        } else {
            println!("bip {k} : pas d'écho net (direct {dv:.2}, écho {ev:.2}, bruit {noise:.2})");
        }
    }
    lat.sort_by(f32::total_cmp);
    match lat.len() {
        0 => println!("Aucun écho : le son est-il coupé, l'appli transmet-elle ?"),
        n => println!(
            "Latence bouche-oreille : médiane {:.1} ms (min {:.1}, max {:.1}, {n} bips)",
            lat[n / 2],
            lat[0],
            lat[n - 1]
        ),
    }
}

fn passthrough(mic: &Device, out: &Device) {
    let mut icfg = mic.default_input_config().unwrap().config();
    let mut ocfg = out.default_output_config().unwrap().config();
    icfg.buffer_size = BufferSize::Fixed(icfg.sample_rate / 200);
    ocfg.buffer_size = BufferSize::Fixed(ocfg.sample_rate / 200);
    let (ich, och, max) = (
        icfg.channels as usize,
        ocfg.channels as usize,
        ocfg.sample_rate as usize / 100,
    );
    let q = Arc::new(Mutex::new(VecDeque::<f32>::new()));
    let qi = q.clone();
    let input = mic
        .build_input_stream(
            icfg,
            move |d: &[f32], _: &_| qi.lock().unwrap().extend(d.chunks(ich).map(|f| f[0] * 0.7)),
            |e| eprintln!("micro : {e}"),
            None,
        )
        .unwrap();
    let output = out
        .build_output_stream(
            ocfg,
            move |d: &mut [f32], _: &_| {
                let mut q = q.lock().unwrap();
                for f in d.chunks_mut(och) {
                    f.fill(q.pop_front().unwrap_or(0.0));
                }
                // At most 10 ms waiting, so the reference never builds a backlog.
                while q.len() > max {
                    q.pop_front();
                }
            },
            |e| eprintln!("sortie : {e}"),
            None,
        )
        .unwrap();
    input.play().unwrap();
    output.play().unwrap();
    println!("Renvoi micro → sortie pendant 25 s : lance la mesure dans un autre terminal.");
    std::thread::sleep(Duration::from_secs(25));
}
