//! Shared files: sent to the server in chunks, sealed with a key of their own that goes in the
//! chat (see FILE_NEW); fetched from it the same way. The server keeps them while the call lasts.
//!
//! Both ways the rate follows the delay (like LEDBAT): more chunks in flight while the round trip
//! stays near its lowest, fewer as soon as a queue builds up, so a 1 GB file never delays the voice.

use super::Shared;
use crate::store::{chunks, read_at, sealed_len, write_at};
use crate::*;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::AeadInOut};
use std::{
    collections::BTreeMap,
    fs::File,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

/// A file shared in the chat, as its message tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct SharedFile {
    pub id: [u8; 8],
    pub size: u64,
    /// Safe to save under (see `safe_name`).
    pub name: String,
    key: Key,
}

impl SharedFile {
    /// In the chat message: "id.key.size.name", hex for the first two.
    pub(super) fn meta(&self) -> String {
        format!("{}.{}.{}.{}", hex(&self.id), hex(&self.key), self.size, self.name)
    }

    pub(super) fn parse(meta: &str) -> Option<SharedFile> {
        let mut parts = meta.splitn(4, '.');
        let id = unhex(parts.next()?)?;
        let key = unhex(parts.next()?)?;
        let size = parts.next()?.parse().ok().filter(|&s| s <= FILE_MAX)?;
        let name = safe_name(parts.next()?);
        Some(SharedFile { id, size, name, key })
    }
}

/// A file going to or coming from the server, as the app shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Transfer {
    pub id: [u8; 8],
    pub name: String,
    /// Ours, being sent; else being fetched.
    pub up: bool,
    pub done: u64,
    pub size: u64,
    /// None while it goes on; then Ok, or why it stopped.
    pub end: Option<Result<(), String>>,
    /// Where it is on this device: the file sent, or where the one fetched is written.
    pub path: Option<PathBuf>,
}

/// A transfer and the server's answers for its thread.
pub(super) type Transfers = std::collections::HashMap<[u8; 8], (Transfer, mpsc::Sender<Vec<u8>>)>;

/// How often chunks in flight are looked through for late ones.
const CHECK_EVERY: Duration = Duration::from_millis(10);
/// Files sent or fetched in a row with no answer for this long: the server is gone.
const GIVE_UP: Duration = Duration::from_secs(20);

/// A file name that is safe to save under on any system: no folder (a "../../.bashrc" from
/// someone else stays in the folder chosen), no character Windows refuses, not hidden.
pub fn safe_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let name: String = (base.chars())
        .filter(|c| !c.is_control())
        .map(|c| if r#":*?"<>|"#.contains(c) { '_' } else { c })
        .take(100)
        .collect();
    let name = name.trim().trim_start_matches('.').trim_end_matches(['.', ' ']);
    if name.is_empty() { "fichier".into() } else { name.into() }
}

/// Chunk `index` of a file, sealed with the file's key: the index is the nonce, never reused
/// with that key (a new key per file).
fn cipher_for(key: &Key) -> ChaCha20Poly1305 {
    ChaCha20Poly1305::new_from_slice(key).unwrap()
}

fn nonce(index: u32) -> Nonce {
    let mut n = [0; 12];
    n[8..].copy_from_slice(&index.to_be_bytes());
    Nonce::from(n)
}

/// How many chunks may be in flight, from the round trips of those answered.
struct Window {
    size: f64,
    /// Doubling every round trip until a queue shows.
    starting: bool,
    lowest: Duration,
    smooth: Duration,
    last_cut: Instant,
}

/// Queueing delay aimed at: the voice waits this much at most behind a file.
const TARGET: Duration = Duration::from_millis(25);

impl Window {
    fn new() -> Window {
        Window {
            size: 8.0,
            starting: true,
            lowest: Duration::MAX,
            smooth: Duration::from_millis(100),
            last_cut: Instant::now(),
        }
    }

    fn room(&self, in_flight: usize) -> usize {
        (self.size as usize).saturating_sub(in_flight)
    }

