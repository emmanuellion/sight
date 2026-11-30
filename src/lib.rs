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
pub mod store;
pub mod links;
#[cfg(feature = "client")]
pub use session::{
    AudioOut, CHAT_TEXT, ChatLine, LinkPreview, MAX_VOLUME, Person, Reaction, Sample, Session, SharedFile, Transfer, default_device,
    safe_name,
};
#[cfg(feature = "video")]
pub use session::{Reception, Video, VideoFeed, VideoOut};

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
/// Server → client: the players whose version differs from the client's (see `serve`).
pub const VERSIONS: u8 = 6;
/// Text chat. Client → server: `[CHAT, message]`, the message sealed like voice (`seal_voice`):
/// the server keeps it without reading it. Server → client: `[CHAT, epoch(4), index(4), message]`.
pub const CHAT: u8 = 7;
/// Client → server: `[CHAT_SYNC, count(4)]`, how many messages it has; the server sends the next.
/// Server → client, once that answer reaches the end: `[CHAT_SYNC, epoch(4), count(4)]`, the
/// chat has `count` messages: the client has the history (older clients ignore it).
pub const CHAT_SYNC: u8 = 8;
/// Shared files, kept by the server on its disk while someone is in the call. Sealed with a key
/// of their own, sent in the chat: the server keeps them without reading them.
/// Client → server: `[FILE_NEW, id(8), size(8)]`, a file of `size` bytes is coming; answered
/// `[FILE_NEW, id, status]` (FILE_OK, FILE_TOO_BIG, FILE_FULL).
pub const FILE_NEW: u8 = 9;
/// Client → server: `[FILE_PUT, id, index(4), sealed chunk]`; answered `[FILE_PUT, id, index]`.
pub const FILE_PUT: u8 = 10;
/// Client → server: `[FILE_GET, id, index(4), count(1)]`, answered `[FILE_GET, id, index, sealed
/// chunk]` for each chunk once the file is complete, or `[FILE_GET, id]`: no such file (any more).
pub const FILE_GET: u8 = 11;
/// Client → server: `[SKIP, (id(8), stream(1))*]`, how we take player `id`'s videos: without
/// their camera (CAMERA_STREAM), without their screen and its sound (SCREEN_STREAM), or their
/// screen in its light version (SCREEN_LOW_STREAM, see `wants`). Sent with each keepalive, the
/// whole list each time (empty: everything as sent, no light version).
pub const SKIP: u8 = 12;
/// Most entries a SKIP keeps.
const SKIP_MAX: usize = 64;
/// Sequence numbers: bit 31 presence, bit 30 relayed (video, screen sound, stats, chat), and
/// for relayed ones bits 27-29 the stream, so the server can leave out a stream someone does not
/// want (see SKIP) without reading it. 0: the rest (stats, chat, image requests, typing).
pub const STREAM_SHIFT: u32 = 27;
pub const CAMERA_STREAM: u8 = 1;
pub const SCREEN_STREAM: u8 = 2;
/// A shared screen's light version (small, few images a second), sent only while someone asks.
pub const SCREEN_LOW_STREAM: u8 = 3;
pub const SCREEN_SOUND_STREAM: u8 = 4;

/// The stream a sealed packet's sequence number belongs to (see STREAM_SHIFT): 0 for voice,
/// presence and the rest.
pub fn stream_of(seq: u32) -> u8 {
    match seq >> 30 {
        1 => (seq >> STREAM_SHIFT & 7) as u8,
        _ => 0,
    }
}

