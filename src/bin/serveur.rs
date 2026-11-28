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
    // New secret on every start: restarting the server revokes all previous invites.
    let secret = sight::random();
    println!(
        "Invitation à envoyer aux joueurs :\n{}",
        sight::invite(&public, &secret)
    );
    // Only the auth key is kept: the server can admit players but cannot decrypt their voice.
    // Optional: SIGHT_WEBHOOK=https://discord.com/api/webhooks/… announces each player who joins
    // or leaves. Someone back within 5 min (dropped connection, restart) pings nobody: their
    // departure is only told once they stayed away 5 min.
    let webhook = std::env::var("SIGHT_WEBHOOK").ok().filter(|u| !u.is_empty());
    let quiet = std::time::Duration::from_secs(5 * 60);
    sight::serve(sock, sight::derive(&secret).0, quiet, |name, count, joined| {
        if let Some(url) = &webhook {
            announce(url, &message(name, count, joined));
        }
    });
}

/// Posts to the Discord webhook with curl, in its own thread: the voice relay never waits.
fn announce(url: &str, json: &str) {
    let mut curl = std::process::Command::new("curl");
    curl.args(["-fsS", "--max-time", "10", "-H", "Content-Type: application/json"])
        .args(["-d", json, url]);
    std::thread::spawn(move || {
        if let Err(e) = curl.status() {
            eprintln!("webhook : curl ne se lance pas ({e})");
        }
    });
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