    /// A chunk answered after `rtt` (sent once).
    fn answered(&mut self, rtt: Duration) {
        self.lowest = self.lowest.min(rtt);
        self.smooth = (self.smooth * 7 + rtt) / 8;
        let queue = (rtt - self.lowest).as_secs_f64();
        let target = TARGET.as_secs_f64();
        if self.starting && queue < target / 2.0 {
            self.size += 1.0;
        } else {
            self.starting = false;
            // +1 a round trip with no queue, down as fast once it goes past the target.
            self.size += ((target - queue) / target).clamp(-1.0, 1.0) / self.size;
        }
        self.size = self.size.clamp(2.0, 4096.0);
    }

    /// Chunks went unanswered: halved, once a round trip.
    fn lost(&mut self) {
        self.starting = false;
        if self.last_cut.elapsed() > self.smooth {
            self.size = (self.size / 2.0).max(2.0);
            self.last_cut = Instant::now();
        }
    }

    /// Unanswered after this long: sent again.
    fn timeout(&self) -> Duration {
        (self.smooth * 3).clamp(Duration::from_millis(150), Duration::from_secs(2))
    }
}

impl Shared {
    /// An answer from the server about a file: to its transfer's thread.
    pub(super) fn file_heard(&self, pkt: &[u8]) {
        let Some(id) = pkt.get(1..9).and_then(|i| <[u8; 8]>::try_from(i).ok()) else { return };
        if let Some((_, tx)) = self.files.lock().unwrap().get(&id) {
            let _ = tx.send(pkt.to_vec());
        }
    }

    fn file_progress(&self, id: [u8; 8], done: u64) {
        if let Some((t, _)) = self.files.lock().unwrap().get_mut(&id) {
            t.done = done;
        }
    }

    /// Ends a transfer, unless it ended already (cancelled).
    fn file_end(&self, id: [u8; 8], end: Result<(), String>) {
        if let Some((t, _)) = self.files.lock().unwrap().get_mut(&id) {
            t.end.get_or_insert(end);
        }
    }

    /// Hung up, or the transfer cancelled.
    fn file_stopped(&self, id: [u8; 8]) -> bool {
        self.stop.load(std::sync::atomic::Ordering::Relaxed)
            || self.files.lock().unwrap().get(&id).is_none_or(|(t, _)| t.end.is_some())
    }

    fn start_transfer(&self, t: Transfer) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel();
        self.files.lock().unwrap().insert(t.id, (t, tx));
        rx
    }
}

impl Session {
    /// Shares `file` in the chat under `name`: sent to the server, then announced. Progress in
    /// `transfers`. Err if it is too big.
    pub fn send_file(&self, file: File, name: &str, path: Option<PathBuf>) -> Result<(), String> {
        self.share(file, name, path, |sh, f| {
            sh.send_body(Some(&format!("f{}", f.meta())), &format!("📎 {}", f.name));
        })
    }

    /// Sends `file` to the server like `send_file`, then runs `then` with it once there (instead
    /// of sharing it in the chat).
    pub(super) fn share(
        &self,
        file: File,
        name: &str,
        path: Option<PathBuf>,
        then: impl FnOnce(&Shared, SharedFile) + Send + 'static,
    ) -> Result<(), String> {
        let meta = file.metadata().map_err(|e| e.to_string())?;
        // A pipe (Android gives one for a file only in the cloud) has no size: it would go empty.
        if !meta.is_file() {
            return Err("Fichier introuvable sur l'appareil : télécharge-le d'abord.".into());
        }
        let size = meta.len();
        if size > FILE_MAX {
            return Err("Fichier trop gros : 1 Go au plus.".into());
        }
        let f = SharedFile { id: random(), size, name: safe_name(name), key: random() };
        let sh = self.shared.clone();
        let rx = sh.start_transfer(Transfer {
            id: f.id,
            name: f.name.clone(),
            up: true,
            done: 0,
            size,
            end: None,
            path,
        });
        std::thread::spawn(move || {
            let end = upload(&sh, &file, &f, &rx);
            let id = f.id;
            if end.is_ok() {
                then(&sh, f);
            }
            sh.file_end(id, end);
        });
        Ok(())
    }

