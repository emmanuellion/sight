//! Appel vocal côté client, partagé par le client terminal et l'appli Android.

use crate::*;
use chacha20poly1305::ChaCha20Poly1305;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, DeviceId, ErrorKind, SampleFormat, StreamConfig, SupportedBufferSize,
    SupportedStreamConfigRange,
};
use nnnoiseless::DenoiseState;
use sonora::{AudioProcessing, config::EchoCanceller};
use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    error::Error,
    net::{SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// Voice gate stays open 300 ms after the last loud frame so word endings are not cut.
const HANG_FRAMES: u32 = 30;
/// Short, so the receive thread notices the hang-up.
const RECV_TIMEOUT: Duration = Duration::from_millis(500);
/// After the server forgot us: how long to try rejoining before the call is over.
const REJOIN_FOR: Duration = Duration::from_secs(5);
/// Sequence numbers with this bit carry presence (name, mute state), not voice.
const PRESENCE: u32 = 1 << 31;
/// And these (without PRESENCE) video. Voice numbers stay below: 124 days of talking.
const VIDEO: u32 = 1 << 30;
/// Someone shows as talking while their voice arrived this recently.
const TALK_SHOWN: Duration = Duration::from_millis(200);
/// Presence flag: "I am hanging up". The others play the leave sound at once instead of after
/// MEMBER_TIMEOUT, and forget us. Older clients ignore it.
const LEAVING: u8 = 4;
/// Sequence number of that last presence: never reached by the others (2^31 of them, one every
/// 2 s). Sent twice, the same packet: same nonce, same content, nothing leaks.
const BYE_SEQ: u32 = u32::MAX;
/// Who is already in the call when we join shows up within one presence (2 s): no join sound
/// for them, ours plays instead.
const SETTLING: Duration = Duration::from_secs(3);
/// Length of the join and leave sounds.
const CHIME: Duration = Duration::from_millis(240);

/// The sound of each player: their voice, and their shared screen's sound (each its own buffer).
type Speakers = Arc<Mutex<HashMap<([u8; 8], Track), Speaker>>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Track {
    Voice,
    Screen,
}

/// First byte of a relayed payload (VIDEO sequence numbers) carrying a shared screen's sound.
/// Video payloads use 0 to 2 (see video.rs): every client tells them apart, video or not.
const SCREEN_AUDIO: u8 = 3;
/// And `[STATS, ping (2 bytes, ms)]`: our round trip to the server, sent with each keepalive.
/// Older clients drop it (too short for video).
const STATS: u8 = 4;
/// The stream (see STREAM_SHIFT) a relayed payload belongs to, by its first byte: a camera's
/// images (video.rs's CAMERA), a screen's images (SCREEN), its light version's (SCREEN_LIGHT),
/// its sound, else 0.
fn payload_stream(payload: &[u8]) -> u8 {
    match payload.first() {
        Some(&0) => CAMERA_STREAM,
        Some(&1) => SCREEN_STREAM,
        Some(&5) => SCREEN_LOW_STREAM,
        Some(&SCREEN_AUDIO) => SCREEN_SOUND_STREAM,
        _ => 0,
    }
}

/// `[TYPING]`: "I am writing in the chat", relayed, every 2 s while typing. Older clients drop it.
const TYPING: u8 = 7;
/// Someone shows as writing this long after they last said so.
const TYPING_SHOWN: Duration = Duration::from_secs(4);
/// Samples of a connection kept: 5 minutes, one per keepalive.
const HISTORY_LEN: usize = 150;

/// A connection at one moment (see `Session::history`): round trip to the server (ms), and the
/// share of voice lost (%), when known.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Sample {
    pub ping: Option<u16>,
    pub loss: Option<u8>,
}

/// Someone counts as reached directly while their packets came straight this recently
/// (their presence comes every 2 s on each path).
const DIRECT_SHOWN: Duration = Duration::from_secs(5);
/// Voice packets per loss measure: 1 s of talking.
const LOSS_WINDOW: u32 = 100;
/// A loss measure shows this long after it was made: they may have stopped talking.
const LOSS_SHOWN: Duration = Duration::from_secs(10);
/// Presence flag: "send me what goes through the server (video, screen sound) straight": the
/// direct path from you is as good as the server's. Only in a call of two.
const DIRECT: u8 = 8;
/// Their packets came straight this recently: the direct path is up, what goes through the
/// server can go straight instead.
const DIRECT_ALIVE: Duration = Duration::from_secs(3);
/// Packets sent both ways per measure of the two paths: half a second of talking. Silent, the
/// presences (one every 2 s) make one in 20 s.
const PATH_WINDOW: u32 = 50;
const PATH_SILENT: (u32, Duration) = (10, Duration::from_secs(20));

#[cfg(feature = "video")]
mod video;
#[cfg(feature = "video")]
pub use video::{Reception, Video, VideoFeed, VideoOut};
mod files;
pub use files::{SharedFile, Transfer, safe_name};

/// Another player, as last heard: their presence every 2 s, their voice as it comes.
struct Member {
    /// Their name as they send it.
    raw: String,
    /// As shown, unique in the call: `raw`, or "Léa (2)" when someone else goes by it already.
    /// Volumes and camera tiles go by it.
    name: String,
    muted: bool,
    deafened: bool,
    seen: Instant,
    spoke: Option<Instant>,
    /// Their last packet that came straight from them, not through the server, and from where.
    direct: Option<Instant>,
    addr: Option<SocketAddr>,
    /// They asked for what goes through the server, straight (DIRECT in their presence).
    wants_direct: bool,
    paths: Paths,
    /// Their round trip to the server (ms), as they last told.
    ping: Option<u16>,
    loss: Loss,
    /// How evenly their voice arrives (see Jitter).
    jitter: Jitter,
    /// What comes from them, all paths.
    down: Meter,
    /// When they last said they were writing in the chat.
    typing: Option<Instant>,
    /// Their connection, one sample every 2 s (see `Session::history`).
    history: VecDeque<Sample>,
}

impl Member {
    fn new(now: Instant) -> Member {
        Member {
            raw: String::new(),
            name: String::new(),
            muted: false,
            deafened: false,
            seen: now,
            spoke: None,
            direct: None,
            addr: None,
            wants_direct: false,
            paths: Paths::new(now),
            ping: None,
            loss: Loss::default(),
            jitter: Jitter::default(),
            down: Meter::default(),
            typing: None,
            history: VecDeque::new(),
        }
    }
}

/// Share of someone's voice lost on the way, by both paths: their voice numbers run on with no
/// gap while they talk, so a number never received was lost.
#[derive(Default)]
struct Loss {
    last: Option<u32>,
    got: u32,
    lost: u32,
    /// The last measure, in %, and when it was made.
    shown: Option<(u8, Instant)>,
}

impl Loss {
    fn count(&mut self, seq: u32, now: Instant) {
        let Some(last) = self.last.filter(|&l| seq > l) else {
            // The first one, or a copy from the other path (or a late one): nothing to count.
            self.last = self.last.or(Some(seq));
            return;
        };
        self.last = Some(seq);
        let skipped = seq - last - 1;
        if skipped >= LOSS_WINDOW {
            return; // a second or more missing at once: we were away (rejoining), not the network
        }
        self.got += 1;
        self.lost += skipped;
        if self.got + self.lost >= LOSS_WINDOW {
            let percent = self.lost * 100 / (self.got + self.lost);
            self.shown = Some((percent as u8, now));
            (self.got, self.lost) = (0, 0);
        }
    }

    fn percent(&self) -> Option<u8> {
        (self.shown)
            .filter(|(_, at)| at.elapsed() < LOSS_SHOWN)
            .map(|(p, _)| p)
    }
}

/// How unevenly someone's voice arrives (RFC 3550's interarrival jitter): their packets leave
/// every 10 ms, the gaps between arrivals vary by about this much. What the jitter buffer absorbs.
#[derive(Default)]
struct Jitter {
    /// The last voice packet counted: its number and arrival.
    last: Option<(u32, Instant)>,
    /// Smoothed, in µs, and when last measured.
    micros: f32,
    at: Option<Instant>,
}

impl Jitter {
    /// Voice packet `seq` arrived `now`. `starts`: the first after a silence, when nothing was
    /// sent but the numbers went on: no gap to measure from the one before.
    fn count(&mut self, seq: u32, now: Instant, starts: bool) {
        if let Some((l, at)) = self.last
            && !starts
            && seq > l
            && seq - l < LOSS_WINDOW
        {
            let sent = (seq - l) as f32 * 10_000.0;
            let gap = now.duration_since(at).as_micros() as f32;
            self.micros += ((gap - sent).abs() - self.micros) / 16.0;
            self.at = Some(now);
        }
        if self.last.is_none_or(|(l, _)| seq > l) {
            self.last = Some((seq, now));
        }
    }

    /// In ms, while they talk (or just did).
    fn ms(&self) -> Option<u16> {
        (self.at)
            .filter(|at| at.elapsed() < LOSS_SHOWN)
            .map(|_| (self.micros / 1000.0).round() as u16)
    }
}

/// Bytes counted as they go, read as kb/s over the last second or so.
#[derive(Default)]
struct Meter {
    bytes: AtomicU64,
    /// The count when last read, then, and the rate measured.
    sample: Mutex<Option<(u64, Instant, Option<u32>)>>,
}

impl Meter {
    fn add(&self, n: usize) {
        self.bytes.fetch_add(n as u64, Relaxed);
    }

    /// None until a first second has gone by.
    fn kbps(&self) -> Option<u32> {
        let (now, total) = (Instant::now(), self.bytes.load(Relaxed));
        let mut sample = self.sample.lock().unwrap();
        let Some((before, at, kbps)) = *sample else {
            *sample = Some((total, now, None));
            return None;
        };
        let ms = now.duration_since(at).as_millis() as u64;
        if ms < 1000 {
            return kbps;
        }
        let kbps = Some(((total - before) * 8 / ms) as u32);
        *sample = Some((total, now, kbps));
        kbps
    }
}

/// How their packets sent both ways (voice, presence) reach us by each path: the direct one is
/// good while it loses no more than the server's and is not slower.
struct Paths {
    /// The last ones: number, first arrival, paths it came by (1 direct, 2 server). Voice in the
    /// first 64, presence in the last 4.
    recent: [(u32, Instant, u8); 68],
    unique: u32,
    /// Copies received by each path (direct, server), and how late each path's second copies
    /// were in all (µs).
    got: [u32; 2],
    late: [u64; 2],
    since: Instant,
    /// The last measure's verdict; None before the first.
    good: Option<bool>,
}

impl Paths {
    fn new(now: Instant) -> Paths {
        Paths { recent: [(0, now, 0); 68], unique: 0, got: [0; 2], late: [0; 2], since: now, good: None }
    }

    fn heard(&mut self, seq: u32, direct: bool, now: Instant) {
        let path = if direct { 0 } else { 1 };
        let slot = match seq & PRESENCE {
            0 => seq as usize % 64,
            _ => 64 + seq as usize % 4,
        };
        let r = &mut self.recent[slot];
        if r.2 != 0 && r.0 == seq {
            if r.2 & (1 << path) == 0 {
                r.2 |= 1 << path;
                self.got[path] += 1;
                self.late[path] += now.duration_since(r.1).as_micros() as u64;
            }
            return;
        }
        *r = (seq, now, 1 << path);
        self.unique += 1;
        self.got[path] += 1;
        let (few, slow) = PATH_SILENT;
        if self.unique >= PATH_WINDOW || (self.unique >= few && self.since.elapsed() >= slow) {
            let [d, s] = self.got.map(|g| g as i64);
            let lost = |got: i64| (self.unique as i64 - got) * 100 / self.unique as i64;
            // Mean lateness of the direct copies over the server's, per packet both brought.
            let both = (d + s - self.unique as i64).max(1);
            let slower_ms = (self.late[0] as i64 - self.late[1] as i64) / both / 1000;
            self.good = Some(d > 0 && lost(d) <= lost(s) + 5 && slower_ms < 15);
            (self.unique, self.got, self.late, self.since) = (0, [0; 2], [0; 2], now);
        }
    }
}

/// `base`, else "base (2)", "base (3)"…: the first that is not `taken`.
fn unique(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if base.is_empty() || !taken(base) {
        return base.into();
    }
    (2..).map(|n| format!("{base} ({n})")).find(|n| !taken(n)).unwrap()
}

/// Longest chat message, in bytes: with the name it stays within CHAT_MAX once sealed.
pub const CHAT_TEXT: usize = 1000;
/// A message the server has not answered by then is given up (an older server has no chat).
const CHAT_GIVE_UP: Duration = Duration::from_secs(10);

/// One chat message. An empty `name`: a note from sight itself (a message that could not go).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ChatLine {
    pub name: String,
    pub text: String,
    pub me: bool,
    /// Its number in the call's chat, what answers and reactions point at; None for sight's notes.
    pub index: Option<u32>,
    /// The message it answers: its number, its author and its text as shown here.
    pub reply: Option<(u32, String, String)>,
    /// A file shared (`text` names it).
    pub file: Option<SharedFile>,
    pub reactions: Vec<Reaction>,
    /// It names us (@name, or @tous) or answers one of ours: shown apart, with a sound.
    pub mention: bool,
    /// Its author changed its text since (`Session::edit`).
    pub edited: bool,
    /// Its author took it back (`Session::delete`): no text, file nor reactions left.
    pub deleted: bool,
    /// Pinned at the top of the chat (`Session::pin`), by anyone.
    pub pinned: bool,
    /// The page its link leads to, as its author's app saw it (`Session::attach_preview`).
    pub link: Option<LinkPreview>,
}

/// A link's page, in a few words: what the author's app read of it (the others fetch nothing,
/// only its image through the server, like a shared file).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct LinkPreview {
    pub title: String,
    pub description: String,
    pub site: String,
    pub image: Option<SharedFile>,
}

/// Longest title, description and site name sent in a preview, in characters: the message stays
/// within CHAT_MAX (`preview_meta` cuts the description shorter for wide characters).
const PREVIEW_TEXT: [usize; 3] = [120, 240, 40];

/// A preview's meta for message `to` ("k12\x1etitle\x1edescription\x1esite\x1eimage"), from
/// `sender`: a description of emojis (4 bytes each) could take the body past CHAT_MAX, which
/// the server drops; it is cut shorter then.
fn preview_meta(to: u32, fields: &[String], image: &str, sender: &str) -> String {
    let [title, description, site] = fields else { return String::new() };
    let rest = format!("\x1fk{to}\x1e{title}\x1e\x1e{site}\x1e{image}\x1f{sender}");
    let room = (CHAT_MAX - HEADER - TAG).saturating_sub(rest.len());
    let mut description = description.clone();
    while description.len() > room {
        description.pop();
    }
    format!("k{to}\x1e{title}\x1e{description}\x1e{site}\x1e{image}")
}

/// "v0.14.1-3-gabc1234" (git between tags) → (0, 14, 1); None for a bare commit hash.
fn release(v: &str) -> Option<(u32, u32, u32)> {
    let core = v.trim_start_matches('v').split(['-', '+']).next()?;
    if !core.contains('.') {
        return None; // a commit hash, even one of digits only
    }
    let mut n = core.split('.').map(|x| x.parse().ok());
    Some((n.next()??, n.next().unwrap_or(Some(0))?, n.next().unwrap_or(Some(0))?))
}

/// The warning for `others` ((name, version), "" for a client too old to send one), as seen
/// with version `mine`: who must update. Builds of one release (a developer's) agree.
fn version_note(mine: &str, others: &[(String, String)]) -> Option<String> {
    let me = release(mine);
    let (mut newer, mut older, mut other) = (vec![], vec![], vec![]);
    for (name, v) in others {
        match (v.as_str(), release(v)) {
            ("", _) => older.push(format!("{name} (ancienne)")),
            (_, Some(r)) if me.is_some_and(|m| r == m) => {}
            (_, Some(r)) if me.is_some_and(|m| r > m) => newer.push(format!("{name} ({v})")),
            (_, Some(_)) if me.is_some() => older.push(format!("{name} ({v})")),
            _ => other.push(format!("{name} ({v})")),
        }
    }
    let risk = "sinon vous risquez de ne pas vous entendre";
    if !newer.is_empty() {
        let also = match [other, older].concat() {
            rest if rest.is_empty() => String::new(),
            rest => format!(" (plus ancienne chez {})", rest.join(", ")),
        };
        Some(format!(
            "Version plus récente que la tienne ({mine}) chez {}{also} : mets sight à jour, {risk}.",
            newer.join(", ")
        ))
    } else if !other.is_empty() {
        let all = [other, older].concat().join(", ");
        Some(format!("Pas la même version que toi ({mine}) : {all}. Mettez-vous à jour, {risk}."))
    } else if !older.is_empty() {
        let side = if older.len() > 1 { "leur" } else { "son" };
        Some(format!("Version plus ancienne chez {} : à mettre à jour de {side} côté, {risk}.", older.join(", ")))
    } else {
        None
    }
}