/// Whether a receiver takes `stream` of some player, `has(s)` telling if its SKIP list names
/// that player with `s`. Shared by the server (which leaves the rest out) and the clients (which
/// drop what still comes: an older server, the direct path).
pub fn wants(has: impl Fn(u8) -> bool, stream: u8) -> bool {
    match stream {
        CAMERA_STREAM => !has(CAMERA_STREAM),
        SCREEN_STREAM => !has(SCREEN_STREAM) && !has(SCREEN_LOW_STREAM),
        SCREEN_LOW_STREAM => has(SCREEN_LOW_STREAM),
        SCREEN_SOUND_STREAM => !has(SCREEN_STREAM),
        _ => true,
    }
}
pub const FILE_OK: u8 = 0;
pub const FILE_TOO_BIG: u8 = 1;
pub const FILE_FULL: u8 = 2;
/// Bytes of a file per packet: within the smallest MTU (1280) once sealed, with the header.
pub const CHUNK: usize = 1200;
/// Largest file shared: 1 GB.
pub const FILE_MAX: u64 = 1 << 30;
/// Longest sealed chat message, so a packet stays within 1500 bytes.
pub const CHAT_MAX: usize = 1400;
/// This build's version, sent to the server with each keepalive: the release tag, else
/// `git describe` (set by build.rs).
pub const VERSION: &str = env!("SIGHT_VERSION");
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
        // "voix": the app's former name. Part of the protocol: changing it splits the calls.
        blake3::derive_key("voix 2026 auth", secret),
        // "2": packets carry a copy of the previous frame since v0.6. Another key, so an older
        // client drops them (silence) instead of decoding them as noise.
        blake3::derive_key("voix 2026 voice 2", secret),
    )
}

pub fn invite(public_addr: &str, secret: &Key) -> String {
    format!("{public_addr}/{}", hex(secret))
}

/// Bytes as lowercase hex.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// `N` bytes back from `hex`; None if it is not exactly that.
pub fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let mut out = [0; N];
    if s.len() != 2 * N {
        return None;
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Mic level (RMS) on the -60..0 dB meter, as 0..1. Same scale in the terminal client and the app
/// (and android/.../LevelMeter.java).
pub fn level_pos(rms: f32) -> f32 {
    ((20.0 * rms.max(1e-6).log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Every emoji a reaction can use (Unicode 14, what macOS 12.3 and Windows 10 draw), by group:
/// a line "#Group" starts one, then a line per emoji, "emoji\twords to search it by" (French
/// names and keywords from CLDR, then English).
#[cfg(feature = "client")]
pub const EMOJIS: &str = include_str!("../assets/emojis.txt");

/// The reactions offered first: the last used, newest first, then these.
pub const REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🎉"];

/// `recent` once `emoji` is used: it goes first, the list stays REACTIONS long, topped up with
/// REACTIONS.
pub fn used_emoji(recent: &[String], emoji: &str) -> Vec<String> {
    let mut list = vec![emoji.to_string()];
    for e in recent.iter().map(String::as_str).chain(REACTIONS) {
        if list.len() < REACTIONS.len() && !list.iter().any(|l| l == e) {
            list.push(e.to_string());
        }
    }
    list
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
    let (addr, key) = s.trim().rsplit_once('/')?;
    Some((addr.to_string(), unhex(key)?))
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

/// The text of a packet the server signed: `[kind, body, mac(auth, prefix + body)]`. None if it
/// is another kind, forged, or not text.
fn signed_body<'a>(auth: &Key, kind: u8, prefix: &[u8], pkt: &'a [u8]) -> Option<&'a str> {
    if pkt.len() < 33 || pkt[0] != kind {
        return None;
    }
    let (body, tag) = pkt[1..].split_at(pkt.len() - 33);
    if !tag_ok(mac(auth, &[prefix, body].concat()), tag) {
        return None;
    }
    std::str::from_utf8(body).ok()
}

pub fn parse_peers(auth: &Key, pkt: &[u8]) -> Option<Vec<SocketAddr>> {
    (signed_body(auth, PEERS, &[], pkt)?.lines())
        .map(|l| l.parse().ok())
        .collect()
}

/// A VERSIONS packet: (name, version) of each player whose version is not ours; version "" for
/// a client too old to send one.
pub fn parse_versions(auth: &Key, pkt: &[u8]) -> Option<Vec<(String, String)>> {
    // The type byte in the MAC too: a PEERS body cannot pass for this one.
    signed_body(auth, VERSIONS, &[VERSIONS], pkt)?
        .lines()
        .map(|l| {
            let (version, name) = l.split_once('\t')?;
            Some((name.to_string(), version.to_string()))
        })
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
    // No route for a moment (Wi-Fi to 4G): tried again until the deadline, not given up.
    let _ = sock.send_to(&[HELLO; HELLO_LEN], server);
    while Instant::now() < deadline {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) if from == server && n == 33 && buf[0] == CHALLENGE => {
                let mut pkt = vec![JOIN];
                pkt.extend_from_slice(&buf[1..33]);
                pkt.extend_from_slice(mac(auth, &[&buf[1..33], name.as_bytes()].concat()).as_bytes());
                pkt.extend_from_slice(name.as_bytes());
                let _ = sock.send_to(&pkt, server);
            }
            Ok((n, from)) if from == server => {
                if let Some(peers) = parse_peers(auth, &buf[..n]) {
                    return Some(peers);
                }
            }
            Ok(_) => {}
            Err(e) => {
                if !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
                    std::thread::sleep(Duration::from_millis(100)); // failing at once: no spinning
                }
                let _ = sock.send_to(&[HELLO; HELLO_LEN], server);
            }
        }
    }
    None
}

