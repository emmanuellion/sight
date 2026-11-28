use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, DeviceId};
use std::{
    error::Error,
    sync::mpsc::{Receiver, channel},
    time::Duration,
};
use sight::{Session, clean_name, level_pos, parse_invite};

fn main() {
    // One reader owns stdin, so commands typed during the call and prompts never race.
    let (tx, lines) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    if let Err(e) = run(&lines) {
        eprintln!("Erreur : {e}");
        // Keep the window open when launched by double-click on Windows.
        println!("Appuie sur Entrée pour fermer.");
        let _ = lines.recv();
        std::process::exit(1);
    }
}

fn run(lines: &Receiver<String>) -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().collect();
    // Never an argument: the command line is visible to every user of the machine (ps, Task
    // Manager) and stays in the shell's history. The invite is the call's key.
    let invite = match std::env::var("SIGHT_INVITE").ok().filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => {
            print!("Colle l'invitation puis appuie sur Entrée : ");
            std::io::Write::flush(&mut std::io::stdout())?;
            lines.recv().map_err(|_| "entrée fermée")?
        }
    };
    parse_invite(&invite).ok_or("invitation mal formée (attendu : ip:port/clé)")?;
    let threshold: f32 = args.get(1).map(|s| s.parse()).transpose()?.unwrap_or(0.01);
    let name = loop {
        print!("Ton nom (vu par les autres) : ");
        std::io::Write::flush(&mut std::io::stdout())?;
        if let Some(n) = clean_name(&lines.recv().map_err(|_| "entrée fermée")?) {
            break n;
        }
    };
    let host = cpal::default_host();
    let id = |d: Option<Device>| d.and_then(|d| d.id().ok());
    let mic = choose(
        lines,
        "Micro",
        host.input_devices()?.collect(),
        id(host.default_input_device()),
        "par défaut",
    )?;
    let out = choose(
        lines,
        "Sortie audio",
        host.output_devices()?.collect(),
        id(host.default_output_device()),
        "par défaut",
    )?;
    let mut s = Session::start(&invite, &name, &mic, &out, threshold)?;
    let (mut mic_id, mut out_id) = (mic.id().ok(), out.id().ok());
    let help = "Puis Entrée : m change de micro, s de sortie, c coupe/rétablit le micro, a le son,\n\
                b la réduction de bruit (+10 ms, activée), e l'annulation d'écho sans casque (+8 ms).\n\
                Tout autre texte part dans le chat de l'appel. Ctrl+C pour quitter.";
    println!("Connecté. {help}");
    let mut warned = None;
    let mut chat_shown = 0;
    loop {
        std::thread::sleep(Duration::from_millis(50));
        if s.lost() {
            println!();
            return Err("le serveur ne répond plus (nouvelle invitation ?) : relance avec l'invitation actuelle".into());
        }
        if let Some(d) = s.recover(true) {
            println!("\nMicro indisponible : passage sur {d}.");
            mic_id = d.id().ok();
        }
        if let Some(d) = s.recover(false) {
            println!("\nSortie audio indisponible : passage sur {d}.");
            out_id = d.id().ok();
        }
        if let Ok(cmd) = lines.try_recv() {
            let switched = match cmd.trim() {
                "m" => choose(
                    lines,
                    "Micro",
                    host.input_devices()?.collect(),
                    mic_id.clone(),
                    "actuel",
                )
                .and_then(|d| {
                    s.set_mic(&d)?;
                    mic_id = d.id().ok();
                    Ok(())
                }),
                "c" => {
                    s.set_muted(!s.muted());
                    Ok(())
                }
                "a" => {
                    s.set_deafened(!s.deafened());
                    Ok(())
                }
                "b" => {
                    s.set_noise_reduction(!s.noise_reduction());
                    println!("\nRéduction de bruit : {}", on_off(s.noise_reduction()));
                    Ok(())
                }
                "e" => {
                    s.set_echo_cancellation(!s.echo_cancellation());
                    println!("\nAnnulation d'écho : {}", on_off(s.echo_cancellation()));
                    Ok(())
                }
                "s" => choose(
                    lines,
                    "Sortie audio",
                    host.output_devices()?.collect(),
                    out_id.clone(),
                    "actuelle",
                )
                .and_then(|d| {
                    s.set_output(&d)?;
                    out_id = d.id().ok();
                    Ok(())
                }),
                "" => Ok(()),
                text => {
                    s.send_chat(text);
                    continue; // shows once the server has it, with the others' messages
                }
            };
            match switched {
                Ok(()) => println!("{help}"),
                Err(e) => println!("Erreur : {e} (rien n'a changé)"),
            }
        }
        let warning = s.version_warning();
        if warning != warned {
            if let Some(w) = &warning {
                println!("\n{w}");
            }
            warned = warning;
        }
        for line in s.chat(chat_shown) {
            chat_shown += 1;
            match line.name.as_str() {
                "" => println!("\n{}", line.text),
                name => println!("\n💬 {name} : {}", line.text),
            }
        }
        let talking: Vec<String> = (s.people().into_iter())
            .filter(|p| p.talking && !p.me)
            .map(|p| p.name)
            .collect();
        print!(
            "\r{}",
            meter(
                s.take_level(),
                threshold,
                s.talking(),
                (s.muted(), s.deafened()),
                (!s.reconnecting()).then(|| s.players()),
                &talking,
                s.glitches()
            )
        );
        std::io::Write::flush(&mut std::io::stdout())?;
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "activée" } else { "désactivée" }
}