#[test]
fn versions_say_who_updates() {
    let p = |n: &str, v: &str| (n.to_string(), v.to_string());
    assert_eq!(release("v0.14.1-3-gabc1234"), Some((0, 14, 1)));
    assert_eq!(release("0.9"), Some((0, 9, 0)));
    assert_eq!(release("abc1234"), None);
    assert_eq!(release("1234567"), None);
    let all = version_note("v0.14.0", &[p("Léa", "v0.14.1"), p("Max", "")]).unwrap();
    assert!(all.contains("Léa (v0.14.1)") && all.contains("Max (ancienne)"), "{all}");
    // A developer's build of the same release: nothing to say.
    assert_eq!(version_note("v0.14.1-2-gdeadbee", &[p("Léa", "v0.14.1")]), None);
    let newer = version_note("v0.14.0", &[p("Léa", "v0.14.1")]).unwrap();
    assert!(newer.starts_with("Version plus récente") && newer.contains("Léa (v0.14.1)"), "{newer}");
    let older = version_note("v0.14.1", &[p("Léa", "v0.13.2"), p("Max", "")]).unwrap();
    assert!(older.contains("Léa (v0.13.2), Max (ancienne)") && older.contains("de leur côté"), "{older}");
    assert!(version_note("abc1234", &[p("Léa", "v0.14.1")]).unwrap().starts_with("Pas la même"));
}

#[test]
fn previews_fit_a_packet() {
    let fields = ["🎮".repeat(120), "😀".repeat(240), "🌍".repeat(40)];
    let meta = preview_meta(12, &fields, &"a".repeat(120), &"é".repeat(24));
    assert!(format!("\x1f{meta}\x1f{}", "é".repeat(24)).len() <= CHAT_MAX - HEADER - TAG);
    assert!(meta.contains("😀😀") && meta.starts_with(&format!("k12\x1e{}\x1e", fields[0])));
    let short = ["Le jeu".into(), "Un jeu.".into(), "jeu.fr".into()];
    assert_eq!(preview_meta(3, &short, "", "Léa"), "k3\x1eLe jeu\x1eUn jeu.\x1ejeu.fr\x1e");
}

/// `s` without control characters nor the separators of a message body, cut at `max` characters.
fn preview_text(s: &str, max: usize) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).take(max).collect();
    s.trim().to_string()
}

/// An emoji under a message, and who put it there.
#[derive(Clone, Debug, PartialEq)]
pub struct Reaction {
    pub emoji: String,
    pub names: Vec<String>,
    /// Ours among them: clicking it again takes it back.
    pub mine: bool,
}

/// The chat's message body: "name\ntext", or with something more first, unseen by older
/// clients: "\x1f" what "\x1f" name "\n" text. What: "r12" answers message 12, "f…" a shared
/// file (SharedFile::meta), "m12" is message 12's new text (its author's only). A reaction,
/// "\x1fe12.👍\x1fname", has no text and no line break: older clients drop it; so do a
/// message taken back, "\x1fd12\x1fname", pinned or unpinned, "\x1fp12.1\x1fname" or "\x1fp12.0…", and a link's
/// preview, "\x1fk12\x1etitle\x1edescription\x1esite\x1eimage's SharedFile::meta (or
/// nothing)\x1fname" (its author's only).
fn parse_body(body: &str) -> Option<(Option<&str>, &str, &str)> {
    let Some(rest) = body.strip_prefix('\x1f') else {
        let (name, text) = body.split_once('\n')?;
        return Some((None, name, text));
    };
    let (meta, rest) = rest.split_once('\x1f')?;
    let (name, text) = rest.split_once('\n').unwrap_or((rest, ""));
    Some((Some(meta), name, text))
}

fn line_at(lines: &mut [ChatLine], index: u32) -> Option<&mut ChatLine> {
    lines.iter_mut().rev().find(|l| l.index == Some(index))
}

/// `text` names `name` (@Léa, any case, not @Léanne nor an address) or everyone (@tous).
fn mentions(text: &str, name: &str) -> bool {
    let text = text.to_lowercase();
    ["tous", &name.to_lowercase()].iter().any(|n| {
        let at = format!("@{n}");
        (text.match_indices(&at)).any(|(i, _)| {
            !text[..i].ends_with(char::is_alphanumeric) && !text[i + at.len()..].starts_with(char::is_alphanumeric)
        })
    })
}

/// The call's chat as the server keeps it (see CHAT): only while someone is in the call.
#[derive(Default)]
struct Chat {
    lines: Vec<ChatLine>,
    /// The server's chat (a new epoch each time the call empties), and how many of its
    /// messages we have: the next one we take.
    epoch: [u8; 4],
    have: u32,
    /// Ours the server has not answered yet: `[CHAT, message]`, the text, when it was written.
    pending: Vec<(Vec<u8>, String, Instant)>,
    /// One more at every change, reactions included: the apps redraw then.
    version: u64,
    /// Reactions as they stand: (message, emoji, who). Sent again, a reaction is taken back.
    reacted: std::collections::HashSet<(u32, String, [u8; 8])>,
    /// The history is in (the server said so, see CHAT_SYNC): what comes next is news.
    synced: bool,
    /// Who sent each message (by number): only they may change it or take it back.
    authors: HashMap<u32, [u8; 8]>,
}

/// An older server never says the history is in: taken as in after this long.
const HISTORY_FOR: Duration = Duration::from_secs(10);

/// One row of the participant list (and of the overlay).
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    /// Empty until their name arrives (within 2 s). Unique in the call (see `Member::name`).
    pub name: String,
    pub talking: bool,
    pub muted: bool,
    pub deafened: bool,
    pub me: bool,
    /// How loud we play them, 0 to MAX_VOLUME (1 = as sent). 1 for us.
    pub volume: f32,
    /// Their round trip to the server in ms (ours on our row); None until known, or from an
    /// older client.
    pub ping: Option<u32>,
    /// Their packets reach us straight, not only through the server. False on our row.
    pub direct: bool,
    /// Share of their voice lost on the way (%), measured while they talk.
    pub loss: Option<u8>,
    /// How unevenly their voice arrives (ms), measured while they talk.
    pub jitter: Option<u16>,
    /// What comes from them (kb/s); on our row, all we receive.
    pub down: Option<u32>,
    /// On our row, all we send (kb/s). None on the others'.
    pub up: Option<u32>,
    /// We do not play them (`Session::set_silenced`), whatever their volume. False on our row.
    pub silenced: bool,
}

impl Person {
    /// Their connection in a few words, e.g. "42 ms · relais · 3 % perdus". Empty until known.
    pub fn quality(&self) -> String {
        let mut parts = vec![];
        if let Some(p) = self.ping {
            parts.push(format!("{p} ms"));
        }
        if !self.me && !self.name.is_empty() {
            parts.push(if self.direct { "direct" } else { "relais" }.to_string());
        }
        if let Some(l) = self.loss.filter(|&l| l > 0) {
            parts.push(format!("{l} % perdus"));
        }
        parts.join(" · ")
    }

    /// The details, one per line, e.g. "Ping : 42 ms" then "Gigue : 3 ms": what the bars sum up.
    pub fn details(&self) -> Vec<String> {
        let mut lines = vec![];
        if let Some(p) = self.ping {
            lines.push(format!("Ping (serveur) : {p} ms"));
        }
        if !self.me && !self.name.is_empty() {
            let path = if self.direct { "direct" } else { "par le serveur" };
            lines.push(format!("Chemin : {path}"));
        }
        if let Some(l) = self.loss {
            lines.push(format!("Voix perdue : {l} %"));
        }
        if let Some(j) = self.jitter {
            lines.push(format!("Gigue : {j} ms"));
        }
        if let Some(d) = self.down {
            lines.push(format!("Reçu : {}", rate(d)));
        }
        if let Some(u) = self.up {
            lines.push(format!("Envoyé : {}", rate(u)));
        }
        lines
    }

    /// A connection worth a red: slow, or losing voice.
    pub fn poor(&self) -> bool {
        self.bars() == Some(1)
    }

    /// Their connection as signal bars: 3 good (green), 2 fair (orange), 1 poor (red); None
    /// until known.
    pub fn bars(&self) -> Option<u8> {
        if self.ping.is_none() && self.loss.is_none() {
            return None;
        }
        let (ping, loss) = (self.ping.unwrap_or(0), self.loss.unwrap_or(0));
        Some(match () {
            _ if ping > 150 || loss >= 5 => 1,
            _ if ping > 80 || loss >= 2 => 2,
            _ => 3,
        })
    }
}

/// "850 kb/s", "2,4 Mb/s".
fn rate(kbps: u32) -> String {
    match kbps {
        k if k < 1000 => format!("{k} kb/s"),
        k => format!("{},{} Mb/s", k / 1000, k % 1000 / 100),
    }
}

/// Up to 200 %: a quiet friend can be raised, the mix is clipped once at the end anyway.
pub const MAX_VOLUME: f32 = 2.0;

/// What the audio callbacks and the network thread share. It outlives a device switch,
/// so the packet sequence continues and other players hear no gap.
struct Shared {
    sock: UdpSocket,
    server: SocketAddr,
    cipher: ChaCha20Poly1305,
    id: [u8; 8],
    /// Shown to the others, sent with our presence.
    name: String,
    members: Mutex<HashMap<[u8; 8], Member>>,
    /// Players who hung up during this call (each run of an app has its own id).
    gone: Mutex<Vec<[u8; 8]>>,
    /// When we joined: see SETTLING.
    started: Instant,
    /// Join and leave sounds waiting to be played, 48 kHz.
    chimes: Mutex<VecDeque<f32>>,
    /// The leave [0], join [1] and mention [2] sounds.
    chime_sounds: [Vec<f32>; 3],
    /// Volumes set by name (default 1): kept if they leave and come back during the call.
    /// Two players with the same name share theirs.
    volumes: Mutex<HashMap<String, f32>>,
    seq: AtomicU32,
    /// Loudest frame RMS since the last `take_level`, as f32 bits (non-negative floats order like their bits).
    level: AtomicU32,
    /// Voice gate threshold (RMS), as f32 bits.
    threshold: AtomicU32,
    talking: AtomicBool,
    /// Mic muted: nothing is sent, but the level still shows, so the player sees the mic works.
    muted: AtomicBool,
    /// Sound off: voice is still received and decoded (buffers stay in step), just not played.
    deafened: AtomicBool,
    /// Audio glitches (WASAPI discontinuities, overloads), counted rather than printed.
    glitches: AtomicU32,
    peers: Mutex<Vec<SocketAddr>>,
    stop: AtomicBool,
    /// The server stopped answering: restarted with a new invite, or unreachable.
    lost: AtomicBool,
    /// The server forgot us (network drop) and we are rejoining: the peer list is empty meanwhile.
    reconnecting: AtomicBool,
    /// Mic processing, each one a latency cost: noise reduction (+10 ms, on by default) and
    /// echo cancellation (+8 ms, for speakers without a headset, off by default).
    denoise: AtomicBool,
    unecho: AtomicBool,
    /// What the speakers played (mono, 48 kHz) while echo cancellation is on, for the mic side.
    far: Mutex<VecDeque<f32>>,
    /// Sequence numbers of what goes through the server only, per stream (see STREAM_SHIFT): the
    /// rest (stats, chat, image requests), camera, screen, light screen, screen sound. Each
    /// counts from 0, see `relay_seq`.
    relay_seqs: [AtomicU32; 5],
    /// How we take others' videos (SKIP's entries), by player name (as shown): without their
    /// camera or screen, or their light screen. The server leaves the rest out, what still
    /// comes is dropped (see `wants`).
    paused: Mutex<Vec<(String, u8)>>,
    /// Players we do not play, by name (as shown): kept if they leave and come back.
    silenced: Mutex<std::collections::HashSet<String>>,
    /// All we receive and send.
    down: Meter,
    up: Meter,
    /// When we last told the others we were writing.
    typed: Mutex<Option<Instant>>,
    /// Our round trip to the server, one sample every 2 s.
    history: Mutex<VecDeque<Sample>>,
    /// Numbering of our shared screen's sound, kept across shares: listeners keep the last one
    /// they heard, and take smaller ones for old packets played again.
    screen_seq: AtomicU32,
    #[cfg(feature = "video")]
    video: video::VideoState,
    /// Players whose version differs from ours, (name, version), as the server last said.
    versions: Mutex<Vec<(String, String)>>,
    chat: Mutex<Chat>,
    /// Files sent and fetched during the call.
    files: Mutex<files::Transfers>,
    /// Our round trip to the server in ms (keepalive to its answer); u32::MAX until measured.
    rtt: AtomicU32,
    /// Last failure of the mic [0] and output [1] streams (e.g. headset unplugged): that stream
    /// is dead until it is rebuilt.
    failed: [Mutex<Option<String>>; 2],
}

impl Shared {
    fn new(
        sock: UdpSocket,
        server: SocketAddr,
        voice: &Key,
        name: String,
        peers: Vec<SocketAddr>,
        threshold: f32,
    ) -> Shared {
        Shared {
            sock,
            server,
            cipher: cipher(voice),
            id: random(),
            name,
            members: Mutex::default(),
            gone: Mutex::default(),
            started: Instant::now(),
            chimes: Mutex::new(VecDeque::with_capacity(RATE as usize)),
            chime_sounds: [[880.0, 587.3], [587.3, 880.0], [1318.5, 1760.0]].map(chime_sound),
            volumes: Mutex::default(),
            seq: AtomicU32::new(0),
            level: AtomicU32::new(0),
            threshold: AtomicU32::new(threshold.to_bits()),
            talking: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            glitches: AtomicU32::new(0),
            peers: Mutex::new(peers),
            stop: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            reconnecting: AtomicBool::new(false),
            failed: Default::default(),
            denoise: AtomicBool::new(true),
            unecho: AtomicBool::new(false),
            far: Mutex::new(VecDeque::with_capacity(RATE as usize)),
            relay_seqs: Default::default(),
            paused: Mutex::default(),
            silenced: Mutex::default(),
            down: Meter::default(),
            up: Meter::default(),
            typed: Mutex::default(),
            history: Mutex::default(),
            screen_seq: AtomicU32::new(0),
            #[cfg(feature = "video")]
            video: Default::default(),
            versions: Mutex::default(),
            chat: Mutex::default(),
            files: Mutex::default(),
            rtt: AtomicU32::new(u32::MAX),
        }
    }

    fn ping(&self) -> Option<u32> {
        Some(self.rtt.load(Relaxed)).filter(|&ms| ms != u32::MAX)
    }
}

/// A running call; dropping it hangs up (the server forgets us after its member timeout).
pub struct Session {
    shared: Arc<Shared>,
    speakers: Speakers,
    /// Mic and speakers; None only while hanging up (see Drop).
    input: Option<cpal::Stream>,
    output: Option<cpal::Stream>,
    /// Devices in use, mic [0] and output [1], so `recover` tries the dead one last.
    devices: [Option<DeviceId>; 2],
    next_try: [Instant; 2],
}

impl Drop for Session {
    /// Hangs up: the others are told (they hear us leave), and we hear the leave sound: the
    /// speakers play it on their own for a moment, nothing else.
    fn drop(&mut self) {
        let sh = &self.shared;
        sh.stop.store(true, Relaxed);
        sh.muted.store(true, Relaxed); // the mic stays open below: nothing more from it
        for _ in 0..2 {
            sh.send_presence_flags(&sh.sock, BYE_SEQ, LEAVING); // twice: UDP may lose one
        }
        self.speakers.lock().unwrap().clear();
        sh.chime(false);
        // The mic too: closing it switches a Bluetooth headset out of call mode, which cuts
        // the sound for a second, the leave sound with it.
        let streams = (self.input.take(), self.output.take());
        std::thread::spawn(move || {
            std::thread::sleep(CHIME + Duration::from_millis(100));
            drop(streams);
        });
    }
}