/// A player the server admitted.
struct Member {
    seen: Instant,
    name: String,
    /// Sent with their keepalives; None for a client older than the version check.
    version: Option<String>,
    /// The streams they do not want relayed to them: (sender id, stream), see SKIP.
    skip: Vec<([u8; 8], u8)>,
}

/// Chat messages a sync answers with at most: a joiner gets a long chat over a few keepalives.
pub const CHAT_BATCH: usize = 32;
/// Chat messages kept per call: about 3 MB.
const CHAT_KEPT: usize = 2000;

/// Serveur : admet les invités, leur donne les adresses des autres pour le pair-à-pair,
/// et relaie la voix (chiffrée, illisible pour lui) en secours quand le direct ne passe pas.
/// Garde aussi le chat et les fichiers partagés (chiffrés eux aussi, les fichiers dans `files`)
/// tant que quelqu'un est dans l'appel.
/// `on_change(name, connected, joined)` runs for each arrival (`joined`) and each departure
/// worth telling: a player is gone MEMBER_TIMEOUT after their last packet (the server cannot
/// read the voice channel's goodbye). Players go by name: someone back within `quiet` (network
/// drop, restart) neither left nor joined, and a departure is told once they stayed away that long.
pub fn serve(
    sock: UdpSocket,
    auth: Key,
    quiet: Duration,
    files: &std::path::Path,
    mut on_change: impl FnMut(&str, usize, bool),
) {
    let mut store = store::Store::new(files);
    // Stateless cookies: proves the joiner owns its source address before we do any work for it.
    let cookie_key: Key = random();
    let cookie = |a: SocketAddr| mac(&cookie_key, a.to_string().as_bytes());
    let mut members: HashMap<SocketAddr, Member> = HashMap::new();
    // Names no longer in the call, since when: their departure is told after `quiet`.
    let mut away: HashMap<String, Instant> = HashMap::new();
    // The chat, sealed messages in order. A new epoch each time the call empties: a client
    // holding an older chat starts over.
    let (mut chat, mut epoch): (Vec<Vec<u8>>, [u8; 4]) = (Vec::new(), random());
    let mut pruned = Instant::now();
    let mut buf = [0; 1500];
    voice_priority(&sock);
    // recv_from returns at least once a second: the last player's departure is announced
    // even when no packet comes any more.
    let _ = sock.set_read_timeout(Some(Duration::from_secs(1)));
    loop {
        if pruned.elapsed() >= Duration::from_secs(1) {
            let gone: Vec<_> = (members.extract_if(|_, m| m.seen.elapsed() >= MEMBER_TIMEOUT)).collect();
            for (addr, m) in gone {
                println!("- {} {addr} ({} connectés)", m.name, members.len());
                // Still there from another address (rejoined after a network change): not gone.
                if !members.values().any(|o| o.name == m.name) {
                    away.entry(m.name).or_insert_with(Instant::now);
                }
            }
            let told: Vec<String> = (away.extract_if(|_, t| t.elapsed() >= quiet))
                .map(|(name, _)| name)
                .collect();
            // Two told at once: the first announced leaves the second still counted.
            let mut left = members.len() + told.len();
            for name in told {
                left -= 1;
                on_change(&name, left, false);
            }
            if members.is_empty() && !chat.is_empty() {
                chat.clear();
                epoch = random();
            }
            if members.is_empty() && !store.is_empty() {
                store.clear();
            }
            pruned = Instant::now();
        }
        // Errors include Windows' ICMP "connection reset" from a departed client, and the
        // timeout: ignore them.
        let Ok((n, from)) = sock.recv_from(&mut buf) else {
            continue;
        };
        let pkt = &buf[..n];
        // An empty datagram has no type byte: indexing it would crash (and systemd restarts with a new invite).
        let Some(&kind) = pkt.first() else {
            continue;
        };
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
                if let Some(m) = members.get_mut(&from) {
                    m.seen = Instant::now();
                } else {
                    let name = std::str::from_utf8(&pkt[65..])
                        .ok()
                        .and_then(clean_name)
                        .unwrap_or_else(|| "Quelqu'un".into());
                    // Name before the address: sight-invite greps the line ending in an invite.
                    println!("+ {name} {from} ({} connectés)", members.len() + 1);
                    let back = away.remove(&name).is_some() || members.values().any(|o| o.name == name);
                    if !back {
                        on_change(&name, members.len() + 1, true);
                    }
                    let version = None; // comes with the first keepalive, right after
                    let seen = Instant::now();
                    members.insert(from, Member { seen, name, version, skip: vec![] });
                }
                send_peers(&sock, &auth, &members, from);
            }
            KEEPALIVE if member => {
                let m = members.get_mut(&from).unwrap();
                m.seen = Instant::now();
                // `[KEEPALIVE, version]` since the version check; older clients send the byte alone.
                if n > 1 {
                    m.version = std::str::from_utf8(&pkt[1..]).ok().and_then(clean_name);
                }
                send_peers(&sock, &auth, &members, from);
                send_versions(&sock, &auth, &members, from);
            }
            VOICE if member => {
                // A stream some do not want (SKIP): not sent to them, their download spared.
                let stream = match pkt.get(1..HEADER) {
                    Some(h) => {
                        let stream = stream_of(u32::from_be_bytes(h[8..12].try_into().unwrap()));
                        Some((<[u8; 8]>::try_from(&h[..8]).unwrap(), stream)).filter(|_| stream != 0)
                    }
                    None => None,
                };
                for (&m, mm) in members.iter().filter(|&(&m, _)| m != from) {
                    if stream.is_none_or(|(id, s)| wants(|k| mm.skip.contains(&(id, k)), s)) {
                        let _ = sock.send_to(pkt, m);
                    }
                }
            }
            SKIP if member => {
                let m = members.get_mut(&from).unwrap();
                m.skip = (pkt[1..].chunks_exact(9).take(SKIP_MAX))
                    .map(|e| (e[..8].try_into().unwrap(), e[8]))
                    .collect();
            }
            CHAT if member && n > 1 + HEADER + TAG && n <= 1 + CHAT_MAX && pkt[1] == VOICE => {
                let sealed = &pkt[1..];
                // Its nonce (sender id, number) tells a message sent again (our answer was lost).
                match chat.iter().position(|m| m[1..HEADER] == sealed[1..HEADER]) {
                    Some(i) => send_chat(&sock, epoch, i, &chat[i], from),
                    // shortcut: a full chat refuses new messages (the sender is told), drop the
                    // oldest with a moving first index if calls ever get that chatty.
                    None if chat.len() < CHAT_KEPT => {
                        chat.push(sealed.to_vec());
                        for &m in members.keys() {
                            send_chat(&sock, epoch, chat.len() - 1, sealed, m);
                        }
                    }
                    None => {}
                }
            }
            FILE_NEW if member && n == 17 => {
                let id: [u8; 8] = pkt[1..9].try_into().unwrap();
                let status = store.create(id, u64::from_be_bytes(pkt[9..17].try_into().unwrap()));
                let _ = sock.send_to(&[&pkt[..9], &[status]].concat(), from);
            }
            FILE_PUT if member && n > 13 => {
                let id = pkt[1..9].try_into().unwrap();
                let index = u32::from_be_bytes(pkt[9..13].try_into().unwrap());
                if store.put(id, index, &pkt[13..]) {
                    let _ = sock.send_to(&pkt[..13], from);
                }
            }
            FILE_GET if member && n == 14 => {
                let id = pkt[1..9].try_into().unwrap();
                let index = u32::from_be_bytes(pkt[9..13].try_into().unwrap());
                let head = &pkt[..9];
                let mut out = [0; 13 + CHUNK + TAG];
                // shortcut: read from disk in the relay's thread (the page cache, mostly: just
                // written); a thread of its own if voice waits behind slow disks.
                let found = store.get(id, index, pkt[13] as u32, |i, sealed| {
                    out[..9].copy_from_slice(head);
                    out[9..13].copy_from_slice(&i.to_be_bytes());
                    out[13..13 + sealed.len()].copy_from_slice(sealed);
                    let _ = sock.send_to(&out[..13 + sealed.len()], from);
                });
                if !found {
                    let _ = sock.send_to(head, from);
                }
            }
            CHAT_SYNC if member && n == 5 => {
                let have = u32::from_be_bytes(pkt[1..5].try_into().unwrap()) as usize;
                for (i, m) in chat.iter().enumerate().skip(have).take(CHAT_BATCH) {
                    send_chat(&sock, epoch, i, m, from);
                }
                if have + CHAT_BATCH >= chat.len() {
                    let end = [&[CHAT_SYNC][..], &epoch, &(chat.len() as u32).to_be_bytes()].concat();
                    let _ = sock.send_to(&end, from);
                }
            }
            _ => {}
        }
    }
}