    /// Fetches a file shared in the chat into `dest` (`path`: where that is, to open it later).
    pub fn fetch(&self, f: &SharedFile, dest: File, path: Option<PathBuf>) {
        let sh = self.shared.clone();
        // Already coming: a second download would take its place and both would fail.
        if sh.files.lock().unwrap().get(&f.id).is_some_and(|(t, _)| t.end.is_none()) {
            return;
        }
        let rx = sh.start_transfer(Transfer {
            id: f.id,
            name: f.name.clone(),
            up: false,
            done: 0,
            size: f.size,
            end: None,
            path: path.clone(),
        });
        let f = f.clone();
        std::thread::spawn(move || {
            let end = download(&sh, &dest, &f, &rx);
            // Stopped halfway: no file of the right size full of zeros left behind.
            if let (Err(_), Some(p)) = (&end, &path) {
                drop(dest);
                let _ = std::fs::remove_file(p);
            }
            sh.file_end(f.id, end);
        });
    }

    /// Stops a transfer: it ends as "Annulé".
    pub fn cancel(&self, id: [u8; 8]) {
        self.shared.file_end(id, Err("Annulé".into()));
    }

    /// Files sent and fetched during the call, in no order.
    pub fn transfers(&self) -> Vec<Transfer> {
        (self.shared.files.lock().unwrap().values()).map(|(t, _)| t.clone()).collect()
    }
}

/// The server keeps room for it, then each chunk is sent until it is answered.
fn upload(sh: &Shared, file: &File, f: &SharedFile, rx: &mpsc::Receiver<Vec<u8>>) -> Result<(), String> {
    let new = [&[FILE_NEW][..], &f.id, &f.size.to_be_bytes()].concat();
    let asked = Instant::now();
    let status = loop {
        if sh.file_stopped(f.id) || asked.elapsed() > Duration::from_secs(10) {
            return Err("Le serveur ne répond pas (pas à jour ?)".into());
        }
        let _ = sh.sock.send_to(&new, sh.server);
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(p) if p.len() == 10 && p[0] == FILE_NEW => break p[9],
            _ => continue,
        }
    };
    match status {
        FILE_OK => {}
        FILE_TOO_BIG => return Err("Fichier trop gros : 1 Go au plus.".into()),
        _ => return Err("Plus de place sur le serveur pour ce fichier.".into()),
    }
    let cipher = cipher_for(&f.key);
    let total = chunks(f.size);
    let send = |i: u32| -> Result<(), String> {
        let mut pkt = [0; 13 + CHUNK + TAG];
        pkt[0] = FILE_PUT;
        pkt[1..9].copy_from_slice(&f.id);
        pkt[9..13].copy_from_slice(&i.to_be_bytes());
        let n = sealed_len(f.size, i) - TAG;
        let (data, tag) = pkt[13..].split_at_mut(n);
        read_at(file, data, i as u64 * CHUNK as u64).map_err(|e| format!("Lecture impossible : {e}"))?;
        let t = cipher.encrypt_inout_detached(&nonce(i), &[], data.into()).unwrap();
        tag[..TAG].copy_from_slice(&t);
        let _ = sh.sock.send_to(&pkt[..13 + n + TAG], sh.server);
        sh.up.add(13 + n + TAG);
        Ok(())
    };
    let (mut window, mut next, mut left) = (Window::new(), 0u32, total);
    // Sent and not answered yet: when, and whether it was sent again (no round trip measure then).
    let mut flight: BTreeMap<u32, (Instant, bool)> = BTreeMap::new();
    let (mut heard, mut checked) = (Instant::now(), Instant::now());
    let mut done = 0u64;
    while left > 0 {
        if sh.file_stopped(f.id) {
            return Err("Annulé".into());
        }
        if heard.elapsed() > GIVE_UP {
            return Err("Le serveur ne répond plus.".into());
        }
        for _ in 0..window.room(flight.len()) {
            if next == total {
                break;
            }
            send(next)?;
            flight.insert(next, (Instant::now(), false));
            next += 1;
        }
        // The late ones, looked for every 10 ms only: going through thousands in flight at
        // every answer capped the rate near 10 MB/s, a core busy.
        if checked.elapsed() >= CHECK_EVERY {
            checked = Instant::now();
            let late = window.timeout();
            let mut lost = false;
            for (&i, (at, again)) in flight.iter_mut().filter(|(_, (at, _))| at.elapsed() > late) {
                send(i)?;
                (*at, *again, lost) = (Instant::now(), true, true);
            }
            if lost {
                window.lost();
            }
        }
        let Ok(first) = rx.recv_timeout(Duration::from_millis(5)) else { continue };
        // Every answer waiting, before sending more.
        for p in std::iter::once(first).chain(rx.try_iter()) {
            if p.len() != 13 || p[0] != FILE_PUT {
                continue;
            }
            let i = u32::from_be_bytes(p[9..13].try_into().unwrap());
            if let Some((at, again)) = flight.remove(&i) {
                if !again {
                    window.answered(at.elapsed());
                }
                left -= 1;
                done += (sealed_len(f.size, i) - TAG) as u64;
                heard = Instant::now();
            }
        }
        sh.file_progress(f.id, done);
    }
    Ok(())
}