impl Session {
    /// `name`: shown to the others (see `clean_name`), required.
    pub fn start(
        invite: &str,
        name: &str,
        mic: &cpal::Device,
        out: &cpal::Device,
        threshold: f32,
    ) -> Result<Session, Box<dyn Error>> {
        let (server, secret) =
            parse_invite(invite).ok_or("invitation mal formée (attendu : ip:port/clé)")?;
        let name = clean_name(name).ok_or("choisis d'abord un nom")?;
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

        let first_peers = join(&sock, server, &auth, &name, Duration::from_secs(5))
            .ok_or("invitation invalide ou serveur injoignable")?;
        sock.set_read_timeout(Some(RECV_TIMEOUT))?;
        let rx = sock.try_clone()?;
        let shared = Arc::new(Shared::new(
            sock,
            server,
            &voice,
            name,
            first_peers,
            threshold,
        ));
        let speakers = Speakers::default();
        let input = build_input(mic, &shared)?;
        let output = build_output(out, &speakers, &shared)?;

        // A moment of silence first: the speakers (a headset switching to call mode as the mic
        // opens) can take that long to really play.
        (shared.chimes.lock().unwrap()).extend(std::iter::repeat_n(0.0, RATE as usize * 3 / 10));
        shared.chime(true);
        let (sh, mix) = (shared.clone(), speakers.clone());
        std::thread::spawn(move || receive(rx, &sh, &auth, &mix));
        #[cfg(feature = "video")]
        video::spawn(&shared);

        Ok(Session {
            shared,
            speakers,
            input: Some(input),
            output: Some(output),
            devices: [mic.id().ok(), out.id().ok()],
            next_try: [Instant::now(); 2],
        })
    }

    /// Switches microphone mid-call; on error the previous one keeps working.
    pub fn set_mic(&mut self, mic: &cpal::Device) -> Result<(), Box<dyn Error>> {
        self.input = Some(build_input(mic, &self.shared)?);
        *self.shared.failed[0].lock().unwrap() = None;
        self.devices[0] = mic.id().ok();
        Ok(())
    }

    /// Switches speakers/headphones mid-call; on error the previous ones keep working.
    pub fn set_output(&mut self, out: &cpal::Device) -> Result<(), Box<dyn Error>> {
        self.output = Some(build_output(out, &self.speakers, &self.shared)?);
        *self.shared.failed[1].lock().unwrap() = None;
        self.devices[1] = out.id().ok();
        Ok(())
    }

    /// A device failure nothing could replace yet, e.g. "micro : device not available".
    pub fn audio_error(&self) -> Option<String> {
        let [mic, out] = &self.shared.failed;
        mic.lock()
            .unwrap()
            .clone()
            .or_else(|| out.lock().unwrap().clone())
    }

    /// Moves a dead mic (`input`) or output stream (device unplugged, driver reset…) to the system
    /// default, else to the first other device that opens, the dead one last. Returns the device
    /// now in use, None if nothing changed. Retried every 2 s while nothing opens, so a headset
    /// plugged back in is picked up. Cheap when nothing failed: call it as often as the display.
    pub fn recover(&mut self, input: bool) -> Option<cpal::Device> {
        let side = !input as usize;
        if self.shared.failed[side].lock().unwrap().is_none()
            || Instant::now() < self.next_try[side]
        {
            return None;
        }
        self.next_try[side] = Instant::now() + Duration::from_secs(2);
        let host = cpal::default_host();
        let all = if input {
            host.input_devices().ok()
        } else {
            host.output_devices().ok()
        };
        let mut candidates: Vec<_> = default_device(input)
            .into_iter()
            .chain(all.into_iter().flatten())
            .collect();
        let dead = self.devices[side].clone();
        candidates.sort_by_key(|d| d.id().ok() == dead); // stable: default stays first
        candidates.into_iter().find(|d| {
            if input {
                self.set_mic(d).is_ok()
            } else {
                self.set_output(d).is_ok()
            }
        })
    }

    pub fn take_level(&self) -> f32 {
        f32::from_bits(self.shared.level.swap(0, Relaxed))
    }

    pub fn set_threshold(&self, t: f32) {
        self.shared.threshold.store(t.to_bits(), Relaxed);
    }

    /// Mic on/off. Lasts until hang-up, across device switches.
    pub fn set_muted(&self, on: bool) {
        self.shared.muted.store(on, Relaxed);
    }

    pub fn muted(&self) -> bool {
        self.shared.muted.load(Relaxed)
    }

    /// Noise reduction (RNNoise): removes fans, hum, street… at the cost of 10 ms. On by default.
    pub fn set_noise_reduction(&self, on: bool) {
        self.shared.denoise.store(on, Relaxed);
    }

    pub fn noise_reduction(&self) -> bool {
        self.shared.denoise.load(Relaxed)
    }

    /// Echo cancellation (AEC3), for speakers instead of a headset: 8 ms. Off by default.
    pub fn set_echo_cancellation(&self, on: bool) {
        self.shared.unecho.store(on, Relaxed);
    }

    pub fn echo_cancellation(&self) -> bool {
        self.shared.unecho.load(Relaxed)
    }

    /// Hearing the others on/off. Lasts until hang-up, across device switches.
    pub fn set_deafened(&self, on: bool) {
        self.shared.deafened.store(on, Relaxed);
    }

    pub fn deafened(&self) -> bool {
        self.shared.deafened.load(Relaxed)
    }

    pub fn talking(&self) -> bool {
        self.shared.talking.load(Relaxed)
    }

    /// Plays the player named `name` louder or quieter: 0 to MAX_VOLUME, 1 as sent. Until hang-up.
    pub fn set_volume(&self, name: &str, volume: f32) {
        let volume = volume.clamp(0.0, MAX_VOLUME);
        self.shared
            .volumes
            .lock()
            .unwrap()
            .insert(name.into(), volume);
    }

    /// Stops playing the player named `name` for us alone (`on`), or plays them again at their
    /// volume. They are not told. Until hang-up, even if they leave and come back.
    pub fn set_silenced(&self, name: &str, on: bool) {
        let mut silenced = self.shared.silenced.lock().unwrap();
        match on {
            true => silenced.insert(name.into()),
            false => silenced.remove(name),
        };
    }

    /// Who in the call has another version than ours, as a sentence to show; None when all agree
    /// (or the server is too old to tell).
    pub fn version_warning(&self) -> Option<String> {
        version_note(VERSION, &self.shared.versions.lock().unwrap())
    }

    /// True once the server stopped answering; the call is over, start a new one.
    pub fn lost(&self) -> bool {
        self.shared.lost.load(Relaxed)
    }

    /// Rejoining after a network drop (up to 5 s): show it instead of the player count.
    pub fn reconnecting(&self) -> bool {
        self.shared.reconnecting.load(Relaxed)
    }

    pub fn glitches(&self) -> u32 {
        self.shared.glitches.load(Relaxed)
    }

    /// Players in the call, us included. Follows the server's list: a newcomer shows up
    /// within a keepalive (2 s), a departure after the server's member timeout (6 s).
    pub fn players(&self) -> usize {
        self.shared.peers.lock().unwrap().len() + 1
    }

    /// Sends a chat message to everyone in the call (control characters removed, cut at
    /// CHAT_TEXT bytes). It shows in `chat` once the server has it, sealed like the voice:
    /// the server keeps it for whoever joins until the call empties, without reading it.
    pub fn send_chat(&self, text: &str) {
        self.shared.send_body(None, text);
    }

    /// Answers message `to` (ChatLine::index) with `text`.
    pub fn send_reply(&self, to: u32, text: &str) {
        if !text.trim().is_empty() {
            self.shared.send_body(Some(&format!("r{to}")), text);
        }
    }

    /// Puts `emoji` under message `to`, or takes it back if it is ours already.
    pub fn react(&self, to: u32, emoji: &str) {
        let emoji: String = emoji.chars().filter(|c| !c.is_control() && *c != '\x1f').collect();
        if !emoji.is_empty() && emoji.len() <= 32 {
            self.shared.send_body(Some(&format!("e{to}.{emoji}")), "");
        }
    }

    /// Changes message `to` (ChatLine::index), one of ours, to `text`.
    pub fn edit(&self, to: u32, text: &str) {
        if !text.trim().is_empty() {
            self.shared.send_body(Some(&format!("m{to}")), text);
        }
    }

    /// Takes back message `to`, one of ours: it shows as deleted to everyone.
    pub fn delete(&self, to: u32) {
        self.shared.send_body(Some(&format!("d{to}")), "");
    }

    /// Pins message `to` at the top of everyone's chat, or unpins it if pinned. Sends the state
    /// wanted, not "toggle": two people pinning it at once leave it pinned.
    pub fn pin(&self, to: u32) {
        let pinned = line_at(&mut self.shared.chat.lock().unwrap().lines, to).is_some_and(|l| l.pinned);
        self.shared.send_body(Some(&format!("p{to}.{}", u8::from(!pinned))), "");
    }

    /// Shows under message `to`, one of ours, what its link leads to: the page's title,
    /// description and site, read by the app (see `link_preview`), and its image if any (sent
    /// through the server like a file, then the preview goes).
    pub fn attach_preview(&self, to: u32, title: &str, description: &str, site: &str, image: Option<(std::fs::File, String)>) {
        let fields = [title, description, site]
            .iter()
            .zip(PREVIEW_TEXT)
            .map(|(s, max)| preview_text(s, max))
            .collect::<Vec<_>>();
        let sh = self.shared.clone();
        let send = move |sh: &Shared, image: Option<&SharedFile>| {
            let image = image.map(|f| f.meta()).unwrap_or_default();
            sh.send_body(Some(&preview_meta(to, &fields, &image, &sh.name)), "");
        };
        match image {
            Some((file, name)) => {
                // No image after all (unreadable): the preview goes without.
                let failed = send.clone();
                if self.share(file, &name, None, move |sh, f| send(sh, Some(&f))).is_err() {
                    failed(&sh, None);
                }
            }
            None => send(&sh, None),
        }
    }

    /// We are writing in the chat: call it at each key typed. The others see it for a few
    /// seconds (see `typing`); sent at most every 2 s.
    pub fn typing(&self) {
        let mut sent = self.shared.typed.lock().unwrap();
        if sent.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            *sent = Some(Instant::now());
            self.shared.send_relayed(&[TYPING]);
        }
    }

    /// Who is writing in the chat now, by name.
    pub fn typers(&self) -> Vec<String> {
        let members = self.shared.members.lock().unwrap();
        let mut names: Vec<String> = (members.values())
            .filter(|m| m.typing.is_some_and(|t| t.elapsed() < TYPING_SHOWN) && !m.name.is_empty())
            .map(|m| m.name.clone())
            .collect();
        names.sort();
        names
    }

    /// Player `name`'s connection over the last 5 minutes, oldest first, one sample every 2 s
    /// (None: ours).
    pub fn history(&self, name: Option<&str>) -> Vec<Sample> {
        match name {
            None => self.shared.history.lock().unwrap().iter().copied().collect(),
            Some(n) => (self.shared.members.lock().unwrap().values())
                .find(|m| m.name == n)
                .map(|m| m.history.iter().copied().collect())
                .unwrap_or_default(),
        }
    }

    /// The chat from message `from` on (0: all of it). Lines are only added, but reactions change
    /// those shown: take it all again when `chat_version` changes.
    pub fn chat(&self, from: usize) -> Vec<ChatLine> {
        let chat = self.shared.chat.lock().unwrap();
        chat.lines.get(from..).unwrap_or_default().to_vec()
    }

    /// Changes with every message, reaction and note.
    pub fn chat_version(&self) -> u64 {
        self.shared.chat.lock().unwrap().version
    }

    /// The chat's history is in: what was there when we joined came, the next messages are
    /// news (unread, notified). After 10 s at most with an older server.
    pub fn chat_synced(&self) -> bool {
        self.shared.chat.lock().unwrap().synced || self.shared.started.elapsed() > HISTORY_FOR
    }

    /// Everyone in the call: us first, then the others by name. A newcomer shows up with their
    /// first presence (within 2 s), and goes 6 s after they stop sending anything.
    pub fn people(&self) -> Vec<Person> {
        let me = Person {
            name: self.shared.name.clone(),
            talking: self.talking(),
            muted: self.muted(),
            deafened: self.deafened(),
            me: true,
            volume: 1.0,
            ping: self.shared.ping(),
            direct: false,
            loss: None,
            jitter: None,
            down: self.shared.down.kbps(),
            up: self.shared.up.kbps(),
            silenced: false,
        };
        std::iter::once(me).chain(self.shared.others()).collect()
    }
}

impl Shared {
    /// A chat message to everyone (control characters removed, cut at CHAT_TEXT bytes), with
    /// `meta` first if any (see `parse_body`); no text: a reaction. Sealed like the voice.
    fn send_body(&self, meta: Option<&str>, text: &str) {
        let mut kept = String::new();
        for c in text.trim().chars().filter(|c| !c.is_control()) {
            if kept.len() + c.len_utf8() > CHAT_TEXT {
                break;
            }
            kept.push(c);
        }
        let Some(seq) = self.relay_seq(0) else { return }; // a nonce of its own, like video's
        if kept.is_empty() && meta.is_none() {
            return;
        }
        let body = match (meta, kept.is_empty()) {
            (None, _) => format!("{}\n{kept}", self.name),
            (Some(m), true) => format!("\x1f{m}\x1f{}", self.name),
            (Some(m), false) => format!("\x1f{m}\x1f{}\n{kept}", self.name),
        };
        let mut pkt = vec![0; 1 + HEADER + body.len() + TAG];
        pkt[0] = CHAT;
        pkt[1 + HEADER..][..body.len()].copy_from_slice(body.as_bytes());
        seal_voice(&self.cipher, self.id, seq, &mut pkt[1..], body.len());
        let _ = self.sock.send_to(&pkt, self.server);
        let note = if kept.is_empty() { "réaction".into() } else { kept };
        self.chat.lock().unwrap().pending.push((pkt, note, Instant::now()));
    }

    /// Where what goes through the server goes instead, if anywhere: straight to the one other
    /// player, when they asked for it (their path from us is good) and theirs reach us straight.
    /// Only to the address the server gave: a replayed packet from a forged address changes nothing.
    fn straight(&self) -> Option<SocketAddr> {
        let members = self.members.lock().unwrap();
        let peers = self.peers.lock().unwrap();
        let mut all = members.values();
        let (Some(m), None, [p]) = (all.next(), all.next(), &peers[..]) else { return None };
        let alive = m.direct.is_some_and(|t| t.elapsed() < DIRECT_ALIVE);
        (m.wants_direct && alive && m.addr == Some(*p)).then_some(*p)
    }

    /// We ask the one other player for their video straight: their packets reach us straight,
    /// and (once measured) no worse than through the server.
    fn want_direct(&self) -> bool {
        let members = self.members.lock().unwrap();
        let mut all = members.values();
        let (Some(m), None) = (all.next(), all.next()) else { return false };
        let alive = m.direct.is_some_and(|t| t.elapsed() < DIRECT_ALIVE);
        // A video of theirs paused: through the server, which leaves it out.
        let paused = self.paused.lock().unwrap().iter().any(|(n, _)| *n == m.name);
        alive && m.paths.good != Some(false) && !paused
    }

    fn others(&self) -> Vec<Person> {
        // Members first, like mix() on the audio thread: the other order could deadlock with it.
        let members = self.members.lock().unwrap();
        let volumes = self.volumes.lock().unwrap();
        let silenced = self.silenced.lock().unwrap();
        let mut others: Vec<Person> = (members.values())
            .map(|m| Person {
                name: m.name.clone(),
                talking: m.spoke.is_some_and(|t| t.elapsed() < TALK_SHOWN),
                muted: m.muted,
                deafened: m.deafened,
                me: false,
                volume: volumes.get(&m.name).copied().unwrap_or(1.0),
                ping: m.ping.map(u32::from),
                direct: m.direct.is_some_and(|t| t.elapsed() < DIRECT_SHOWN),
                loss: m.loss.percent(),
                jitter: m.jitter.ms(),
                down: m.down.kbps(),
                up: None,
                silenced: silenced.contains(&m.name),
            })
            .collect();
        others.sort_by(|a, b| a.name.cmp(&b.name));
        others
    }

    /// Our name and mute state, to the relay and to each peer, sealed like voice: the server
    /// relays it without reading it.
    fn send_presence(&self, sock: &UdpSocket, seq: u32) {
        self.send_presence_flags(sock, seq, 0);
    }

    /// `extra`: LEAVING when hanging up.
    fn send_presence_flags(&self, sock: &UdpSocket, seq: u32, extra: u8) {
        let name = self.name.as_bytes(); // NAME_MAX characters, up to 4 bytes each
        let mut pkt = [0; HEADER + 1 + 4 * NAME_MAX + TAG];
        let direct = if self.want_direct() { DIRECT } else { 0 };
        pkt[HEADER] = self.muted.load(Relaxed) as u8
            | (self.deafened.load(Relaxed) as u8) << 1
            | extra
            | direct;
        pkt[HEADER + 1..][..name.len()].copy_from_slice(name);
        let len = seal_voice(&self.cipher, self.id, seq, &mut pkt, 1 + name.len());
        let _ = sock.send_to(&pkt[..len], self.server);
        self.up.add(len);
        for p in self.peers.lock().unwrap().iter() {
            let _ = sock.send_to(&pkt[..len], p);
            self.up.add(len);
        }
    }