fn send_chat(sock: &UdpSocket, epoch: [u8; 4], index: usize, sealed: &[u8], to: SocketAddr) {
    let pkt = [&[CHAT][..], &epoch, &(index as u32).to_be_bytes(), sealed].concat();
    let _ = sock.send_to(&pkt, to);
}

/// To a client that sent its version: the players with another one (or none), "version\tname"
/// per line. Empty when all agree, so a warning goes away once everyone updated. Names and
/// versions have no tab or line break (`clean_name`).
fn send_versions(sock: &UdpSocket, auth: &Key, members: &HashMap<SocketAddr, Member>, to: SocketAddr) {
    let Some(mine) = members.get(&to).and_then(|m| m.version.as_ref()) else {
        return; // too old to read this packet
    };
    let body: String = (members.iter())
        .filter(|&(&a, m)| a != to && m.version.as_ref() != Some(mine))
        .map(|(_, m)| format!("{}\t{}\n", m.version.as_deref().unwrap_or(""), m.name))
        .collect();
    let mut pkt = vec![VERSIONS];
    pkt.extend_from_slice(body.as_bytes());
    pkt.extend_from_slice(mac(auth, &[&[VERSIONS], body.as_bytes()].concat()).as_bytes());
    let _ = sock.send_to(&pkt, to);
}