/// Asks the server for runs of chunks, asks again for those that do not come.
fn download(sh: &Shared, dest: &File, f: &SharedFile, rx: &mpsc::Receiver<Vec<u8>>) -> Result<(), String> {
    let cipher = cipher_for(&f.key);
    let total = chunks(f.size);
    dest.set_len(f.size).map_err(|e| format!("Écriture impossible : {e}"))?;
    let ask = |from: u32, count: u32| {
        let pkt = [&[FILE_GET][..], &f.id, &from.to_be_bytes(), &[count as u8]].concat();
        let _ = sh.sock.send_to(&pkt, sh.server);
    };
    // Runs of chunks next to each other, in one request each.
    let ask_all = |list: &[u32]| {
        let mut i = 0;
        while i < list.len() {
            let mut n = 1;
            while i + n < list.len() && list[i + n] == list[i] + n as u32 && n < store::GET_MAX as usize {
                n += 1;
            }
            ask(list[i], n as u32);
            i += n;
        }
    };
    let (mut window, mut next) = (Window::new(), 0u32);
    let mut flight: BTreeMap<u32, (Instant, bool)> = BTreeMap::new();
    let mut got = vec![false; total as usize];
    let (mut left, mut done, mut heard, mut checked) = (total, 0u64, Instant::now(), Instant::now());
    while left > 0 {
        if sh.file_stopped(f.id) {
            return Err("Annulé".into());
        }
        if heard.elapsed() > GIVE_UP {
            return Err("Le serveur ne répond plus.".into());
        }
        let new: Vec<u32> = (next..total).take(window.room(flight.len())).collect();
        next += new.len() as u32;
        let now = Instant::now();
        flight.extend(new.iter().map(|&i| (i, (now, false))));
        ask_all(&new);
        if checked.elapsed() >= CHECK_EVERY {
            checked = now;
            let late = window.timeout();
            let again: Vec<u32> = (flight.iter()).filter(|(_, (at, _))| at.elapsed() > late).map(|(&i, _)| i).collect();
            if !again.is_empty() {
                window.lost();
                for i in &again {
                    flight.insert(*i, (now, true));
                }
                ask_all(&again);
            }
        }
        let Ok(first) = rx.recv_timeout(Duration::from_millis(5)) else { continue };
        for mut p in std::iter::once(first).chain(rx.try_iter()) {
            if p[0] != FILE_GET {
                continue;
            }
            if p.len() == 9 {
                return Err("Le fichier n'est plus sur le serveur.".into());
            }
            let Some(i) = p.get(9..13).map(|b| u32::from_be_bytes(b.try_into().unwrap())) else { continue };
            if i >= total || got[i as usize] || p.len() != 13 + sealed_len(f.size, i) {
                continue;
            }
            let (data, tag) = p[13..].split_at_mut(sealed_len(f.size, i) - TAG);
            let tag = <&[u8; TAG]>::try_from(&*tag).unwrap();
            if cipher.decrypt_inout_detached(&nonce(i), &[], data.into(), tag.into()).is_err() {
                continue; // asked again once late
            }
            write_at(dest, data, i as u64 * CHUNK as u64).map_err(|e| format!("Écriture impossible : {e}"))?;
            got[i as usize] = true;
            if let Some((at, again)) = flight.remove(&i)
                && !again
            {
                window.answered(at.elapsed());
            }
            left -= 1;
            done += data.len() as u64;
            heard = Instant::now();
        }
        sh.file_progress(f.id, done);
    }
    Ok(())
}