    /// Seals `payload` with the next relay sequence number and sends it to the server only: it
    /// redistributes video and screen sound, so our upload carries them once. In a call of two,
    /// straight to the other when the direct path is good (see `straight`): no server's detour.
    fn send_relayed(&self, payload: &[u8]) {
        let Some(seq) = self.relay_seq(payload_stream(payload)) else { return };
        let mut pkt = [0; 1500];
        pkt[HEADER..HEADER + payload.len()].copy_from_slice(payload);
        let len = seal_voice(&self.cipher, self.id, seq, &mut pkt, payload.len());
        let _ = (self.sock).send_to(&pkt[..len], self.straight().unwrap_or(self.server));
        self.up.add(len);
    }

    /// The next relayed sequence number of `stream`: VIDEO, the stream in bits 27-29, its count
    /// below. None once a stream used its 2^27 (two days of 1080p screen non-stop, per run of
    /// the app): nonces must never repeat.
    fn relay_seq(&self, stream: u8) -> Option<u32> {
        let n = self.relay_seqs[stream as usize].fetch_add(1, Relaxed);
        (n < 1 << STREAM_SHIFT).then_some(VIDEO | (stream as u32) << STREAM_SHIFT | n)
    }

    /// To the server: the videos we do not want relayed to us (see SKIP), by id. Sent with each
    /// keepalive and at each change: a server restarted, or a player back with a new id, gets it.
    fn send_skip(&self, sock: &UdpSocket) {
        let mut pkt = vec![SKIP];
        {
            let members = self.members.lock().unwrap();
            let paused = self.paused.lock().unwrap();
            for (id, m) in members.iter() {
                for &(_, stream) in paused.iter().filter(|(name, _)| *name == m.name) {
                    pkt.extend_from_slice(id);
                    pkt.push(stream);
                }
            }
        }
        let _ = sock.send_to(&pkt, self.server);
    }

    /// Everyone's connection now, into their history (see `Session::history`).
    fn sample_history(&self) {
        let push = |h: &mut VecDeque<Sample>, s: Sample| {
            if h.len() >= HISTORY_LEN {
                h.pop_front();
            }
            h.push_back(s);
        };
        let ping = self.ping().map(|p| p.min(u16::MAX as u32) as u16);
        push(&mut self.history.lock().unwrap(), Sample { ping, loss: None });
        for m in self.members.lock().unwrap().values_mut() {
            let s = Sample { ping: m.ping, loss: m.loss.percent() };
            push(&mut m.history, s);
        }
    }

    /// We take that stream of theirs (see `wants`).
    fn takes(&self, name: &str, stream: u8) -> bool {
        let paused = self.paused.lock().unwrap();
        wants(|k| paused.iter().any(|(n, s)| n == name && *s == k), stream)
    }

    /// A packet from another player, `direct` from them rather than through the server:
    /// presence updates their row, voice lights it up, video goes to the video thread. Returns
    /// what to play: voice, or a shared screen's sound.
    fn heard<'a>(
        &self,
        id: [u8; 8],
        seq: u32,
        payload: &'a [u8],
        direct: Option<SocketAddr>,
    ) -> Option<(Track, u32, &'a [u8])> {
        if self.gone.lock().unwrap().contains(&id) {
            return None; // hung up: packets still on the way must not bring them back
        }
        let now = Instant::now();
        let mut members = self.members.lock().unwrap();
        if !members.contains_key(&id) && self.started.elapsed() > SETTLING {
            self.chime(true);
        }
        let m = members.entry(id).or_insert_with(|| Member::new(now));
        m.seen = now;
        m.down.add(HEADER + payload.len() + TAG);
        if let Some(from) = direct {
            (m.direct, m.addr) = (Some(now), Some(from));
        }
        // Sent both ways (voice, presence): a measure of each path.
        if seq & PRESENCE != 0 || seq & VIDEO == 0 {
            m.paths.heard(seq, direct.is_some(), now);
        }
        if seq & (PRESENCE | VIDEO) == 0 {
            m.spoke = Some(now);
            m.loss.count(seq, now);
            m.jitter.count(seq, now, first_of_sentence(payload));
            return Some((Track::Voice, seq, payload));
        }
        if seq & PRESENCE == 0 {
            if let [STATS, a, b] = *payload {
                m.ping = Some(u16::from_be_bytes([a, b]));
                return None;
            }
            if let [TYPING] = *payload {
                m.typing = Some(now);
                return None;
            }
            // Not taken: what still comes (an older server, the direct path) is not shown.
            if !self.takes(&m.name, payload_stream(payload)) {
                return None;
            }
            drop(members);
            // The screen's sound carries its own numbering: relay numbers mix it with video.
            if let [SCREEN_AUDIO, a, b, c, d, opus @ ..] = payload {
                return Some((Track::Screen, u32::from_be_bytes([*a, *b, *c, *d]), opus));
            }
            #[cfg(feature = "video")]
            self.video.deliver(id, payload); // the terminal client has no video: dropped
            return None;
        }
        if let Some((&flags, name)) = payload.split_first() {
            if flags & LEAVING != 0 {
                members.remove(&id);
                self.gone.lock().unwrap().push(id);
                self.chime(false);
                return None;
            }
            m.muted = flags & 1 != 0;
            m.deafened = flags & 2 != 0;
            m.wants_direct = flags & DIRECT != 0;
            let raw = std::str::from_utf8(name)
                .ok()
                .and_then(clean_name)
                .unwrap_or_default();
            // Named once, then kept: of two Léa, the first heard stays "Léa".
            if m.raw != raw {
                let taken = |n: &str| {
                    n == self.name || members.iter().any(|(&o, other)| o != id && other.name == n)
                };
                let name = unique(&raw, taken);
                let m = members.get_mut(&id).unwrap();
                (m.raw, m.name) = (raw, name);
            }
        }
        None
    }

    /// Queues the join (`true`) or leave sound. Made once (see `chime_sound`): it is queued while
    /// the player list is locked, which the audio thread waits on.
    fn chime(&self, join: bool) {
        self.play(join as usize);
    }

    /// 0 leave, 1 join, 2 mention.
    fn play(&self, which: usize) {
        let sound = &self.chime_sounds[which];
        let mut chimes = self.chimes.lock().unwrap();
        // A second at most waiting: a flood of new ids (a buggy or hostile client) stays quiet.
        if chimes.len() < RATE as usize {
            chimes.extend(sound);
        }
    }

    /// Every player's voice and screen sound into `mono`, each at its volume.
    fn mix(&self, mix: &Speakers, mono: &mut [f32]) {
        // Members, then the rest, always in that order: two threads taking them the other way round would deadlock.
        let members = self.members.lock().unwrap();
        let volumes = self.volumes.lock().unwrap();
        let silenced = self.silenced.lock().unwrap();
        for ((id, _), sp) in mix.lock().unwrap().iter_mut() {
            let name = members.get(id).map(|m| &m.name);
            let volume = match name {
                Some(n) if silenced.contains(n) => 0.0,
                n => n.and_then(|n| volumes.get(n)).copied().unwrap_or(1.0),
            };
            sp.mix_into(mono, volume);
        }
    }

    /// `[CHAT, epoch, index, message]` from the server: taken if it is the next one we miss.
    /// Answers ours too, so we stop sending it again.
    /// True when a sync's batch may have just ended: ask for the next at once, not at the next
    /// keepalive (a long chat took a minute to reach a joiner, live messages waiting behind it).
    fn chat_heard(&self, pkt: &mut [u8]) -> bool {
        let Some((head, sealed)) = pkt.split_at_mut_checked(9) else {
            return false;
        };
        let epoch: [u8; 4] = head[1..5].try_into().unwrap();
        let index = u32::from_be_bytes(head[5..9].try_into().unwrap());
        let nonce = sealed.get(1..HEADER).map(<[u8]>::to_vec);
        let opened = open_voice(&self.cipher, sealed).and_then(|(id, _, body)| {
            let body = std::str::from_utf8(body).ok()?.to_owned();
            // As shown in the call ("Léa (2)"): they may have left since. Before the chat's lock.
            let mut members = self.members.lock().unwrap();
            let m = members.get_mut(&id);
            let shown = m.as_ref().map(|m| m.name.clone()).filter(|n| !n.is_empty());
            // Their message is here: no longer writing it.
            if let Some(m) = m {
                m.typing = None;
            }
            drop(members);
            Some((id, body, shown))
        });
        let mut chat = self.chat.lock().unwrap();
        if let Some(n) = nonce {
            chat.pending.retain(|(p, ..)| p[2..1 + HEADER] != n);
        }
        if epoch != chat.epoch {
            (chat.epoch, chat.have) = (epoch, 0); // the call emptied while we were away
            // Its messages are numbered from 0 again: our reactions to the old ones would take
            // back the first ones to the new.
            chat.reacted.clear();
            chat.authors.clear();
            // Ours on screen keep their old numbers no more: an answer, a reaction or a pin to
            // one would go to the new message with that number.
            for l in &mut chat.lines {
                l.index = None;
            }
        }
        if index != chat.have {
            return false; // a copy, or one we missed something before: the next sync brings them in order
        }
        chat.have += 1;
        // One we cannot read still counts, or we would wait for it forever.
        let news = chat.synced || self.started.elapsed() > HISTORY_FOR;
        if let Some((id, body, shown)) = opened
            && self.chat_message(&mut chat, index, id, &body, shown)
            && news
        {
            self.play(2);
        }
        chat.version += 1;
        (chat.have as usize).is_multiple_of(crate::CHAT_BATCH)
    }

    /// Message `index` of the chat, from player `id` (`shown`: their name in the call, if there):
    /// a line, or a reaction to one. True if it names us.
    fn chat_message(&self, chat: &mut Chat, index: u32, id: [u8; 8], body: &str, shown: Option<String>) -> bool {
        let Some((meta, name, text)) = parse_body(body) else { return false };
        let me = id == self.id;
        let name = match me {
            true => self.name.clone(),
            false => (shown.or_else(|| clean_name(name))).unwrap_or_else(|| "Quelqu'un".into()),
        };
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        let (what, rest) = meta.and_then(|m| m.split_at_checked(1)).unwrap_or(("", ""));
        let mut line = ChatLine { name, text, me, index: Some(index), ..Default::default() };
        // Their own message, still there: what an edit or a deletion may touch.
        let own = |chat: &mut Chat, to: &str| -> Option<u32> {
            let to = to.parse::<u32>().ok()?;
            (chat.authors.get(&to) == Some(&id)).then_some(to)
        };
        match what {
            "m" => {
                let Some(to) = own(chat, rest) else { return false };
                let Some(t) = line_at(&mut chat.lines, to).filter(|t| !t.deleted && t.file.is_none()) else {
                    return false;
                };
                if !line.text.is_empty() {
                    t.mention = (t.mention && t.reply.is_some()) || (!me && mentions(&line.text, &self.name));
                    (t.text, t.edited) = (line.text, true);
                }
                return false;
            }
            "d" => {
                let Some(to) = own(chat, rest) else { return false };
                if let Some(t) = line_at(&mut chat.lines, to) {
                    t.text.clear();
                    (t.file, t.reply, t.mention, t.deleted) = (None, None, false, true);
                    (t.pinned, t.link) = (false, None);
                    t.reactions.clear();
                }
                return false;
            }
            "p" => {
                if let Some((to, on)) = rest.split_once('.')
                    && let Ok(to) = to.parse::<u32>()
                    && let Some(t) = line_at(&mut chat.lines, to).filter(|t| !t.deleted)
                {
                    t.pinned = on == "1";
                }
                return false;
            }
            "k" => {
                let mut parts = rest.split('\x1e');
                let Some(to) = parts.next().and_then(|to| own(chat, to)) else { return false };
                let [title, description, site, image] = [0; 4].map(|_| parts.next().unwrap_or(""));
                let preview = LinkPreview {
                    title: preview_text(title, PREVIEW_TEXT[0]),
                    description: preview_text(description, PREVIEW_TEXT[1]),
                    site: preview_text(site, PREVIEW_TEXT[2]),
                    image: SharedFile::parse(image),
                };
                if let Some(t) = line_at(&mut chat.lines, to).filter(|t| !t.deleted)
                    && !preview.title.is_empty()
                {
                    t.link = Some(preview);
                }
                return false;
            }
            "e" => {
                let Some((to, emoji)) = rest.split_once('.') else { return false };
                let Ok(to) = to.parse::<u32>() else { return false };
                if emoji.is_empty() || emoji.len() > 32 || emoji.contains(char::is_control) {
                    return false;
                }
                let key = (to, emoji.to_string(), id);
                let take_back = !chat.reacted.insert(key.clone());
                if take_back {
                    chat.reacted.remove(&key);
                }
                let Some(target) = line_at(&mut chat.lines, to) else { return false };
                let pos = target.reactions.iter().position(|r| r.emoji == emoji);
                match (take_back, pos) {
                    (true, Some(p)) => {
                        let r = &mut target.reactions[p];
                        if let Some(n) = r.names.iter().position(|n| *n == line.name) {
                            r.names.remove(n);
                        }
                        r.mine &= !me;
                        if r.names.is_empty() {
                            target.reactions.remove(p);
                        }
                    }
                    (true, None) => {}
                    (false, Some(p)) => {
                        target.reactions[p].names.push(line.name);
                        target.reactions[p].mine |= me;
                    }
                    (false, None) => target.reactions.push(Reaction {
                        emoji: emoji.into(),
                        names: vec![line.name],
                        mine: me,
                    }),
                }
                return false;
            }
            "r" => {
                if let Some(to) = rest.parse::<u32>().ok()
                    && let Some(t) = line_at(&mut chat.lines, to)
                {
                    let excerpt: String = t.text.chars().take(80).collect();
                    line.mention = t.me && !me;
                    line.reply = Some((to, t.name.clone(), excerpt));
                }
            }
            "f" => line.file = SharedFile::parse(rest),
            _ => {}
        }
        line.mention |= !me && mentions(&line.text, &self.name);
        let mention = line.mention;
        chat.authors.insert(index, id);
        chat.lines.push(line);
        mention
    }

    /// `[CHAT_SYNC, epoch, count]` from the server: once we have its `count` messages, the
    /// history is in.
    fn chat_end(&self, pkt: &[u8]) {
        let [_, e0, e1, e2, e3, c0, c1, c2, c3] = *pkt else { return };
        let count = u32::from_be_bytes([c0, c1, c2, c3]);
        let mut chat = self.chat.lock().unwrap();
        let epoch = [e0, e1, e2, e3];
        if !chat.synced && (count == 0 || (epoch == chat.epoch && chat.have >= count)) {
            chat.synced = true;
            chat.version += 1; // the apps take what came as already seen, then the rest as news
        }
    }

    /// Asks the server for the messages after those we have.
    fn chat_sync(&self, sock: &UdpSocket) {
        let have = self.chat.lock().unwrap().have;
        let _ = sock.send_to(&[&[CHAT_SYNC][..], &have.to_be_bytes()].concat(), self.server);
    }

    /// With each keepalive: asks for what we miss, sends ours again until answered, then gives up.
    fn chat_tick(&self, sock: &UdpSocket) {
        self.chat_sync(sock);
        let mut chat = self.chat.lock().unwrap();
        let Chat { lines, pending, version, .. } = &mut *chat;
        let before = lines.len();
        pending.retain(|(pkt, text, at)| {
            if at.elapsed() < CHAT_GIVE_UP {
                let _ = sock.send_to(pkt, self.server);
                return true;
            }
            let text = format!("Message non envoyé (serveur pas à jour ?) : {text}");
            lines.push(ChatLine { text, me: true, ..Default::default() });
            false
        });
        if lines.len() > before {
            *version += 1;
        }
    }

    /// Nothing from them for MEMBER_TIMEOUT: they left, their row goes. Their decoders stay
    /// (idle, about 40 KB each, until hang-up): they hold the numbers already played, so a
    /// recording of their packets sent again later is still refused, and someone back from a
    /// network drop (same id) goes on where they were.
    fn forget_departed(&self) {
        let mut members = self.members.lock().unwrap();
        let before = members.len();
        members.retain(|_, m| m.seen.elapsed() < MEMBER_TIMEOUT);
        if members.len() < before {
            self.chime(false); // gone without a word: crashed, or lost their connection
        }
    }
}

