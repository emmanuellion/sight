//! Protocole UDP partagé par le serveur et le client.
//!
//! Sécurité : l'invitation contient un secret de 32 octets. On en dérive
//! - `auth` : connu du serveur, prouve qu'un client a été invité ;
//! - `voice` : connu des seuls clients, chiffre la voix de bout en bout (le serveur relaie sans pouvoir écouter).

use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{AeadInOut, Tag},
};
#[cfg(feature = "client")]
mod speaker;
#[cfg(feature = "client")]
pub use speaker::Speaker;
#[cfg(feature = "app")]
pub mod capture;
#[cfg(feature = "client")]
mod session;
#[cfg(feature = "video")]
pub mod video;
#[cfg(feature = "client")]
pub use session::{AudioOut, MAX_VOLUME, Person, Session, default_device};
#[cfg(feature = "video")]
pub use session::{Video, VideoFeed, VideoOut};

use std::{
    collections::HashMap,
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

pub const HELLO: u8 = 0;
pub const CHALLENGE: u8 = 1;
pub const JOIN: u8 = 2;
pub const PEERS: u8 = 3;
pub const KEEPALIVE: u8 = 4;
pub const VOICE: u8 = 5;
/// HELLO is padded so the server never answers with more bytes than it got (no UDP amplification).
pub const HELLO_LEN: usize = 64;
pub const RATE: u32 = 48_000;
/// 10 ms Opus frames: low latency without doubling per-packet overhead like 5 ms would.
pub const FRAME: usize = 480;
pub const HEADER: usize = 13;
pub const TAG: usize = 16;
pub const MAX_OPUS: usize = 400;
pub const KEEPALIVE_EVERY: Duration = Duration::from_secs(2);
pub const MEMBER_TIMEOUT: Duration = Duration::from_secs(6);

pub type Key = [u8; 32];

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("générateur aléatoire indisponible");
    b
}

/// (auth, voice)
pub fn derive(secret: &Key) -> (Key, Key) {
    (
        blake3::derive_key("voix 2026 auth", secret),
        // "2": packets carry a copy of the previous frame since v0.6. Another key, so an older
        // client drops them (silence) instead of decoding them as noise.
        blake3::derive_key("voix 2026 voice 2", secret),
    )
}