#[test]
fn file_names_are_made_safe() {
    assert_eq!(safe_name("../../.bashrc"), "bashrc");
    assert_eq!(safe_name(r"C:\Users\x\photo.jpg"), "photo.jpg");
    assert_eq!(safe_name("a:b*c?.txt"), "a_b_c_.txt");
    assert_eq!(safe_name("..."), "fichier");
    assert_eq!(safe_name("con. "), "con");
    let f = SharedFile { id: [1; 8], size: 5, name: "a.b.txt".into(), key: [2; 32] };
    assert_eq!(SharedFile::parse(&f.meta()), Some(f));
    assert_eq!(SharedFile::parse("01.02.3.x"), None);
}

/// A file goes up to a real server in chunks and comes back intact to another player; once the
/// call empties, it is gone.
#[test]
fn files_go_through_the_server() {
    use std::sync::Arc;
    let (auth, voice) = derive(&random());
    let srv = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = srv.local_addr().unwrap();
    let dir = std::env::temp_dir().join(format!("sight-files-test-{}", std::process::id()));
    let d = dir.clone();
    std::thread::spawn(move || serve(srv, auth, Duration::ZERO, &d, |_, _, _| ()));
    let player = |name: &str| {
        let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        join(&sock, addr, &auth, name, Duration::from_secs(2)).unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let sh = Arc::new(Shared::new(sock.try_clone().unwrap(), addr, &voice, name.into(), vec![], 0.01));
        let rx = sh.clone();
        std::thread::spawn(move || super::receive(sock, &rx, &auth, &Default::default()));
        sh
    };
    let (a, b) = (player("Léa"), player("Tom"));
    let data: Vec<u8> = (0..CHUNK * 300 + 77).map(|i| (i * 31 % 251) as u8).collect();
    let src = std::env::temp_dir().join(format!("sight-src-{}", std::process::id()));
    std::fs::write(&src, &data).unwrap();
    let f = SharedFile { id: random(), size: data.len() as u64, name: "x.bin".into(), key: random() };
    let rx = a.start_transfer(Transfer { id: f.id, name: f.name.clone(), up: true, done: 0, size: f.size, end: None, path: None });
    upload(&a, &File::open(&src).unwrap(), &f, &rx).unwrap();
    let out = std::env::temp_dir().join(format!("sight-dst-{}", std::process::id()));
    let dest = File::options().read(true).write(true).create(true).truncate(true).open(&out).unwrap();
    let rx = b.start_transfer(Transfer { id: f.id, name: f.name.clone(), up: false, done: 0, size: f.size, end: None, path: None });
    download(&b, &dest, &f, &rx).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), data);
    // Not a file (a pipe, as Android gives for one in the cloud): refused, not sent empty.
    #[cfg(unix)]
    {
        let (reader, _writer) = std::io::pipe().unwrap();
        let pipe = File::from(std::os::fd::OwnedFd::from(reader));
        let s = Session {
            shared: a.clone(),
            speakers: Default::default(),
            input: None,
            output: None,
            devices: [None, None],
            next_try: [Instant::now(); 2],
        };
        assert!(s.send_file(pipe, "x", None).is_err());
    }
    // Cancelled: it stops.
    b.files.lock().unwrap().clear();
    let rx = b.start_transfer(Transfer { id: f.id, name: f.name.clone(), up: false, done: 0, size: f.size, end: None, path: None });
    b.file_end(f.id, Err("Annulé".into()));
    assert_eq!(download(&b, &dest, &f, &rx), Err("Annulé".into()));
    let _ = (std::fs::remove_file(src), std::fs::remove_file(out), std::fs::remove_dir_all(dir));
    a.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    b.stop.store(true, std::sync::atomic::Ordering::Relaxed);
}