/// Two notes: up when someone arrives (D5, A5), down when someone goes, high for a mention.
fn chime_sound(notes: [f32; 2]) -> Vec<f32> {
    let note_len = (CHIME.as_secs_f32() / 2.0 * RATE as f32) as usize;
    (notes.iter())
        .flat_map(|&f| {
            (0..note_len).map(move |i| {
                let t = i as f32 / RATE as f32;
                let envelope = (t / 0.005).min(1.0) * (-t * 18.0).exp(); // 5 ms attack, a bell's fall
                let phase = std::f32::consts::TAU * f * t;
                0.22 * envelope * (phase.sin() + 0.3 * (2.0 * phase).sin())
            })
        })
        .collect()
}

/// A shared screen's sound, while sharing it: compressed and sent through the server, like video.
pub struct AudioOut {
    sh: Arc<Shared>,
    encoder: opus::Encoder,
    rs: Resampler,
    rate: u32,
    frame: Vec<f32>,
}

impl Session {
    /// Starts sending a shared screen's sound (the capture, per system, is the app's).
    pub fn screen_audio(&self) -> Result<AudioOut, Box<dyn Error>> {
        AudioOut::new(self.shared.clone())
    }
}

impl AudioOut {
    fn new(sh: Arc<Shared>) -> Result<AudioOut, Box<dyn Error>> {
        let mut encoder =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay)?;
        encoder.set_bitrate(opus::Bitrate::Bits(64_000))?; // music and game effects, not just speech
        Ok(AudioOut {
            sh,
            encoder,
            rs: Resampler::new(RATE, RATE),
            rate: RATE,
            frame: Vec::with_capacity(FRAME),
        })
    }

    /// Captured sound: interleaved, `channels` channels at `rate` Hz (mixed down to mono 48 kHz).
    /// Silence is not sent.
    pub fn push(&mut self, samples: &[f32], channels: usize, rate: u32) {
        if rate != self.rate {
            self.rate = rate;
            self.rs = Resampler::new(rate, RATE);
        }
        let AudioOut {
            sh,
            encoder,
            rs,
            frame,
            ..
        } = self;
        for s in samples.chunks(channels.max(1)) {
            rs.push(s.iter().sum::<f32>() / s.len() as f32, |y| {
                frame.push(y);
                if frame.len() < FRAME {
                    return;
                }
                let rms = (frame.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
                let mut payload = [0; 5 + MAX_OPUS];
                if rms > 1e-4
                    && let Ok(n) = encoder.encode_float(frame, &mut payload[5..])
                {
                    // Its own numbering, for the listeners' jitter buffer (relay numbers mix it with video).
                    let seq = sh.screen_seq.fetch_add(1, Relaxed);
                    payload[0] = SCREEN_AUDIO;
                    payload[1..5].copy_from_slice(&seq.to_be_bytes());
                    sh.send_relayed(&payload[..5 + n]);
                }
                frame.clear();
            });
        }
    }
}

/// The system's default mic (`input`) or output.
pub fn default_device(input: bool) -> Option<cpal::Device> {
    let host = cpal::default_host();
    if input {
        host.default_input_device()
    } else {
        host.default_output_device()
    }
}

/// Receive thread: peer list updates from the server, voice from peers or relay.
/// Keepalives go out from the same thread.
fn receive(rx: UdpSocket, sh: &Shared, auth: &Key, mix: &Speakers) {
    let mut buf = [0; 1500];
    // Presence goes out with the first keepalive, right away: the others see our name at once.
    let mut last_keepalive = Instant::now()
        .checked_sub(KEEPALIVE_EVERY)
        .unwrap_or_else(Instant::now);
    let (mut last_peers, mut presence_seq) = (Instant::now(), PRESENCE);
    // The last keepalive, until the server's answer: our ping.
    let mut asked: Option<Instant> = None;
    while !sh.stop.load(Relaxed) {
        // The server answers every keepalive. Silence means it forgot us: a network drop (Wi-Fi,
        // phone switching to 4G…), or a revoked invite. Stop the direct traffic first, or a kicked
        // player keeps hearing us, then rejoin with the same invite: only a revoked one fails.
        if last_peers.elapsed() > MEMBER_TIMEOUT {
            sh.peers.lock().unwrap().clear();
            sh.reconnecting.store(true, Relaxed);
            let rejoined = join(&rx, sh.server, auth, &sh.name, REJOIN_FOR);
            sh.reconnecting.store(false, Relaxed);
            let Some(p) = rejoined else {
                sh.lost.store(true, Relaxed);
                return;
            };
            *sh.peers.lock().unwrap() = p;
            last_peers = Instant::now();
            // join() resends on a slow network: an extra answer must not time a keepalive sent
            // before the drop (a ping of seconds, the video lowered).
            asked = None;
            let _ = rx.set_read_timeout(Some(RECV_TIMEOUT)); // join() set its own
        }
        if last_keepalive.elapsed() >= KEEPALIVE_EVERY {
            // Our version after the type byte: the server tells everyone who differs.
            let _ = rx.send_to(&[&[KEEPALIVE], VERSION.as_bytes()].concat(), sh.server);
            asked = Some(Instant::now());
            if let Some(ms) = sh.ping() {
                let [.., a, b] = ms.min(u16::MAX as u32).to_be_bytes();
                sh.send_relayed(&[STATS, a, b]);
            }
            sh.send_presence(&rx, presence_seq);
            presence_seq = presence_seq.wrapping_add(1) | PRESENCE;
            sh.send_skip(&rx);
            sh.sample_history();
            #[cfg(feature = "video")]
            video::keep_light(sh);
            sh.forget_departed();
            sh.chat_tick(&rx);
            last_keepalive = Instant::now();
        }
        let Ok((n, from)) = rx.recv_from(&mut buf) else {
            continue;
        };
        sh.down.add(n);
        let pkt = &mut buf[..n];
        if from == sh.server && pkt.first() == Some(&PEERS) {
            if let Some(p) = parse_peers(auth, pkt) {
                *sh.peers.lock().unwrap() = p;
                last_peers = Instant::now();
                if let Some(t) = asked.take() {
                    sh.rtt.store(t.elapsed().as_millis() as u32, Relaxed);
                }
            }
            continue;
        }
        if from == sh.server && pkt.first() == Some(&CHAT) {
            if sh.chat_heard(pkt) {
                sh.chat_sync(&rx);
            }
            continue;
        }
        if from == sh.server && pkt.first() == Some(&CHAT_SYNC) {
            sh.chat_end(pkt);
            continue;
        }
        if from == sh.server && matches!(pkt.first(), Some(&(FILE_NEW | FILE_PUT | FILE_GET))) {
            sh.file_heard(pkt);
            continue;
        }
        if from == sh.server && pkt.first() == Some(&VERSIONS) {
            if let Some(v) = parse_versions(auth, pkt) {
                *sh.versions.lock().unwrap() = v;
            }
            continue;
        }
        let Some((id, seq, payload)) = open_voice(&sh.cipher, pkt) else {
            continue;
        };
        let Some((track, seq, sound)) = sh.heard(id, seq, payload, (from != sh.server).then_some(from)) else {
            continue;
        };
        let mut speakers = mix.lock().unwrap();
        // shortcut: a decoder per (id, track) is never freed, so new ids stop at 64 (a buggy or
        // hostile client sending random ids); free departed ones if calls ever get that big.
        let full = speakers.len() >= 64;
        let sp = match speakers.entry((id, track)) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(_) if full => continue,
            Entry::Vacant(e) => {
                let Ok(sp) = Speaker::new() else { continue };
                e.insert(sp)
            }
        };
        // With their video on, their sound waits for it (quality mode); without, none (performance).
        #[cfg(feature = "video")]
        sp.set_floor(sh.video.voice_delay(id));
        match track {
            Track::Voice => push_voice(sp, seq, sound),
            Track::Screen => sp.push(seq, sound),
        }
    }
}

/// Removes steady background noise (fan, keyboard hum, street) from a 10 ms mic frame into `clean`,
/// so the gate and the encoder only see the voice. RNNoise delays the sound by one frame (10 ms).
/// `frame` is scaled in place: RNNoise works on 16-bit sample values.
fn denoise_frame(st: &mut DenoiseState, frame: &mut [f32], clean: &mut [f32; FRAME]) {
    const _: () = assert!(DenoiseState::FRAME_SIZE == FRAME);
    frame.iter_mut().for_each(|x| *x *= 32768.0);
    st.process_frame(clean, frame);
    clean.iter_mut().for_each(|x| *x /= 32768.0);
}

/// Voice payload: this frame's length (2 bytes), this frame, then the previous frame again, so
/// a lost packet is replayed from the next one (like WebRTC's RED) instead of concealed.
/// `pkt[HEADER + 2..][..n]` holds the new frame; writes the rest, returns the payload length
/// and keeps the frame in `prev` for the next packet.
fn pack_frames(pkt: &mut [u8], n: usize, prev: &mut Vec<u8>) -> usize {
    let body = HEADER + 2;
    pkt[HEADER..body].copy_from_slice(&(n as u16).to_be_bytes());
    pkt[body + n..][..prev.len()].copy_from_slice(prev);
    let len = 2 + n + prev.len();
    prev.clear();
    prev.extend_from_slice(&pkt[body..body + n]); // within capacity: no allocation in the audio thread
    len
}

/// A payload made by `pack_frames` without the previous frame's copy: the first after a silence.
fn first_of_sentence(p: &[u8]) -> bool {
    p.split_first_chunk::<2>().is_some_and(|(len, rest)| rest.len() == u16::from_be_bytes(*len) as usize)
}

/// Reads a payload made by `pack_frames`; a malformed one is dropped.
fn push_voice(sp: &mut Speaker, seq: u32, p: &[u8]) {
    let Some((len, rest)) = p.split_first_chunk::<2>() else {
        return;
    };
    let Some((opus, prev)) = rest.split_at_checked(u16::from_be_bytes(*len) as usize) else {
        return;
    };
    // The copy first: it fills the slot of a lost packet (or resyncs a speaker one frame earlier).
    if !prev.is_empty() {
        sp.push(seq.wrapping_sub(1), prev);
    }
    sp.push(seq, opus);
}