/// Numbered device list; Enter keeps the `marked` one (system default, or the one in use).
fn choose(
    lines: &Receiver<String>,
    label: &str,
    mut devices: Vec<Device>,
    marked: Option<DeviceId>,
    tag: &str,
) -> Result<Device, Box<dyn Error>> {
    if devices.is_empty() {
        return Err(format!("{label} : aucun périphérique").into());
    }
    let def = marked.and_then(|id| devices.iter().position(|d| d.id().ok() == Some(id.clone())));
    println!("\n{label} :");
    for (i, d) in devices.iter().enumerate() {
        let t = if Some(i) == def {
            format!("  ({tag})")
        } else {
            String::new()
        };
        println!("  {}. {d}{t}", i + 1);
    }
    loop {
        if def.is_some() {
            print!("Numéro (Entrée = {tag}) : ");
        } else {
            print!("Numéro : ");
        }
        std::io::Write::flush(&mut std::io::stdout())?;
        let line = lines.recv().map_err(|_| "entrée fermée")?;
        let pick = match line.trim() {
            "" => def,
            s => s.parse::<usize>().ok().and_then(|n| n.checked_sub(1)),
        };
        if let Some(i) = pick.filter(|&i| i < devices.len()) {
            return Ok(devices.swap_remove(i));
        }
    }
}

/// Width of the status line, in characters.
const LINE: usize = 79;

/// Status line: mic level on a -60..0 dB bar, `|` marks the voice gate threshold.
/// `off`: (mic muted, sound off). `players` is None while rejoining after a network drop.
/// `others`: names of the players talking now.
fn meter(
    rms: f32,
    threshold: f32,
    talking: bool,
    off: (bool, bool),
    players: Option<usize>,
    others: &[String],
    glitches: u32,
) -> String {
    const W: usize = 20; // 3 dB per cell: room left for the names on an 80-column terminal
    let pos = |x: f32| (level_pos(x) * W as f32) as usize;
    let (n, t) = (pos(rms), pos(threshold).min(W - 1));
    let bar: String = (0..W)
        .map(|i| match i {
            _ if i == t => '|',
            _ if i < n => '█',
            _ => '·',
        })
        .collect();
    let state = match (off.0, talking) {
        (true, _) => "✕ micro coupé",
        (_, true) => "● voix envoyée",
        _ => "○ silence     ",
    };
    let sound = if off.1 { "  son coupé" } else { "" };
    let who = match players {
        None => "reconnexion…".to_string(),
        Some(1) => "seul connecté".to_string(),
        Some(n) => format!("{n} connectés"),
    };
    let glitch = if glitches > 0 {
        format!("  coupures : {glitches}")
    } else {
        String::new()
    };
    let speaking = if others.is_empty() {
        String::new()
    } else {
        format!("  ◆ {}", others.join(", "))
    };
    // Rewritten in place with \r: it must fit the 80 columns of a default terminal (macOS
    // Terminal), or each rewrite starts a new line. Padded to cover a longer previous line.
    let line = format!("micro {bar} {state}  {who}{sound}{speaking}{glitch}");
    format!("{:<LINE$}", line.chars().take(LINE).collect::<String>())
}

#[test]
fn meter_scales_level() {
    let silent = meter(0.0, 0.01, false, (false, false), Some(1), &[], 0);
    assert!(!silent.contains('█') && silent.contains('|') && silent.contains("silence"));
    assert!(silent.contains("seul connecté"));
    let loud = meter(1.0, 0.01, true, (false, false), Some(3), &["Léa".into()], 2);
    assert_eq!(loud.matches('█').count(), 19); // full bar minus the threshold mark
    assert!(loud.contains("voix envoyée") && loud.contains("3 connectés"));
    assert!(loud.contains("coupures : 2") && loud.contains("◆ Léa"));
    assert!(meter(0.0, 0.01, false, (false, false), None, &[], 0).contains("reconnexion"));
    let off = meter(0.5, 0.01, false, (true, true), Some(2), &[], 0);
    assert!(off.contains("micro coupé") && off.contains("son coupé"));
    // Always the same width, however many long names: one line, rewritten in place.
    let names = vec!["Un nom de vingt-quatre c".to_string(); 4];
    for line in [
        silent,
        loud,
        off,
        meter(0.0, 0.01, true, (true, true), Some(9), &names, 99),
    ] {
        assert_eq!(line.chars().count(), LINE, "{line}");
    }
}