pub fn invite(public_addr: &str, secret: &Key) -> String {
    format!(
        "{public_addr}/{}",
        secret
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Mic level (RMS) on the -60..0 dB meter, as 0..1. Same scale in the terminal client and the app
/// (and android/.../LevelMeter.java).
pub fn level_pos(rms: f32) -> f32 {
    ((20.0 * rms.max(1e-6).log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Longest name shown, in characters.
pub const NAME_MAX: usize = 24;

/// A player's name as shown to everyone: trimmed, no control characters, at most `NAME_MAX`
/// characters. None if nothing is left. Applied to our name and to the names we receive.
pub fn clean_name(s: &str) -> Option<String> {
    let name: String = s
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME_MAX)
        .collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_string())
}

pub fn parse_invite(s: &str) -> Option<(String, Key)> {
    let (addr, hex) = s.trim().rsplit_once('/')?;
    if hex.len() != 64 {
        return None;
    }
    let mut key = [0; 32];
    for (i, k) in key.iter_mut().enumerate() {
        *k = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some((addr.to_string(), key))
}

fn mac(key: &Key, data: &[u8]) -> blake3::Hash {
    blake3::keyed_hash(key, data)
}

/// Constant-time comparison of a received 32-byte tag.
fn tag_ok(expected: blake3::Hash, got: &[u8]) -> bool {
    <[u8; 32]>::try_from(got).is_ok_and(|g| expected == blake3::Hash::from(g))
}

pub fn cipher(voice: &Key) -> ChaCha20Poly1305 {
    ChaCha20Poly1305::new_from_slice(voice).unwrap()
}

/// Packet: `[VOICE, id(8), seq(4), opus, tag(16)]`. The caller writes opus at `pkt[HEADER..]`;
/// this encrypts it in place (no allocation: runs in the audio thread) and returns the packet length.
/// id is random per client run, so (id, seq) never repeats a nonce.
pub fn seal_voice(
    c: &ChaCha20Poly1305,
    id: [u8; 8],
    seq: u32,
    pkt: &mut [u8],
    opus_len: usize,
) -> usize {
    let end = HEADER + opus_len;
    pkt[0] = VOICE;
    pkt[1..9].copy_from_slice(&id);
    pkt[9..13].copy_from_slice(&seq.to_be_bytes());
    let nonce = Nonce::try_from(&pkt[1..13]).unwrap();
    let tag = c
        .encrypt_inout_detached(&nonce, &[], (&mut pkt[HEADER..end]).into())
        .expect("chiffrement");
    pkt[end..end + TAG].copy_from_slice(&tag);
    end + TAG
}

/// Decrypts in place; None if forged, corrupted or encrypted with another invite.
pub fn open_voice<'a>(c: &ChaCha20Poly1305, pkt: &'a mut [u8]) -> Option<([u8; 8], u32, &'a [u8])> {
    if pkt.len() < HEADER + TAG || pkt[0] != VOICE {
        return None;
    }
    let (head, rest) = pkt.split_at_mut(HEADER);
    let (opus, tag) = rest.split_at_mut(rest.len() - TAG);
    let nonce = Nonce::try_from(&head[1..13]).unwrap();
    c.decrypt_inout_detached(
        &nonce,
        &[],
        (&mut *opus).into(),
        &Tag::<ChaCha20Poly1305>::try_from(&*tag).unwrap(),
    )
    .ok()?;
    Some((
        head[1..9].try_into().unwrap(),
        u32::from_be_bytes(head[9..13].try_into().unwrap()),
        opus,
    ))
}

/// Marks packets as voice (DSCP EF) so Wi-Fi (WMM) and routers send them ahead of game/download traffic.
/// IPv4 only; ignored where the OS does not allow it (Windows needs a QoS policy).
pub fn voice_priority(sock: &UdpSocket) {
    let s = socket2::SockRef::from(sock);
    let _ = s.set_tos_v4(0xB8);
}

pub fn parse_peers(auth: &Key, pkt: &[u8]) -> Option<Vec<SocketAddr>> {
    if pkt.len() < 33 || pkt[0] != PEERS {
        return None;
    }
    let (body, tag) = pkt[1..].split_at(pkt.len() - 33);
    if !tag_ok(mac(auth, body), tag) {
        return None;
    }
    std::str::from_utf8(body)
        .ok()?
        .lines()
        .map(|l| l.parse().ok())
        .collect()
}

/// Handshake: HELLO → CHALLENGE(cookie) → JOIN(cookie, mac, name) → PEERS. None = wrong invite or
/// unreachable server. `name` goes to the server in clear (for its join announcement).
pub fn join(
    sock: &UdpSocket,
    server: SocketAddr,
    auth: &Key,
    name: &str,
    timeout: Duration,
) -> Option<Vec<SocketAddr>> {
    sock.set_read_timeout(Some(Duration::from_millis(300)))
        .ok()?;
    let deadline = Instant::now() + timeout;
    let mut buf = [0; 1500];
    sock.send_to(&[HELLO; HELLO_LEN], server).ok()?;
    while Instant::now() < deadline {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) if from == server && n == 33 && buf[0] == CHALLENGE => {
                let mut pkt = vec![JOIN];
                pkt.extend_from_slice(&buf[1..33]);
                pkt.extend_from_slice(mac(auth, &[&buf[1..33], name.as_bytes()].concat()).as_bytes());
                pkt.extend_from_slice(name.as_bytes());
                sock.send_to(&pkt, server).ok()?;
            }
            Ok((n, from)) if from == server => {
                if let Some(peers) = parse_peers(auth, &buf[..n]) {
                    return Some(peers);
                }
            }
            Ok(_) => {}
            Err(_) => {
                sock.send_to(&[HELLO; HELLO_LEN], server).ok()?;
            }
        }
    }
    None
}

/// Serveur : admet les invités, leur donne les adresses des autres pour le pair-à-pair,
/// et relaie la voix (chiffrée, illisible pour lui) en secours quand le direct ne passe pas.
/// `on_join(name, connected)` runs for each newcomer.
pub fn serve(sock: UdpSocket, auth: Key, mut on_join: impl FnMut(&str, usize)) {
    // Stateless cookies: proves the joiner owns its source address before we do any work for it.
    let cookie_key: Key = random();
    let cookie = |a: SocketAddr| mac(&cookie_key, a.to_string().as_bytes());
    let mut members: HashMap<SocketAddr, Instant> = HashMap::new();
    let mut pruned = Instant::now();
    let mut buf = [0; 1500];
    voice_priority(&sock);
    loop {
        // Errors include Windows' ICMP "connection reset" from a departed client: ignore them.
        let Ok((n, from)) = sock.recv_from(&mut buf) else {
            continue;
        };
        let pkt = &buf[..n];
        // An empty datagram has no type byte: indexing it would crash (and systemd restarts with a new invite).
        let Some(&kind) = pkt.first() else {
            continue;
        };
        if pruned.elapsed() > Duration::from_secs(1) {
            members.retain(|_, seen| seen.elapsed() < MEMBER_TIMEOUT);
            pruned = Instant::now();
        }
        let member = members.contains_key(&from);
        match kind {
            HELLO if n >= HELLO_LEN => {
                let mut reply = vec![CHALLENGE];
                reply.extend_from_slice(cookie(from).as_bytes());
                let _ = sock.send_to(&reply, from);
            }
            // Clients older than the name send exactly 65 bytes: same MAC with an empty name.
            JOIN if n >= 65
                && tag_ok(cookie(from), &pkt[1..33])
                && tag_ok(mac(&auth, &[&pkt[1..33], &pkt[65..]].concat()), &pkt[33..65]) =>
            {
                if !member {
                    let name = std::str::from_utf8(&pkt[65..])
                        .ok()
                        .and_then(clean_name)
                        .unwrap_or_else(|| "Quelqu'un".into());
                    // Name before the address: voix-invite greps the line ending in an invite.
                    println!("+ {name} {from} ({} connectés)", members.len() + 1);
                    on_join(&name, members.len() + 1);
                }
                members.insert(from, Instant::now());
                send_peers(&sock, &auth, &members, from);
            }
            KEEPALIVE if member => {
                members.insert(from, Instant::now());
                send_peers(&sock, &auth, &members, from);
            }
            VOICE if member => {
                for &m in members.keys().filter(|&&m| m != from) {
                    let _ = sock.send_to(pkt, m);
                }
            }
            _ => {}
        }
    }
}

fn send_peers(
    sock: &UdpSocket,
    auth: &Key,
    members: &HashMap<SocketAddr, Instant>,
    to: SocketAddr,
) {
    let body: String = members
        .keys()
        .filter(|&&m| m != to)
        .map(|m| format!("{m}\n"))
        .collect();
    let mut pkt = vec![PEERS];
    pkt.extend_from_slice(body.as_bytes());
    pkt.extend_from_slice(mac(auth, body.as_bytes()).as_bytes());
    let _ = sock.send_to(&pkt, to);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_roundtrip() {
        let k = random();
        assert_eq!(
            parse_invite(&invite("1.2.3.4:4000", &k)),
            Some(("1.2.3.4:4000".into(), k))
        );
        assert_eq!(parse_invite("1.2.3.4:4000/zz"), None);
    }

    fn sealed(c: &ChaCha20Poly1305, seq: u32, opus: &[u8]) -> Vec<u8> {
        let mut pkt = [0; HEADER + MAX_OPUS + TAG];
        pkt[HEADER..HEADER + opus.len()].copy_from_slice(opus);
        let n = seal_voice(c, [7; 8], seq, &mut pkt, opus.len());
        pkt[..n].to_vec()
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  Léa \n"), Some("Léa".into()));
        assert_eq!(clean_name("a\u{7}b\u{1b}[31m"), Some("ab[31m".into()));
        assert_eq!(clean_name(" \t "), None);
        assert_eq!(
            clean_name(&"é".repeat(40)).unwrap().chars().count(),
            NAME_MAX
        );
    }

    #[test]
    fn level_scale() {
        assert_eq!(level_pos(0.0), 0.0);
        assert_eq!(level_pos(0.01), 1.0 / 3.0); // -40 dB, the default threshold
        assert_eq!(level_pos(1.0), 1.0);
    }

    #[test]
    fn voice_is_authenticated() {
        let c = cipher(&random());
        let pkt = sealed(&c, 42, b"opus");
        assert_eq!(
            open_voice(&c, &mut pkt.clone()),
            Some(([7; 8], 42, &b"opus"[..]))
        );
        let mut bad = pkt.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(open_voice(&c, &mut bad), None);
        assert_eq!(open_voice(&cipher(&random()), &mut pkt.clone()), None);
    }

    /// Clients send their voice to every address in this list: a forged one would turn them into
    /// a traffic flood towards any machine.
    #[test]
    fn peer_list_is_authenticated() {
        let auth = random();
        let body = b"1.2.3.4:5000\n";
        let pkt = [&[PEERS][..], body, mac(&auth, body).as_bytes()].concat();
        assert_eq!(
            parse_peers(&auth, &pkt),
            Some(vec!["1.2.3.4:5000".parse().unwrap()])
        );
        let mut forged = pkt.clone();
        forged[1] = b'9';
        assert_eq!(parse_peers(&auth, &forged), None);
        assert_eq!(parse_peers(&random(), &pkt), None);
    }

    #[test]
    fn server_admits_only_invited_and_relays_only_members() {
        let secret = random();
        let (auth, _) = derive(&secret);
        let srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = srv.local_addr().unwrap();
        let (tx, joined) = std::sync::mpsc::channel();
        std::thread::spawn(move || serve(srv, auth, move |n, c| tx.send((n.to_string(), c)).unwrap()));
        let sock = || UdpSocket::bind("127.0.0.1:0").unwrap();
        let t = Duration::from_secs(2);

        let (a, b, intruder) = (sock(), sock(), sock());
        intruder.send_to(&[], addr).unwrap(); // must not crash the server
        assert_eq!(join(&a, addr, &auth, "Léa", t), Some(vec![]));
        assert_eq!(joined.recv().unwrap(), ("Léa".into(), 1));
        // No name: what an older client sends.
        assert_eq!(
            join(&b, addr, &auth, "", t),
            Some(vec![a.local_addr().unwrap()])
        );
        assert_eq!(joined.recv().unwrap(), ("Quelqu'un".into(), 2));
        assert_eq!(
            join(&intruder, addr, &random(), "Intrus", Duration::from_millis(700)),
            None
        );
        assert!(joined.try_recv().is_err());

        intruder.send_to(&[VOICE, 1], addr).unwrap();
        a.send_to(&[VOICE, 2], addr).unwrap();
        let mut buf = [0; 16];
        let (n, _) = b.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], &[VOICE, 2]);
    }
}