/// Capture → gate → Opus → encrypt → send to server (relay) and to each peer directly.
/// Receivers keep whichever copy arrives first, so the fastest path always wins.
fn build_input(mic: &cpal::Device, shared: &Arc<Shared>) -> Result<cpal::Stream, Box<dyn Error>> {
    let cfg = pick_config(mic.supported_input_configs()?)?;
    let mut tx = Sender::new(shared.clone())?;
    let (mut frame, ch) = (Vec::with_capacity(FRAME), cfg.channels as usize);
    let mut rs = Resampler::new(cfg.sample_rate, RATE);
    // Raised from 16 kHz (Bluetooth), linear steps leave echoes of the voice up high: removed.
    let mut lp = Lowpass::below(cfg.sample_rate);
    let stream = mic.build_input_stream(
        cfg,
        move |data: &[f32], _: &_| {
            for s in data.chunks(ch) {
                rs.push(s[0], |y| {
                    frame.push(lp.run(y));
                    if frame.len() == FRAME {
                        tx.frame(&mut frame);
                        frame.clear();
                    }
                });
            }
        },
        audio_error(0, shared.clone()),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// What becomes of each 10 ms of mic sound, once at 48 kHz: echo and noise removed, voice gate,
/// Opus, encryption, sent.
struct Sender {
    sh: Arc<Shared>,
    encoder: opus::Encoder,
    /// Echo canceller (AEC3). With a headset it hears no echo and lets the voice through as is.
    aec: AudioProcessing,
    /// Scratch frames for the canceller: the speakers' sound, its unused output, the mic cleaned.
    far: [f32; FRAME],
    sink: [f32; FRAME],
    unechoed: [f32; FRAME],
    denoise: Box<DenoiseState<'static>>,
    clean: [f32; FRAME],
    /// Last frame sent, repeated in the next packet.
    prev: Vec<u8>,
    /// Frames left before the gate closes.
    hang: u32,
}

impl Sender {
    fn new(sh: Arc<Shared>) -> Result<Sender, Box<dyn Error>> {
        let mut encoder =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay)?;
        encoder.set_bitrate(opus::Bitrate::Bits(32_000))?;
        let aec = AudioProcessing::builder()
            .config(sonora::Config {
                echo_canceller: Some(EchoCanceller::default()),
                ..Default::default()
            })
            .capture_config(sonora::StreamConfig::new(RATE, 1))
            .render_config(sonora::StreamConfig::new(RATE, 1))
            .build();
        Ok(Sender {
            sh,
            encoder,
            aec,
            far: [0.0; FRAME],
            sink: [0.0; FRAME],
            unechoed: [0.0; FRAME],
            denoise: DenoiseState::new(),
            clean: [0.0; FRAME],
            prev: Vec::with_capacity(MAX_OPUS),
            hang: 0,
        })
    }

    fn frame(&mut self, frame: &mut [f32]) {
        self.process(frame);
        let sh = &*self.sh;
        let rms = (self.clean.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
        self.hang = if rms > f32::from_bits(sh.threshold.load(Relaxed)) {
            HANG_FRAMES
        } else {
            self.hang.saturating_sub(1)
        };
        sh.level.fetch_max(rms.to_bits(), Relaxed);
        let send = self.hang > 0 && !sh.muted.load(Relaxed);
        sh.talking.store(send, Relaxed);
        if !send {
            // The next packet starts a new sentence: its copy must not replay words from before
            // the silence, nor what was said while muted.
            self.prev.clear();
            return;
        }
        let mut pkt = [0; HEADER + 2 + 2 * MAX_OPUS + TAG];
        let body = HEADER + 2;
        let Ok(n) = self
            .encoder
            .encode_float(&self.clean, &mut pkt[body..body + MAX_OPUS])
        else {
            return;
        };
        let payload = pack_frames(&mut pkt, n, &mut self.prev);
        let seq = sh.seq.fetch_add(1, Relaxed);
        let len = seal_voice(&sh.cipher, sh.id, seq, &mut pkt, payload);
        let _ = sh.sock.send_to(&pkt[..len], sh.server);
        sh.up.add(len);
        for p in sh.peers.lock().unwrap().iter() {
            let _ = sh.sock.send_to(&pkt[..len], p);
            sh.up.add(len);
        }
    }

    /// `frame` into `self.clean`, through the processing the player chose. Both off, it is a
    /// copy: no latency added.
    fn process(&mut self, frame: &mut [f32]) {
        if self.sh.unecho.load(Relaxed) {
            self.cancel_echo(frame);
        } else {
            self.sh.far.lock().unwrap().clear(); // stale once it is turned back on
        }
        if self.sh.denoise.load(Relaxed) {
            denoise_frame(&mut self.denoise, frame, &mut self.clean);
        } else {
            self.clean.copy_from_slice(frame);
        }
    }

    /// Without a headset the mic hears the speakers: the others would hear themselves. AEC3 gets
    /// what was played since the last frame, finds the delay to the mic itself (tested up to
    /// 400 ms) and removes that sound from `frame`. Delays the voice by 8 ms (measured).
    /// shortcut: sonora allocates once per capture frame (tiny); fine unless glitches show up.
    fn cancel_echo(&mut self, frame: &mut [f32]) {
        loop {
            let mut far = self.sh.far.lock().unwrap();
            if far.len() < FRAME {
                break;
            }
            for (d, s) in self.far.iter_mut().zip(far.drain(..FRAME)) {
                *d = s;
            }
            drop(far); // not held while processing: the speakers' thread waits on it
            let _ = (self.aec).process_render_f32(&[&self.far], &mut [&mut self.sink]);
        }
        let _ = self.aec.set_stream_delay_ms(0); // a hint only, required each frame
        if self
            .aec
            .process_capture_f32(&[frame], &mut [&mut self.unechoed])
            .is_ok()
        {
            frame.copy_from_slice(&self.unechoed);
        }
    }
}

/// Mix every speaker; decoding happens here, just in time (see Speaker).
fn build_output(
    out: &cpal::Device,
    speakers: &Speakers,
    shared: &Arc<Shared>,
) -> Result<cpal::Stream, Box<dyn Error>> {
    let cfg = pick_config(out.supported_output_configs()?)?;
    let (mix, och, sh) = (speakers.clone(), cfg.channels as usize, shared.clone());
    let mut play = Playback::new(cfg.sample_rate);
    let stream = out.build_output_stream(
        cfg,
        move |data: &mut [f32], _: &_| {
            let n = data.len() / och;
            play.top_up(&sh, &mix, n);
            for (f, s) in data.chunks_mut(och).zip(play.played.drain(..n)) {
                f.fill(s);
            }
        },
        audio_error(1, shared.clone()),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// The call's sound at the output's own rate (Windows outputs often run at 44.1 kHz, Bluetooth
/// headsets in call mode at 16 or 24 kHz): mixed at 48 kHz, what the echo canceller compares the
/// mic with, then resampled. At 48 kHz it passes through, one sample late.
struct Playback {
    mono: Vec<f32>,
    /// Lowered to 16 kHz (Bluetooth in call mode), the highs would fold back as a hiss: removed first.
    lp: Lowpass,
    rs: Resampler,
    /// Ready to play, at the output's rate.
    played: VecDeque<f32>,
}

impl Playback {
    fn new(rate: u32) -> Playback {
        Playback {
            mono: Vec::with_capacity(48),
            lp: Lowpass::below(rate),
            rs: Resampler::new(RATE, rate),
            played: VecDeque::with_capacity(8192),
        }
    }

    /// Mixes 1 ms at a time until `n` samples are ready.
    fn top_up(&mut self, sh: &Shared, mix: &Speakers, n: usize) {
        let Playback {
            mono,
            lp,
            rs,
            played,
        } = self;
        while played.len() < n {
            mono.clear();
            mono.resize(48, 0.0);
            sh.mix(mix, mono);
            let mut chimes = sh.chimes.lock().unwrap();
            let n = chimes.len().min(mono.len());
            mono.iter_mut()
                .zip(chimes.drain(..n))
                .for_each(|(m, c)| *m += c);
            drop(chimes);
            if sh.deafened.load(Relaxed) {
                mono.fill(0.0);
            }
            // Clipped once, here: the echo canceller must get exactly what the speakers play.
            mono.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
            if sh.unecho.load(Relaxed) {
                let mut far = sh.far.lock().unwrap();
                if far.len() + mono.len() > RATE as usize {
                    far.clear(); // nobody read it for 1 s (mic stream dead): start afresh
                }
                far.extend(mono.iter()); // within capacity: no allocation in the audio thread
            }
            for &x in mono.iter() {
                rs.push(lp.run(x), |y| played.push_back(y));
            }
        }
    }
}

/// `side`: 0 = mic, 1 = output, as in `Shared::failed`.
fn audio_error(side: usize, shared: Arc<Shared>) -> impl FnMut(cpal::Error) {
    move |e| match e.kind() {
        ErrorKind::Xrun => {
            shared.glitches.fetch_add(1, Relaxed);
        }
        // The stream keeps running: rerouted to the new default device, or no real-time priority.
        ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {}
        _ => {
            let what = ["micro", "haut-parleur"][side];
            eprintln!("\n{what} : {e}");
            *shared.failed[side].lock().unwrap() = Some(format!("{what} : {e}"));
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

/// Low-pass at 48 kHz, cut at 45 % of a lower `rate` (two Butterworth biquads, RBJ's cookbook):
/// what that rate cannot carry goes before a rate change, and the echoes linear interpolation
/// leaves after one. At 48 kHz or more it passes the sound through untouched.
struct Lowpass {
    /// b0, b1, b2, a1, a2 (a0 = 1).
    c: [f32; 5],
    /// Per stage: the last two inputs, the last two outputs.
    z: [[f32; 4]; 2],
}

impl Lowpass {
    fn below(rate: u32) -> Lowpass {
        let c = if rate >= RATE {
            [1.0, 0.0, 0.0, 0.0, 0.0]
        } else {
            let w = std::f32::consts::TAU * 0.45 * rate as f32 / RATE as f32;
            let (cos, alpha) = (w.cos(), w.sin() / std::f32::consts::SQRT_2); // Q = 1/√2
            let a0 = 1.0 + alpha;
            let b = (1.0 - cos) / 2.0 / a0;
            [b, 2.0 * b, b, -2.0 * cos / a0, (1.0 - alpha) / a0]
        };
        Lowpass {
            c,
            z: [[0.0; 4]; 2],
        }
    }

    fn run(&mut self, mut x: f32) -> f32 {
        let [b0, b1, b2, a1, a2] = self.c;
        for z in &mut self.z {
            let y = b0 * x + b1 * z[0] + b2 * z[1] - a1 * z[2] - a2 * z[3];
            *z = [x, z[0], y, z[2]];
            x = y;
        }
        x
    }
}

/// Windows mics only open at their native rate (often 44.1 kHz, 16 kHz for Bluetooth headsets):
/// linear resampling to 48 kHz, plenty for voice. At 48 kHz it passes samples through.
struct Resampler {
    step: f32,
    t: f32,
    prev: f32,
}

impl Resampler {
    /// From `from` Hz to `to` Hz.
    fn new(from: u32, to: u32) -> Resampler {
        Resampler {
            step: from as f32 / to as f32,
            t: 0.0,
            prev: 0.0,
        }
    }

    fn push(&mut self, x: f32, mut out: impl FnMut(f32)) {
        while self.t < 1.0 {
            out(self.prev + (x - self.prev) * self.t);
            self.t += self.step;
        }
        self.t -= 1.0;
        self.prev = x;
    }
}

/// Diffuse noise (fan, room, street: mostly low-pitched) comes out at least 20 dB quieter, under
/// the default gate threshold, while a voice-like sound (harmonics of 150 Hz, syllables at 4 Hz)
/// keeps most of its level. Mic samples scaled wrong, the voice would be wiped out too.
#[test]
fn background_noise_is_removed_not_the_voice() {
    // Average level in dB over the last 3 s of 5 s, once RNNoise has learnt the noise.
    let level = |sample: &mut dyn FnMut(usize) -> f32| {
        let (mut st, mut clean) = (DenoiseState::new(), [0.0; FRAME]);
        let (mut before, mut after) = (0.0, 0.0);
        for k in 0..500 {
            let mut frame: Vec<f32> = (0..FRAME).map(|i| sample(k * FRAME + i)).collect();
            let rms = |f: &[f32]| (f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
            let r = rms(&frame);
            denoise_frame(&mut st, &mut frame, &mut clean);
            if k >= 200 {
                before += r / 300.0;
                after += rms(&clean) / 300.0;
            }
        }
        (20.0 * f32::log10(before), 20.0 * f32::log10(after))
    };
    let (mut seed, mut low) = (1u32, 0.0f32);
    let (noise_in, noise_out) = level(&mut |_| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        low = 0.98 * low + 0.02 * ((seed >> 8) as f32 / (1 << 24) as f32 - 0.5);
        low
    });
    assert!(
        noise_out < noise_in - 20.0,
        "noise {noise_in} dB -> {noise_out} dB"
    );
    assert!(noise_out < -40.0); // the default gate threshold (0.01)
    let (voice_in, voice_out) = level(&mut |n| {
        let t = n as f32 / RATE as f32;
        let syllables = (std::f32::consts::TAU * 4.0 * t).sin().max(0.0);
        let harmonics: f32 = (1..20)
            .map(|h| (std::f32::consts::TAU * 150.0 * h as f32 * t).sin() / h as f32)
            .sum();
        0.05 * syllables * harmonics
    });
    assert!(
        voice_out > voice_in - 6.0,
        "voice {voice_in} dB -> {voice_out} dB"
    );
}

/// Without a headset the mic hears the friend's voice from the speakers (60 ms later, through
/// the room). That echo alone must not open the gate (the friend would hear themselves), while
/// my own voice still goes out.
#[test]
fn speaker_echo_is_not_sent_back() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let sh = Arc::new(Shared::new(
        UdpSocket::bind("127.0.0.1:0").unwrap(),
        server.local_addr().unwrap(),
        &random(),
        "Moi".into(),
        vec![],
        0.01, // the default gate threshold, -40 dB
    ));
    sh.unecho.store(true, Relaxed);
    let mut tx = Sender::new(sh.clone()).unwrap();
    // Voice-like: harmonics of f0 wobbling in pitch, syllables at 4 Hz.
    let voice = |n: usize, f0: f32, phase: f32| {
        use std::f32::consts::TAU;
        let t = n as f32 / RATE as f32;
        let f = f0 * (1.0 + 0.05 * (TAU * 0.7 * t).sin());
        let syllables = (TAU * 4.0 * t + phase).sin().max(0.0);
        (1..15)
            .map(|h| (TAU * f * h as f32 * t).sin() / h as f32)
            .sum::<f32>()
            * 0.15
            * syllables
    };
    let friend = |n: usize| voice(n, 130.0, 0.0);
    let echo = |n: usize| {
        let at = |d: usize| n.checked_sub(d).map_or(0.0, friend);
        0.5 * at(2880) + 0.25 * at(3120) + 0.1 * at(3580) // 60 ms, then the walls
    };
    let mut buf = [0; 1500];
    let mut sent = |frames: std::ops::Range<usize>, me: bool| {
        while server.recv(&mut buf).is_ok() {} // what came before
        for f in frames {
            let n = f * FRAME;
            // The speakers play the friend (output callback), then the mic frame comes in.
            sh.far.lock().unwrap().extend((n..n + FRAME).map(friend));
            let mut mic: Vec<f32> = (n..n + FRAME)
                .map(|n| echo(n) + if me { voice(n, 210.0, 1.0) } else { 0.0 })
                .collect();
            tx.frame(&mut mic);
        }
        std::thread::sleep(Duration::from_millis(20));
        std::iter::from_fn(|| server.recv(&mut buf).ok()).count()
    };
    sent(0..200, false); // 2 s for the canceller to find the echo
    assert_eq!(sent(200..500, false), 0, "echo sent back to the friend");
    assert!(sent(500..700, true) > 100, "my voice is not sent");
}

/// Latency first: with noise reduction and echo cancellation off, the mic frame goes to the
/// encoder untouched, not one sample late. On, each one changes it.
#[test]
fn mic_processing_off_adds_nothing() {
    let sh = Arc::new(Shared::new(
        UdpSocket::bind("127.0.0.1:0").unwrap(),
        "127.0.0.1:9".parse().unwrap(),
        &random(),
        "Moi".into(),
        vec![],
        1.0, // gate closed: nothing sent
    ));
    let mut tx = Sender::new(sh.clone()).unwrap();
    let frame: Vec<f32> = (0..FRAME).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
    let processed = |tx: &mut Sender| {
        tx.process(&mut frame.clone());
        tx.clean.to_vec()
    };
    sh.denoise.store(false, Relaxed);
    assert_eq!(processed(&mut tx), frame);
    sh.denoise.store(true, Relaxed);
    assert_ne!(processed(&mut tx), frame);
    sh.denoise.store(false, Relaxed);
    sh.unecho.store(true, Relaxed);
    assert_ne!(processed(&mut tx), frame);
}

/// Nothing said while muted leaves the computer: no packet, and the first packet after unmuting
/// carries no copy of the previous (muted) frame.
#[test]
fn muted_mic_sends_nothing() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let voice = random();
    let sh = Arc::new(Shared::new(
        sock,
        server.local_addr().unwrap(),
        &voice,
        "Moi".into(),
        vec![],
        0.0, // any sound opens the gate
    ));
    let mut tx = Sender::new(sh.clone()).unwrap();
    let speech = |k: usize| -> Vec<f32> {
        (0..FRAME)
            .map(|i| ((k * FRAME + i) as f32 * 0.02).sin() * 0.3)
            .collect()
    };
    let mut buf = [0; 1500];
    let mut received = || {
        std::thread::sleep(Duration::from_millis(20));
        let mut payloads = vec![];
        while let Ok(n) = server.recv(&mut buf) {
            let (_, _, p) = open_voice(&cipher(&voice), &mut buf[..n]).unwrap();
            payloads.push(p.to_vec());
        }
        payloads
    };
    for k in 0..3 {
        tx.frame(&mut speech(k)); // talking normally first: copies are on
    }
    assert_eq!(received().len(), 3);
    sh.muted.store(true, Relaxed);
    for k in 3..50 {
        tx.frame(&mut speech(k));
    }
    assert!(received().is_empty(), "sent while muted");
    assert!(!sh.talking.load(Relaxed));
    sh.muted.store(false, Relaxed);
    tx.frame(&mut speech(50));
    tx.frame(&mut speech(51));
    let sent = received();
    assert_eq!(sent.len(), 2);
    let copy_len = |p: &[u8]| p.len() - 2 - u16::from_be_bytes([p[0], p[1]]) as usize;
    assert_eq!(
        copy_len(&sent[0]),
        0,
        "muted speech repeated after unmuting"
    );
    assert!(copy_len(&sent[1]) > 0); // copies resume from there
}

/// Names and mute states travel sealed between players and fill the participant list; voice
/// lights a row up; a player silent for MEMBER_TIMEOUT disappears, decoder included.
#[test]
fn players_show_with_their_name_and_who_talks() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let to_us = sock.local_addr().unwrap();
    let voice = random();
    let sh = Arc::new(Shared::new(
        sock.try_clone().unwrap(),
        server.local_addr().unwrap(),
        &voice,
        "Moi".into(),
        vec![],
        0.01,
    ));
    sock.set_read_timeout(Some(RECV_TIMEOUT)).unwrap();
    sh.muted.store(true, Relaxed);
    let (rx_sh, mix) = (sh.clone(), Speakers::default());
    let rx_mix = mix.clone();
    std::thread::spawn(move || receive(sock, &rx_sh, &random(), &rx_mix));

    // Our presence reaches the server at once, sealed: name and mute flag inside.
    let c = cipher(&voice);
    let mut buf = [0; 1500];
    let ours = loop {
        let n = server.recv(&mut buf).unwrap();
        if buf[0] == VOICE {
            break buf[..n].to_vec(); // skip the keepalive
        }
    };
    assert!(
        !ours.windows(3).any(|w| w == b"Moi"),
        "name readable by the server"
    );
    let mut ours = ours;
    let (_, seq, p) = open_voice(&c, &mut ours).unwrap();
    assert!(seq & PRESENCE != 0);
    assert_eq!(p, b"\x01Moi");

    // Alice's presence (her name with a control character), then her voice.
    let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
    let send = |seq: u32, payload: &[u8]| {
        let mut pkt = [0; 200];
        pkt[HEADER..][..payload.len()].copy_from_slice(payload);
        let n = seal_voice(&c, [9; 8], seq, &mut pkt, payload.len());
        peer.send_to(&pkt[..n], to_us).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    };
    send(PRESENCE, b"\x02Alice\x07");
    let alice = |talking| Person {
        name: "Alice".into(),
        talking,
        muted: false,
        deafened: true,
        me: false,
        volume: 1.0,
        ping: None,
        direct: true, // straight from her socket, not the server's
        loss: None,
        jitter: None,
        down: None,
        up: None,
        silenced: false,
    };
    // What came from her depends on the timing: left out.
    let others = || sh.others().into_iter().map(|p| Person { down: None, ..p }).collect::<Vec<_>>();
    assert_eq!(others(), vec![alice(false)]);
    send(0, &[0, 1, 0xF8]); // 1 byte of Opus, no copy
    assert_eq!(others(), vec![alice(true)]);
    assert!(mix.lock().unwrap().contains_key(&([9; 8], Track::Voice)));
    std::thread::sleep(TALK_SHOWN);
    assert_eq!(others(), vec![alice(false)]);

    // Alice gone quiet for good: her row goes. Her decoder stays: it refuses her old packets
    // sent again (see speaker.rs, replayed_packets_are_ignored).
    for m in sh.members.lock().unwrap().values_mut() {
        m.seen = Instant::now() - MEMBER_TIMEOUT;
    }
    sh.forget_departed();
    assert!(sh.others().is_empty());
    assert!(mix.lock().unwrap().contains_key(&([9; 8], Track::Voice)));
    sh.stop.store(true, Relaxed);
}

/// Alice shares her screen's sound (stereo, 44.1 kHz): through a fake server it reaches Bob, who
/// plays it on its own track, apart from Alice's voice. Silence is not sent.
#[test]
fn screen_sound_reaches_the_others() {
    let voice = random();
    let relay = UdpSocket::bind("127.0.0.1:0").unwrap();
    relay
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let player = |name: &str| {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sh = Arc::new(Shared::new(
            sock.try_clone().unwrap(),
            relay.local_addr().unwrap(),
            &voice,
            name.into(),
            vec![],
            0.01,
        ));
        sock.set_read_timeout(Some(RECV_TIMEOUT)).unwrap();
        let (rx_sh, mix) = (sh.clone(), Speakers::default());
        let rx_mix = mix.clone();
        std::thread::spawn(move || receive(sock, &rx_sh, &random(), &rx_mix));
        (sh, mix)
    };
    let ((alice, _), (bob, bob_mix)) = (player("Alice"), player("Bob"));
    let mut out = AudioOut::new(alice.clone()).unwrap();
    let relayed = |out: &mut AudioOut, samples: &[f32]| {
        out.push(samples, 2, 44_100);
        let mut buf = [0; 1500];
        let mut n_sent = 0;
        while let Ok((n, from)) = relay.recv_from(&mut buf) {
            // Alice's relayed packets: VIDEO bit in their sequence number (byte 9).
            if from == alice.sock.local_addr().unwrap() && n > HEADER && buf[9] & 0xC0 == 0x40 {
                relay
                    .send_to(&buf[..n], bob.sock.local_addr().unwrap())
                    .unwrap();
                n_sent += 1;
            }
        }
        n_sent
    };
    // 100 ms of a 440 Hz tone, stereo 44.1 kHz.
    let tone: Vec<f32> = (0..4410 * 2)
        .map(|i| ((i / 2) as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.3)
        .collect();
    assert!(relayed(&mut out, &tone) >= 9, "about 10 frames of 10 ms");
    let silence = vec![0.0; 4410 * 2];
    relayed(&mut out, &silence); // the tone's last few samples still go
    assert_eq!(relayed(&mut out, &silence), 0, "silence sent");
    std::thread::sleep(Duration::from_millis(100));
    let mut speakers = bob_mix.lock().unwrap();
    assert!(!speakers.contains_key(&(alice.id, Track::Voice)));
    let sp = speakers
        .get_mut(&(alice.id, Track::Screen))
        .expect("no screen track at Bob's");
    let mut played = [0.0; FRAME];
    sp.mix_into(&mut played, 1.0);
    assert!(played.iter().any(|&x| x.abs() > 0.05), "nothing to play");
    drop(speakers);
    // A second share (a new AudioOut) after a longer first one: its sound must play, not be
    // taken for old packets of the first share played again.
    for _ in 0..10 {
        relayed(&mut out, &tone);
    }
    std::thread::sleep(Duration::from_millis(100));
    let screen = (alice.id, Track::Screen);
    let mut all = vec![0.0; RATE as usize * 2];
    bob_mix
        .lock()
        .unwrap()
        .get_mut(&screen)
        .unwrap()
        .mix_into(&mut all, 1.0); // heard through
    let mut again = AudioOut::new(alice.clone()).unwrap();
    assert!(relayed(&mut again, &tone) >= 9);
    std::thread::sleep(Duration::from_millis(100));
    let mut played = [0.0; FRAME];
    bob_mix
        .lock()
        .unwrap()
        .get_mut(&screen)
        .unwrap()
        .mix_into(&mut played, 1.0);
    assert!(
        played.iter().any(|&x| x.abs() > 0.05),
        "second share silent"
    );
    alice.stop.store(true, Relaxed);
    bob.stop.store(true, Relaxed);
}

/// Packet 6 is lost on the way, yet the listener hears exactly what the sender said: the copy
/// in packet 7 arrives before frame 6 is due.
#[test]
fn lost_packet_is_replayed_from_the_next_one() {
    let mut enc =
        opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay).unwrap();
    let mut prev = Vec::with_capacity(MAX_OPUS);
    let payloads: Vec<Vec<u8>> = (0..12)
        .map(|k| {
            let f: Vec<f32> = (0..FRAME)
                .map(|i| ((k * FRAME + i) as f32 * 0.06).sin() * 0.5)
                .collect();
            let mut pkt = [0; HEADER + 2 + 2 * MAX_OPUS + TAG];
            let n = enc
                .encode_float(&f, &mut pkt[HEADER + 2..HEADER + 2 + MAX_OPUS])
                .unwrap();
            let len = pack_frames(&mut pkt, n, &mut prev);
            pkt[HEADER..HEADER + len].to_vec()
        })
        .collect();
    let (mut all, mut lossy) = (Speaker::new().unwrap(), Speaker::new().unwrap());
    let (mut heard, mut sent) = (Vec::new(), Vec::new());
    for (k, p) in payloads.iter().enumerate() {
        push_voice(&mut all, k as u32, p);
        if k != 6 {
            push_voice(&mut lossy, k as u32, p);
        }
        if k >= 3 {
            let (mut a, mut b) = ([0.0; FRAME], [0.0; FRAME]);
            all.mix_into(&mut a, 1.0);
            lossy.mix_into(&mut b, 1.0);
            sent.extend(a);
            heard.extend(b);
        }
    }
    assert!(sent.iter().any(|&x| x != 0.0));
    assert_eq!(heard, sent);
    push_voice(&mut lossy, 12, &[0, 99, 1]); // length past the end: ignored, no panic
}

/// A member hears from the server at every keepalive. When the server forgets us, the client
/// drops its peers (a kicked player must not keep exchanging voice with us) and rejoins: that
/// works after a network drop, and fails for good once the invite is revoked.
#[test]
fn call_survives_a_network_drop_but_not_a_revoked_invite() {
    let (auth, voice) = derive(&random());
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server
        .set_read_timeout(Some(MEMBER_TIMEOUT + Duration::from_secs(2)))
        .unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(RECV_TIMEOUT)).unwrap();
    let peer: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let sh = Arc::new(Shared::new(
        sock.try_clone().unwrap(),
        server.local_addr().unwrap(),
        &voice,
        "Moi".into(),
        vec![peer],
        0.01,
    ));
    let t0 = Instant::now();
    let rx_sh = sh.clone();
    std::thread::spawn(move || receive(sock, &rx_sh, &auth, &Speakers::default()));
    let mut buf = [0; 128];
    let mut wait_for = |len: usize| loop {
        let (n, from) = server.recv_from(&mut buf).unwrap();
        if n == len {
            break from; // keepalives and presence are skipped
        }
    };

    // The server never answers the keepalives, as after a network drop: the client rejoins.
    let client = wait_for(HELLO_LEN);
    assert!(t0.elapsed() >= MEMBER_TIMEOUT);
    assert!(sh.peers.lock().unwrap().is_empty());
    assert!(sh.reconnecting.load(Relaxed));
    server.send_to(&[CHALLENGE; 33], client).unwrap();
    wait_for(65 + "Moi".len()); // JOIN
    let member = || crate::Member {
        seen: Instant::now(),
        name: String::new(),
        version: None,
        skip: vec![],
    };
    let members = HashMap::from([(peer, member()), (client, member())]);
    send_peers(&server, &auth, &members, client);
    while sh.peers.lock().unwrap().is_empty() {
        assert!(t0.elapsed() < MEMBER_TIMEOUT * 2, "rejoin ignored");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!sh.lost.load(Relaxed) && !sh.reconnecting.load(Relaxed));

    // Silence again, and the rejoin gets no answer (revoked invite): the call is over.
    while !sh.lost.load(Relaxed) {
        assert!(t0.elapsed() < Duration::from_secs(25), "call never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(t0.elapsed() >= MEMBER_TIMEOUT * 2 + REJOIN_FOR);
    assert!(sh.peers.lock().unwrap().is_empty());
}

/// Chat messages are taken in the server's order, once each; ours stop being sent again once
/// the server has them; a new epoch (the call emptied while we were away) counts from 0 again.
#[test]
fn chat_follows_the_server() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let voice = random();
    let sh = Shared::new(sock, addr, &voice, "Moi".into(), vec![], 0.01);
    // `[CHAT, epoch, index, message]` from the server, `body` sealed by `id`.
    let from = |key: &Key, epoch: u8, index: u32, id: [u8; 8], seq: u32, body: &[u8]| {
        let mut pkt = vec![0; 9 + HEADER + body.len() + TAG];
        pkt[0] = CHAT;
        pkt[1..5].fill(epoch);
        pkt[5..9].copy_from_slice(&index.to_be_bytes());
        pkt[9 + HEADER..][..body.len()].copy_from_slice(body);
        seal_voice(&cipher(key), id, seq, &mut pkt[9..], body.len());
        pkt
    };
    let shown = || {
        let chat = sh.chat.lock().unwrap();
        (chat.lines.iter())
            .map(|l| format!("{}{}:{}", if l.me { "*" } else { "" }, l.name, l.text))
            .collect::<Vec<_>>()
    };
    sh.chat_heard(&mut from(&voice, 1, 1, [7; 8], 1, b"Lea\nsecond")); // ahead: waits for 0
    sh.chat_heard(&mut from(&voice, 1, 0, [7; 8], 0, b"Lea\nsalut"));
    sh.chat_heard(&mut from(&voice, 1, 0, [7; 8], 0, b"Lea\nsalut")); // a copy
    sh.chat_heard(&mut from(&voice, 1, 1, [7; 8], 1, b"Lea\nsecond"));
    assert_eq!(shown(), ["Lea:salut", "Lea:second"]);

    let ours = from(&voice, 1, 2, sh.id, 5, b"Moi\nhey");
    let sent = [&[CHAT][..], &ours[9..]].concat(); // as send_chat keeps it
    (sh.chat.lock().unwrap().pending).push((sent, "hey".into(), Instant::now()));
    sh.chat_heard(&mut ours.clone());
    assert!(sh.chat.lock().unwrap().pending.is_empty());
    assert_eq!(shown()[2], "*Moi:hey");

    // Another call now: counted from 0; one we cannot read still counts.
    sh.chat_heard(&mut from(&random(), 2, 0, [8; 8], 0, b"X\nillisible"));
    sh.chat_heard(&mut from(&voice, 2, 1, [7; 8], 9, b"Lea\nre"));
    assert_eq!(shown().len(), 4);
    assert_eq!(shown()[3], "Lea:re");

    // A long chat comes by batches: the batch's last message asks for the next at once.
    let batch: Vec<bool> = (2..crate::CHAT_BATCH as u32)
        .map(|i| sh.chat_heard(&mut from(&voice, 2, i, [7; 8], 10 + i, b"Lea
x")))
        .collect();
    assert_eq!(batch.iter().filter(|&&b| b).count(), 1);
    assert!(batch.last().unwrap()); // the 32nd

    // The server says the history is in: once we have all its messages.
    let end = |epoch: u8, count: u32| [&[CHAT_SYNC][..], &[epoch; 4], &count.to_be_bytes()].concat();
    sh.chat_end(&end(2, 40));
    assert!(!sh.chat.lock().unwrap().synced, "8 still to come");
    sh.chat_end(&end(1, 32));
    assert!(!sh.chat.lock().unwrap().synced, "another call's");
    sh.chat_end(&end(2, 32));
    assert!(sh.chat.lock().unwrap().synced);
}

/// A volume set by name scales that player alone; a player whose name has not arrived yet, or
/// anyone else, plays as sent.
#[test]
fn volume_scales_one_player() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let sh = Shared::new(sock, addr, &random(), "Moi".into(), vec![], 0.01);
    sh.volumes.lock().unwrap().insert("Léa".into(), 0.5);
    let mut enc =
        opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay).unwrap();
    let tone: Vec<Vec<u8>> = (0..3)
        .map(|k| {
            let f: Vec<f32> = (0..FRAME)
                .map(|i| {
                    ((k * FRAME + i) as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin()
                        * 0.3
                })
                .collect();
            let mut out = [0; MAX_OPUS];
            let n = enc.encode_float(&f, &mut out).unwrap();
            out[..n].to_vec()
        })
        .collect();
    // The same sound from one player named `name`, alone in the call: how loud it plays.
    let played = |name: &str| {
        let id = [7; 8];
        sh.members.lock().unwrap().insert(
            id,
            Member {
                name: name.into(),
                ..Member::new(Instant::now())
            },
        );
        let mix = Speakers::default();
        let mut sp = Speaker::new().unwrap();
        for (seq, p) in tone.iter().enumerate() {
            sp.push(seq as u32, p);
        }
        mix.lock().unwrap().insert((id, Track::Voice), sp);
        let mut mono = [0.0; 3 * FRAME];
        sh.mix(&mix, &mut mono);
        mono.iter().map(|x| x * x).sum::<f32>().sqrt()
    };
    let (lea, bob, unnamed) = (played("Léa"), played("Bob"), played(""));
    assert!(bob > 1.0, "nothing played");
    assert!(
        (lea / bob - 0.5).abs() < 0.01,
        "Léa at {} of Bob",
        lea / bob
    );
    assert_eq!(unnamed, bob);
    assert_eq!(sh.others()[0].volume, 1.0); // the last one, unnamed
}

/// An output at 44.1 kHz gets exactly the samples it asks for, the voice at its pitch; at
/// 48 kHz they pass through unchanged.
#[test]
fn playback_follows_the_output_rate() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let sh = Shared::new(sock, addr, &random(), "Moi".into(), vec![], 0.01);
    let mut enc =
        opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::LowDelay).unwrap();
    // 200 ms of 1 kHz from one player.
    let mut heard = |rate: u32| {
        let mix = Speakers::default();
        let mut sp = Speaker::new().unwrap();
        for k in 0..20 {
            let f: Vec<f32> = (0..FRAME)
                .map(|i| ((k * FRAME + i) as f32 * std::f32::consts::TAU / 48.0).sin() * 0.5)
                .collect();
            let mut out = [0; MAX_OPUS];
            let n = enc.encode_float(&f, &mut out).unwrap();
            sp.push(k as u32, &out[..n]);
        }
        mix.lock().unwrap().insert(([1; 8], Track::Voice), sp);
        let mut play = Playback::new(rate);
        let mut got = vec![];
        for _ in 0..30 {
            play.top_up(&sh, &mix, 441); // the callback's size changes nothing
            got.extend(play.played.drain(..441));
        }
        got
    };
    let at_44 = heard(44_100);
    assert_eq!(at_44.len(), 30 * 441);
    // 1 kHz: 2 zero crossings per ms, over the 100 ms in the middle of the tone.
    let middle = &at_44[4410..8820];
    let crossings = middle
        .windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count();
    assert!(
        (195..=205).contains(&crossings),
        "{crossings} crossings in 100 ms"
    );
    let at_48 = heard(48_000);
    assert!(at_48.iter().any(|&x| x.abs() > 0.3), "silent at 48 kHz");
}

/// Played on a 16 kHz output, a 12 kHz sound would fold back to 4 kHz, right in the voice:
/// the low-pass removes it first, while the voice itself (1 kHz) goes through. Raising a 16 kHz
/// mic to 48 kHz leaves little above 8 kHz.
#[test]
fn rate_changes_add_no_hiss() {
    let tone = |f: f32| {
        (0..4800).map(move |i| (i as f32 * std::f32::consts::TAU * f / 48_000.0).sin() * 0.5)
    };
    let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
    let lowered = |f: f32| {
        let mut p = Playback::new(16_000);
        let Playback { lp, rs, played, .. } = &mut p;
        tone(f).for_each(|x| rs.push(lp.run(x), |y| played.push_back(y)));
        rms(&played.iter().skip(160).copied().collect::<Vec<_>>())
    };
    let (voice, high) = (lowered(1000.0), lowered(12_000.0));
    assert!(voice > 0.3, "voice cut: {voice}");
    assert!(
        high < voice / 10.0,
        "12 kHz folds back at {high} (voice {voice})"
    );

    // A 16 kHz mic: 3 kHz in, raised to 48 kHz; its echo at 13 kHz must stay faint.
    let (mut rs, mut lp) = (
        Resampler::new(16_000, 48_000),
        Lowpass::below(16_000),
    );
    let mut up = vec![];
    for i in 0..1600 {
        let x = (i as f32 * std::f32::consts::TAU * 3000.0 / 16_000.0).sin() * 0.5;
        rs.push(x, |y| up.push(lp.run(y)));
    }
    let at = |f: f32| {
        // Strength of frequency f in `up` (one DFT bin), after the filter settled.
        let x = &up[480..];
        let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
            let a = i as f32 * std::f32::consts::TAU * f / 48_000.0;
            (re + v * a.cos(), im + v * a.sin())
        });
        (re * re + im * im).sqrt() / x.len() as f32
    };
    assert!(
        at(13_000.0) < at(3000.0) / 30.0,
        "echo at 13 kHz: {} vs {}",
        at(13_000.0),
        at(3000.0)
    );
}

/// Join and leave sounds: none for who is already there when we join; one when someone comes
/// later, another when they hang up (at once, thanks to their last presence) or vanish; a player
/// who hung up does not come back with a late packet. The two sounds differ.
#[test]
fn join_and_leave_sounds() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let mut sh = Shared::new(sock, addr, &random(), "Moi".into(), vec![], 0.01);
    let queued = |sh: &Shared| sh.chimes.lock().unwrap().drain(..).collect::<Vec<f32>>();
    let presence = |flags: u8| [&[flags][..], b"Alice"].concat();

    sh.heard([1; 8], PRESENCE, &presence(0), None);
    assert!(
        queued(&sh).is_empty(),
        "sound for someone already in the call"
    );

    sh.started = Instant::now() - SETTLING * 2;
    sh.heard([2; 8], 0, &[0, 1, 0xF8], None); // voice first, name later: same
    let join = queued(&sh);
    assert!(!join.is_empty(), "no sound when Bob joins");
    sh.heard([2; 8], PRESENCE + 1, &presence(0), None);
    assert!(queued(&sh).is_empty(), "a second sound for the same player");

    sh.heard([2; 8], BYE_SEQ, &presence(LEAVING), None);
    let leave = queued(&sh);
    assert!(!leave.is_empty(), "no sound when Bob hangs up");
    assert_ne!(join, leave, "join and leave sound alike");
    assert_eq!(sh.others().len(), 1, "Bob still listed");
    assert!(
        sh.heard([2; 8], 1, &[0, 1, 0xF8], None).is_none(),
        "a late packet brought Bob back"
    );
    assert!(queued(&sh).is_empty());

    // Alice vanishes (no last presence): the leave sound once she times out.
    for m in sh.members.lock().unwrap().values_mut() {
        m.seen = Instant::now() - MEMBER_TIMEOUT;
    }
    sh.forget_departed();
    assert_eq!(queued(&sh), leave);
}

/// Two players named like us, or like each other, each get their own name (so their own volume
/// and camera tile), kept from one presence to the next. Each row tells the path, the other's
/// ping and the voice lost on the way.
#[test]
fn same_names_and_connection_quality() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let sh = Shared::new(sock, addr, &random(), "Léa".into(), vec![], 0.01);
    let presence = |name: &str| [&[0][..], name.as_bytes()].concat();
    let rows = || sh.others().into_iter().map(|p| (p.name.clone(), p.quality())).collect::<Vec<_>>();

    sh.heard([1; 8], PRESENCE, &presence("Léa"), Some(addr));
    sh.heard([2; 8], PRESENCE, &presence("Léa"), None);
    sh.heard([3; 8], PRESENCE, &presence("Tom"), None);
    sh.heard([1; 8], PRESENCE + 1, &presence("Léa"), Some(addr));
    sh.heard([3; 8], VIDEO, &[STATS, 0, 42], None);
    // Tom talks: one packet in ten never comes.
    for seq in (0..=100).filter(|s| s % 10 != 5) {
        sh.heard([3; 8], seq, &[0, 1, 0xF8], None);
        sh.heard([3; 8], seq, &[0, 1, 0xF8], Some(addr)); // the other path's copy: not counted twice
    }
    assert_eq!(
        rows(),
        [
            ("Léa (2)".into(), "direct".into()),
            ("Léa (3)".into(), "relais".into()),
            ("Tom".into(), "42 ms · direct · 10 % perdus".into()),
        ]
    );
    assert!(sh.others()[2].poor());
    assert!(!sh.others()[0].poor());
}

