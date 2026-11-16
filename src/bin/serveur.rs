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
    voix::serve(sock, voix::derive(&secret).0);
}