fn send_peers(
    sock: &UdpSocket,
    auth: &Key,
    members: &HashMap<SocketAddr, Member>,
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

    /// A folder of its own for a test server's files.
    fn test_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("sight-test-{name}-{}", std::process::id()))
    }

    fn sealed(c: &ChaCha20Poly1305, seq: u32, opus: &[u8]) -> Vec<u8> {
        let mut pkt = [0; HEADER + MAX_OPUS + TAG];
        pkt[HEADER..HEADER + opus.len()].copy_from_slice(opus);
        let n = seal_voice(c, [7; 8], seq, &mut pkt, opus.len());
        pkt[..n].to_vec()
    }

    #[test]
    fn last_used_emojis_come_first() {
        let r = used_emoji(&[], "🔥");
        assert_eq!(r, ["🔥", "👍", "❤️", "😂", "😮", "😢"]);
        assert_eq!(used_emoji(&r, "😂"), ["😂", "🔥", "👍", "❤️", "😮", "😢"]);
        assert_eq!(used_emoji(&r, "🔥"), r);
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
        std::thread::spawn(move || {
            serve(srv, auth, Duration::ZERO, &test_dir("relay"), move |n, c, j| tx.send((n.to_string(), c, j)).unwrap())
        });
        let sock = || UdpSocket::bind("127.0.0.1:0").unwrap();
        let t = Duration::from_secs(2);

        let (a, b, intruder) = (sock(), sock(), sock());
        intruder.send_to(&[], addr).unwrap(); // must not crash the server
        assert_eq!(join(&a, addr, &auth, "Léa", t), Some(vec![]));
        assert_eq!(joined.recv().unwrap(), ("Léa".into(), 1, true));
        // No name: what an older client sends.
        assert_eq!(
            join(&b, addr, &auth, "", t),
            Some(vec![a.local_addr().unwrap()])
        );
        assert_eq!(joined.recv().unwrap(), ("Quelqu'un".into(), 2, true));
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

        // Versions: Léa sends hers, b (an older client) none, so Léa is told b is behind.
        let versions = |s: &UdpSocket, v: &str| {
            s.set_read_timeout(Some(t)).unwrap();
            s.send_to(&[&[KEEPALIVE], v.as_bytes()].concat(), addr).unwrap();
            let mut buf = [0; 1500];
            loop {
                let (n, _) = s.recv_from(&mut buf).unwrap();
                if let Some(v) = parse_versions(&auth, &buf[..n]) {
                    return v;
                }
            }
        };
        assert_eq!(versions(&a, "v1"), [("Quelqu'un".into(), String::new())]);
        assert_eq!(versions(&b, "v2"), [("Léa".into(), "v1".into())]);
        assert_eq!(versions(&b, "v1"), []);
        assert_eq!(versions(&a, "v1"), []);

        // Both go quiet: each departure is announced, counting who is still there.
        // (Who goes first depends on the prune's timing.)
        let gone = [0, 1].map(|_| joined.recv_timeout(MEMBER_TIMEOUT * 2).unwrap());
        let mut names = gone.clone().map(|g| g.0);
        names.sort();
        assert_eq!(names, ["Léa", "Quelqu'un"]);
        assert_eq!(gone.map(|g| (g.1, g.2)), [(1, false), (0, false)]);
    }

    /// A player who skips someone's camera (SKIP) no longer gets it from the server; the others
    /// do, and the rest of that player's packets still reach everyone.
    #[test]
    fn skipped_streams_are_not_relayed() {
        let (auth, _) = derive(&random());
        let srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = srv.local_addr().unwrap();
        std::thread::spawn(move || serve(srv, auth, Duration::ZERO, &test_dir("skip"), |_, _, _| {}));
        let t = Duration::from_secs(2);
        let sock = || {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
            s
        };
        let (a, b, c) = (sock(), sock(), sock());
        for (s, name) in [(&a, "A"), (&b, "B"), (&c, "C")] {
            join(s, addr, &auth, name, t).unwrap();
        }
        // A packet from A: its id, and a sequence number of `stream`.
        let from_a = |stream: u8| {
            let seq = 1 << 30 | (stream as u32) << STREAM_SHIFT | 5;
            [&[VOICE][..], &[7; 8], &seq.to_be_bytes(), &[0; 20]].concat()
        };
        // The next voice-type packet `s` gets.
        let got = |s: &UdpSocket| {
            let mut buf = [0; 1500];
            while let Ok((n, _)) = s.recv_from(&mut buf) {
                if buf[0] == VOICE {
                    return Some(buf[..n].to_vec());
                }
            }
            None
        };
        b.send_to(&[&[SKIP][..], &[7; 8], &[CAMERA_STREAM]].concat(), addr).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        a.send_to(&from_a(CAMERA_STREAM), addr).unwrap();
        assert_eq!(got(&c), Some(from_a(CAMERA_STREAM)));
        assert_eq!(got(&b), None);
        a.send_to(&from_a(SCREEN_STREAM), addr).unwrap();
        assert_eq!(got(&b), Some(from_a(SCREEN_STREAM)));
        assert_eq!(got(&c), Some(from_a(SCREEN_STREAM)));
        // The light screen: only to who asks, instead of the full one; the sound still comes.
        a.send_to(&from_a(SCREEN_LOW_STREAM), addr).unwrap();
        assert_eq!(got(&b), None);
        b.send_to(&[&[SKIP][..], &[7; 8], &[SCREEN_LOW_STREAM]].concat(), addr).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        for s in [SCREEN_STREAM, SCREEN_LOW_STREAM, SCREEN_SOUND_STREAM] {
            a.send_to(&from_a(s), addr).unwrap();
        }
        assert_eq!(got(&b), Some(from_a(SCREEN_LOW_STREAM)));
        assert_eq!(got(&b), Some(from_a(SCREEN_SOUND_STREAM)));
        assert_eq!(got(&c), Some(from_a(SCREEN_STREAM)));
        assert_eq!(got(&c), Some(from_a(SCREEN_SOUND_STREAM)), "not the light one");
        // Taken again: an empty list.
        b.send_to(&[SKIP], addr).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        a.send_to(&from_a(CAMERA_STREAM), addr).unwrap();
        assert_eq!(got(&b), Some(from_a(CAMERA_STREAM)));
        assert_eq!(stream_of(0x4000_0001), 0);
        assert_eq!(stream_of(0x8000_0000 | 1 << STREAM_SHIFT), 0, "presence");
    }

    /// The same player again from another address (Wi-Fi to 4G) is not announced. The chat is
    /// sent to everyone, sent again without a copy, and synced to whoever joins later.
    #[test]
    fn rejoins_are_quiet_and_chat_is_kept() {
        let (auth, voice) = derive(&random());
        let srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = srv.local_addr().unwrap();
        let (tx, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let quiet = Duration::from_secs(3600);
            serve(srv, auth, quiet, &test_dir("chat"), move |n, c, j| tx.send((n.to_string(), c, j)).unwrap())
        });
        let t = Duration::from_secs(2);
        let sock = || {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
            s
        };
        // The next chat packet `s` gets, None if none comes.
        let chat = |s: &UdpSocket| {
            let mut buf = [0; 1500];
            while let Ok((n, _)) = s.recv_from(&mut buf) {
                if buf[0] == CHAT {
                    return Some(buf[..n].to_vec());
                }
            }
            None
        };
        let (a, a2, b, late) = (sock(), sock(), sock(), sock());
        join(&a, addr, &auth, "Léa", t).unwrap();
        assert_eq!(told.recv().unwrap(), ("Léa".into(), 1, true));
        join(&a2, addr, &auth, "Léa", t).unwrap();
        join(&b, addr, &auth, "Tom", t).unwrap();
        assert_eq!(told.recv().unwrap(), ("Tom".into(), 3, true)); // Léa's second join: not told

        let msg = sealed(&cipher(&voice), 1, b"Lea\nsalut");
        let send = [&[CHAT][..], &msg].concat();
        a.send_to(&send, addr).unwrap();
        let got = chat(&b).unwrap();
        assert_eq!((&got[5..9], &got[9..]), (&[0, 0, 0, 0][..], &msg[..]));
        assert_eq!(chat(&a).unwrap(), got); // the sender's answer
        a.send_to(&send, addr).unwrap(); // its answer lost: sent again
        assert_eq!(chat(&a).unwrap(), got);
        assert_eq!(chat(&b), None); // not a second message

        join(&late, addr, &auth, "Zoé", t).unwrap();
        late.send_to(&[CHAT_SYNC, 0, 0, 0, 0], addr).unwrap();
        assert_eq!(chat(&late).unwrap(), got);
        late.send_to(&[CHAT_SYNC, 0, 0, 0, 1], addr).unwrap();
        assert_eq!(chat(&late), None);
        // Each answer that reaches the end says how many there are.
        late.send_to(&[CHAT_SYNC, 0, 0, 0, 1], addr).unwrap();
        let mut buf = [0; 64];
        let end = loop {
            let (n, _) = late.recv_from(&mut buf).unwrap();
            if buf[0] == CHAT_SYNC {
                break buf[..n].to_vec();
            }
        };
        assert_eq!(&end[5..], &[0, 0, 0, 1]);
    }
}