/// Answers, reactions (taken back when sent again), mentions and files, as the server orders
/// them; an older client's plain message still reads.
#[test]
fn chat_answers_reactions_and_mentions() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let voice = random();
    let sh = Shared::new(sock, addr, &voice, "Léa".into(), vec![], 0.01);
    let mut index = 0u32;
    let mut say = |id: [u8; 8], body: &str| {
        let mut pkt = vec![0; 9 + HEADER + body.len() + TAG];
        pkt[0] = CHAT;
        pkt[5..9].copy_from_slice(&index.to_be_bytes());
        pkt[9 + HEADER..][..body.len()].copy_from_slice(body.as_bytes());
        seal_voice(&cipher(&voice), id, index, &mut pkt[9..], body.len());
        sh.chat_heard(&mut pkt);
        index += 1;
    };
    let me = sh.id;
    say(me, "Léa\nsalut");
    say([2; 8], "\x1fr0\x1fTom\nyo"); // answers ours: names us
    say([2; 8], "\x1fe0.👍\x1fTom");
    say(me, "\x1fe0.👍\x1fLéa");
    say([3; 8], "\x1fe0.👍\x1fZoé");
    say([3; 8], "\x1fe0.👍\x1fZoé"); // sent again: taken back
    say([3; 8], "Zoé\n@léa tu viens ?");
    say([3; 8], "Zoé\n@Léanne non");
    let f = SharedFile::parse(&format!("{}.{}.5.photo.jpg", "01".repeat(8), "02".repeat(32))).unwrap();
    say([3; 8], &format!("\x1ff{}\x1fZoé\n📎 photo.jpg", f.meta()));
    let lines = sh.chat.lock().unwrap().lines.clone();
    assert_eq!(lines.len(), 5, "reactions are not lines");
    assert_eq!(lines[0].reactions, [Reaction { emoji: "👍".into(), names: vec!["Tom".into(), "Léa".into()], mine: true }]);
    assert_eq!(lines[1].reply, Some((0, "Léa".into(), "salut".into())));
    assert_eq!(lines.iter().map(|l| l.mention).collect::<Vec<_>>(), [false, true, true, false, false]);
    assert_eq!(lines[4].file.as_ref(), Some(&f));
    assert_eq!(lines[4].index, Some(8));
    assert!(sh.chat.lock().unwrap().version >= 9);
    assert!(mentions("Salut @TOUS !", "x") && !mentions("a@b.fr", "b"));
}

