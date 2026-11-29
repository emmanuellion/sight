use std::net::UdpSocket;

fn main() {
    let public = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:4000".into());
    let Some(port) = public
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
    else {
        eprintln!("usage : serveur <ip_publique:port>");
        std::process::exit(1);
    };
    // shortcut: IPv4 only, add a [::] socket if players need IPv6-only connectivity.
    let sock = UdpSocket::bind(("0.0.0.0", port)).expect("port UDP indisponible");
    // Under systemd (StateDirectory=sight), the invite is kept in its folder: a restart or an
    // update keeps it. Deleting the file makes a new one (sight-invite --nouvelle). Elsewhere a
    // new secret on every start.
    let kept = std::env::var_os("STATE_DIRECTORY").map(|d| std::path::Path::new(&d).join("invite"));
    let secret = kept.as_deref().and_then(saved_secret).unwrap_or_else(sight::random);
    let invite = sight::invite(&public, &secret);
    if let Some(path) = &kept {
        save_invite(path, &invite);
    }
    println!("Invitation à envoyer aux joueurs :\n{invite}");
    // Only the auth key is kept: the server can admit players but cannot decrypt their voice.
    // Optional: SIGHT_WEBHOOK=https://discord.com/api/webhooks/… announces each player who joins
    // or leaves. Someone back within 5 min (dropped connection, restart) pings nobody: their
    // departure is only told once they stayed away 5 min.
    let webhook = std::env::var("SIGHT_WEBHOOK").ok().filter(|u| !u.is_empty());
    let quiet = std::time::Duration::from_secs(5 * 60);
    // Shared files, deleted when the call empties (and at start): beside the invite under systemd.
    let files = match std::env::var_os("STATE_DIRECTORY") {
        Some(d) => std::path::Path::new(&d).join("fichiers"),
        None => std::env::temp_dir().join(format!("sight-fichiers-{port}")),
    };
    sight::serve(sock, sight::derive(&secret).0, quiet, &files, |name, count, joined| {
        if let Some(url) = &webhook {
            announce(url, &message(name, count, joined));
        }
    });
}

/// The secret of the invite saved at `path`, if any (its address may have changed since).
fn saved_secret(path: &std::path::Path) -> Option<sight::Key> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(sight::parse_invite(&text)?.1)
}

/// Saved readable by the server alone: it is the key to every call.
fn save_invite(path: &std::path::Path, invite: &str) {
    let mut f = std::fs::OpenOptions::new();
    f.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut f, 0o600);
    let saved = f.open(path).and_then(|mut f| std::io::Write::write_all(&mut f, format!("{invite}\n").as_bytes()));
    if let Err(e) = saved {
        eprintln!("invitation non enregistrée ({e}) : elle changera au prochain démarrage");
    }
}

#[test]
fn invite_is_kept() {
    let path = std::env::temp_dir().join(format!("sight-invite-{}", std::process::id()));
    assert_eq!(saved_secret(&path), None);
    let secret = sight::random();
    save_invite(&path, &sight::invite("1.2.3.4:4000", &secret));
    assert_eq!(saved_secret(&path), Some(secret));
    let _ = std::fs::remove_file(path);
}

/// Posts to the Discord webhook with curl, in its own thread: the voice relay never waits. The
/// URL (anyone who has it can post) goes in curl's config on its input, not its arguments,
/// which every account on the machine sees (`ps`).
fn announce(url: &str, json: &str) {
    let mut curl = std::process::Command::new("curl");
    curl.args(["-fsS", "--max-time", "10", "-H", "Content-Type: application/json", "-K", "-"])
        .args(["-d", json])
        .stdin(std::process::Stdio::piped());
    let config = curl_config(url);
    std::thread::spawn(move || match curl.spawn() {
        Ok(mut child) => {
            if let Some(mut input) = child.stdin.take() {
                let _ = std::io::Write::write_all(&mut input, config.as_bytes());
            } // dropped: curl reads to the end
            let _ = child.wait();
        }
        Err(e) => eprintln!("webhook : curl ne se lance pas ({e})"),
    });
}

/// curl's config line for `url`, quoted (`\` and `"` escaped).
fn curl_config(url: &str) -> String {
    format!("url = \"{}\"\n", url.replace('\\', r"\\").replace('"', r#"\""#))
}

#[test]
fn webhook_url_is_quoted() {
    assert_eq!(curl_config("https://d.com/api/webhooks/1/a"), "url = \"https://d.com/api/webhooks/1/a\"\n");
    assert_eq!(curl_config(r#"a"b\c"#), "url = \"a\\\"b\\\\c\"\n");
}

/// The webhook's JSON. Names have no control characters (`clean_name`): only `\` and `"` to escape.
/// `count`: players left in the call once `name` joined or left.
fn message(name: &str, count: usize, joined: bool) -> String {
    let s = if count > 1 { "s" } else { "" };
    // In a code span: Discord shows it as typed, no bold, no link (a player named
    // "[gratuit](https://x.co)" or "https://x.co" stays plain text). Its own ` can't close it.
    let name = format!("`{}`", name.replace('`', "'"));
    let name = name.replace('\\', r"\\").replace('"', r#"\""#);
    let what = match (joined, count) {
        (true, _) => format!("🔊 {name} a rejoint le vocal ({count} connecté{s})"),
        (false, 0) => format!("🔇 {name} a quitté le vocal (plus personne)"),
        (false, _) => format!("🔇 {name} a quitté le vocal ({count} connecté{s})"),
    };
    // No mentions: a player named @everyone pings nobody.
    format!(r#"{{"content":"{what}","allowed_mentions":{{"parse":[]}}}}"#)
}

#[test]
fn message_is_escaped() {
    assert_eq!(
        message(r#"a"b\c"#, 2, true),
        r#"{"content":"🔊 `a\"b\\c` a rejoint le vocal (2 connectés)","allowed_mentions":{"parse":[]}}"#
    );
    assert!(message("Léa", 1, false).contains(r#""🔇 `Léa` a quitté le vocal (1 connecté)""#));
    assert!(message("[x](https://x.co)`", 1, true).contains("`[x](https://x.co)'`"));
    assert!(message("Léa", 0, false).contains("(plus personne)"));
}
