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
    let secret = voix::random();
    println!(
        "Invitation à envoyer aux joueurs :\n{}",
        voix::invite(&public, &secret)
    );
    // Only the auth key is kept: the server can admit players but cannot decrypt their voice.
    // Optional: VOIX_WEBHOOK=https://discord.com/api/webhooks/… announces each player who joins.
    let webhook = std::env::var("VOIX_WEBHOOK").ok().filter(|u| !u.is_empty());
    voix::serve(sock, voix::derive(&secret).0, |name, count| {
        if let Some(url) = &webhook {
            announce(url, name, count);
        }
    });
}

/// Posts to the Discord webhook with curl, in its own thread: the voice relay never waits.
fn announce(url: &str, name: &str, count: usize) {
    let mut curl = std::process::Command::new("curl");
    curl.args(["-fsS", "--max-time", "10", "-H", "Content-Type: application/json"])
        .args(["-d", &message(name, count), url]);
    std::thread::spawn(move || {
        if let Err(e) = curl.status() {
            eprintln!("webhook : curl ne se lance pas ({e})");
        }
    });
}

/// The webhook's JSON. Names have no control characters (`clean_name`): only `\` and `"` to escape.
fn message(name: &str, count: usize) -> String {
    let s = if count > 1 { "s" } else { "" };
    let name = name.replace('\\', r"\\").replace('"', r#"\""#);
    // No mentions: a player named @everyone pings nobody.
    format!(
        r#"{{"content":"🔊 {name} a rejoint le vocal ({count} connecté{s})","allowed_mentions":{{"parse":[]}}}}"#
    )
}

#[test]
fn message_is_escaped() {
    assert_eq!(
        message(r#"a"b\c"#, 2),
        r#"{"content":"🔊 a\"b\\c a rejoint le vocal (2 connectés)","allowed_mentions":{"parse":[]}}"#
    );
}