/// Only its author changes a message or takes it back; a file's line keeps its text.
#[test]
fn chat_edits_and_deletions() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let voice = random();
    let sh = Shared::new(sock, addr, &voice, "Léa".into(), vec![], 0.01);
    let mut index = 0u32;
    let mut say = |id: [u8; 8], body: &str| {
        let mut pkt = vec![0; 9 + HEADER + body.len() + TAG];
        pkt[0] = CHAT;
        pkt[5..9].copy_from_slice(&index.to_be_bytes());
        pkt[9 + HEADER..][..body.len()].copy_from_slice(body.as_bytes());
        seal_voice(&cipher(&voice), id, index, &mut pkt[9..], body.len());
        sh.chat_heard(&mut pkt);
        index += 1;
    };
    say([2; 8], "Tom
salut"); // 0
    say([3; 8], "Zoé
yo"); // 1
    say([3; 8], "e1.👍Zoé");
    say([2; 8], "m0Tom
salut @léa"); // his own: changed, and now it names us
    say([3; 8], "m0Zoé
piraté"); // not hers: nothing
    say([2; 8], "d1Tom"); // not his: nothing
    say([3; 8], "d1Zoé"); // hers: gone, its reaction with it
    let lines = sh.chat.lock().unwrap().lines.clone();
    assert_eq!(lines.len(), 2, "changes are not lines");
    assert_eq!((lines[0].text.as_str(), lines[0].edited, lines[0].mention), ("salut @léa", true, true));
    assert_eq!((lines[1].text.as_str(), lines[1].deleted), ("", true));
    assert!(lines[1].reactions.is_empty());
}

/// Anyone pins or unpins; only a link's author attaches its preview. Someone writing shows until
/// their message comes. Each keepalive adds a sample to everyone's history.
#[test]
fn pins_previews_typing_and_history() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let voice = random();
    let sh = Shared::new(sock, addr, &voice, "Léa".into(), vec![], 0.01);
    sh.heard([2; 8], PRESENCE, b"\x00Tom", None);
    let mut index = 0u32;
    let mut say = |id: [u8; 8], body: &str| {
        let mut pkt = vec![0; 9 + HEADER + body.len() + TAG];
        pkt[0] = CHAT;
        pkt[5..9].copy_from_slice(&index.to_be_bytes());
        pkt[9 + HEADER..][..body.len()].copy_from_slice(body.as_bytes());
        seal_voice(&cipher(&voice), id, index, &mut pkt[9..], body.len());
        sh.chat_heard(&mut pkt);
        index += 1;
    };
    sh.heard([2; 8], VIDEO | 3, &[TYPING], None);
    let typers = |sh: &Shared| {
        let m = sh.members.lock().unwrap();
        m.values().filter(|m| m.typing.is_some()).count()
    };
    assert_eq!(typers(&sh), 1);
    say([2; 8], "Tom\nhttps://jeu.fr"); // 0: no longer writing
    assert_eq!(typers(&sh), 0);
    say([3; 8], "\x1fp0.1\x1fZoé");
    say([2; 8], "\x1fp0.1\x1fTom"); // pinned by two at once: still pinned
    let f = SharedFile::parse(&format!("{}.{}.5.img.png", "01".repeat(8), "02".repeat(32))).unwrap();
    say([3; 8], &format!("\x1fk0\x1eFaux\x1e\x1e\x1e\x1fZoé")); // not hers: nothing
    say([2; 8], &format!("\x1fk0\x1eLe jeu\x1eUn jeu.\x1ejeu.fr\x1e{}\x1fTom", f.meta()));
    let lines = sh.chat.lock().unwrap().lines.clone();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].pinned);
    let link = lines[0].link.clone().unwrap();
    assert_eq!((link.title.as_str(), link.site.as_str(), link.image), ("Le jeu", "jeu.fr", Some(f)));
    say([2; 8], "\x1fp0.0\x1fTom");
    assert!(!sh.chat.lock().unwrap().lines[0].pinned, "unpinned");
    sh.sample_history();
    sh.sample_history();
    let m = sh.members.lock().unwrap();
    assert_eq!(m.values().next().unwrap().history.len(), 2);
    assert_eq!(sh.history.lock().unwrap().len(), 2);
}

/// A paused video goes to the server as its sender's id and stream; their packets of it are
/// dropped if they still come, and they are no longer asked to send straight.
#[test]
fn paused_videos_are_skipped() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    server.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let sh = Shared::new(sock, server.local_addr().unwrap(), &random(), "Léa".into(), vec![], 0.01);
    sh.heard([9; 8], PRESENCE, b"\x00Tom", None);
    sh.paused.lock().unwrap().push(("Tom".into(), CAMERA_STREAM));
    sh.send_skip(&sh.sock);
    let mut buf = [0; 64];
    let (n, _) = server.recv_from(&mut buf).unwrap();
    assert_eq!(&buf[..n], &[&[SKIP][..], &[9; 8], &[CAMERA_STREAM]].concat()[..]);
    assert!(sh.heard([9; 8], VIDEO | 1 << STREAM_SHIFT, &[0, 1, 2], None).is_none());
    assert!(!sh.takes("Tom", CAMERA_STREAM) && sh.takes("Tom", SCREEN_STREAM));
    assert!(!sh.takes("Tom", SCREEN_LOW_STREAM), "the light screen only when asked");
    assert_eq!(payload_stream(&[SCREEN_AUDIO, 0]), SCREEN_SOUND_STREAM);
    assert_eq!(payload_stream(&[5, 0]), SCREEN_LOW_STREAM);
    assert_eq!(payload_stream(&[STATS, 0, 1]), 0);
}

/// Voice arriving every 10 ms has no jitter; 10 ms off every other packet, about 10.
#[test]
fn jitter_follows_uneven_arrivals() {
    let t0 = Instant::now();
    let mut even = Jitter::default();
    let mut uneven = Jitter::default();
    for seq in 0..200u32 {
        even.count(seq, t0 + Duration::from_millis(10 * seq as u64), false);
        let off = if seq % 2 == 1 { 10 } else { 0 };
        uneven.count(seq, t0 + Duration::from_millis(10 * seq as u64 + off), false);
    }
    assert_eq!(even.ms(), Some(0));
    assert!(uneven.ms().is_some_and(|j| (8..=10).contains(&j)), "{:?}", uneven.ms());
    // 2 s of silence, then a sentence: numbers go on (nothing sent meanwhile), no jitter.
    let t1 = t0 + Duration::from_millis(2000 + 10 * 200);
    for (i, seq) in (200..260u32).enumerate() {
        even.count(seq, t1 + Duration::from_millis(10 * i as u64), i == 0);
    }
    assert_eq!(even.ms(), Some(0));
    assert!(first_of_sentence(&[0, 3, 1, 2, 3]));
    assert!(!first_of_sentence(&[0, 3, 1, 2, 3, 9, 9]));
}

/// The server restarted (a new chat, numbered from 0 again): a reaction we had put on the old
/// message 0 does not count as taking back the new message 0's.
#[test]
fn reactions_start_over_with_the_chat() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let voice = random();
    let sh = Shared::new(sock, addr, &voice, "Léa".into(), vec![], 0.01);
    let say = |epoch: u8, index: u32, seq: u32, body: &str| {
        let mut pkt = vec![0; 9 + HEADER + body.len() + TAG];
        pkt[0] = CHAT;
        pkt[1..5].fill(epoch);
        pkt[5..9].copy_from_slice(&index.to_be_bytes());
        pkt[9 + HEADER..][..body.len()].copy_from_slice(body.as_bytes());
        seal_voice(&cipher(&voice), sh.id, seq, &mut pkt[9..], body.len());
        sh.chat_heard(&mut pkt);
    };
    say(1, 0, 0, "Léa\nsalut");
    say(1, 1, 1, "\x1fe0.👍\x1fLéa");
    say(2, 0, 2, "Léa\nre");
    say(2, 1, 3, "\x1fe0.👍\x1fLéa");
    let lines = sh.chat.lock().unwrap().lines.clone();
    assert_eq!(lines.last().unwrap().reactions.len(), 1, "the new message's reaction shows");
}

/// In a call of two, what goes through the server goes straight once the other asks for it
/// (their path from us is good) and their packets reach us straight; back to the server when the
/// direct path loses more than the server's.
#[test]
fn video_goes_straight_while_the_direct_path_is_good() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let server = sock.local_addr().unwrap();
    let peer: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let sh = Shared::new(sock, server, &random(), "Léa".into(), vec![peer], 0.01);
    let presence = |flags: u8| [&[flags][..], b"Tom"].concat();
    sh.heard([2; 8], PRESENCE, &presence(0), None);
    assert_eq!(sh.straight(), None, "nothing straight from Tom yet");
    assert!(!sh.want_direct());
    sh.heard([2; 8], PRESENCE + 1, &presence(DIRECT), Some(peer));
    assert_eq!(sh.straight(), Some(peer));
    assert!(sh.want_direct(), "direct before any measure");
    // Tom talks: the direct path loses one packet in five, the server's none.
    for seq in 0..PATH_WINDOW {
        if seq % 5 != 0 {
            sh.heard([2; 8], seq, &[0, 1, 0xF8], Some(peer));
        }
        sh.heard([2; 8], seq, &[0, 1, 0xF8], None);
    }
    assert!(!sh.want_direct(), "the server's path is better");
    // Better again: direct asked for again.
    for seq in PATH_WINDOW..3 * PATH_WINDOW {
        sh.heard([2; 8], seq, &[0, 1, 0xF8], Some(peer));
        sh.heard([2; 8], seq, &[0, 1, 0xF8], None);
    }
    assert!(sh.want_direct());
    // A third player: everything through the server again.
    sh.peers.lock().unwrap().push("127.0.0.1:10".parse().unwrap());
    sh.heard([3; 8], PRESENCE, &presence(DIRECT), None);
    assert_eq!(sh.straight(), None);
    assert!(!sh.want_direct());
}

/// The sounds reach the speakers, mixed with the voices.
#[test]
fn chimes_are_played() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let sh = Shared::new(sock, addr, &random(), "Moi".into(), vec![], 0.01);
    sh.chime(true);
    let mut play = Playback::new(RATE);
    play.top_up(&sh, &Speakers::default(), 4800);
    assert!(play.played.iter().any(|x| x.abs() > 0.1), "silent");
    assert!(play.played.iter().all(|x| x.abs() <= 1.0));
}

/// Only a dead stream may trigger a device switch: notices that the stream survives must not,
/// or `recover` rebuilds it over and over (Android reports RealtimeDenied at every start).
#[test]
fn only_dead_streams_count_as_failures() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let sh = Arc::new(Shared::new(
        sock,
        addr,
        &random(),
        "Moi".into(),
        vec![],
        0.01,
    ));
    let mut mic = audio_error(0, sh.clone());
    for kind in [
        ErrorKind::DeviceChanged,
        ErrorKind::RealtimeDenied,
        ErrorKind::Xrun,
    ] {
        mic(kind.into());
    }
    assert_eq!(sh.glitches.load(Relaxed), 1);
    assert!(sh.failed.iter().all(|f| f.lock().unwrap().is_none()));
    mic(ErrorKind::DeviceNotAvailable.into());
    assert!(sh.failed[0].lock().unwrap().is_some());
    assert!(sh.failed[1].lock().unwrap().is_none());
}

#[test]
fn resampler_outputs_48k() {
    for rate in [16_000, 44_100, 48_000] {
        let mut rs = Resampler::new(rate, RATE);
        let mut n = 0;
        (0..rate).for_each(|_| rs.push(1.0, |_| n += 1));
        assert!((n - RATE as i32).abs() <= 2, "{rate} Hz -> {n}");
    }
}
