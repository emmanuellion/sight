//! La vidéo dans l'appel : envoi au serveur (qui la redistribue), réception sur son propre fil.
//! Paquets chiffrés comme la voix, numéros de séquence avec le bit VIDEO.

use super::*;
use crate::video::{
    Assembled, Assembler, Encoder, Kind, Payload, Picture, Preview, Quality, key_request, parse,
};
use std::sync::mpsc;

/// A stream with no new image for this long is gone (the sender stopped, or left).
const STALE: Duration = Duration::from_secs(3);

/// A stream we receive: who sends it, and which of their videos.
type Stream = ([u8; 8], Kind);
/// Video payloads, with their sender, from the receive thread to the video thread.
type Inbox = mpsc::SyncSender<([u8; 8], Vec<u8>)>;
/// Pieces waiting for the decoder (a 1080p keyframe is about 100): beyond, the decoder is too
/// slow for what comes in, and new pieces are dropped. The lost image then asks for a keyframe.
const INBOX: usize = 256;

/// Video bits of `Shared`.
#[derive(Default)]
pub(super) struct VideoState {
    /// Someone asked for a complete image of our camera [0] / screen [1].
    key_wanted: [AtomicBool; 2],
    /// Latest image of each stream we receive, and when it came.
    pictures: Mutex<HashMap<Stream, (Arc<Picture>, Instant)>>,
    /// Video payloads from the receive thread to the video thread.
    inbox: Mutex<Option<Inbox>>,
}

impl VideoState {
    /// From the receive thread: handed over at once, the voice never waits for a decode.
    pub(super) fn deliver(&self, id: [u8; 8], payload: &[u8]) {
        if let Some(tx) = &*self.inbox.lock().unwrap() {
            let _ = tx.try_send((id, payload.to_vec()));
        }
    }
}

/// Starts the video thread of a call: puts images back together, decodes them, asks senders
/// for complete images after a loss, answers such requests aimed at us.
pub(super) fn spawn(sh: &Arc<Shared>) {
    let (tx, rx) = mpsc::sync_channel(INBOX);
    *sh.video.inbox.lock().unwrap() = Some(tx);
    let sh = sh.clone();
    std::thread::spawn(move || receive_video(rx, &sh));
}

fn receive_video(rx: mpsc::Receiver<([u8; 8], Vec<u8>)>, sh: &Shared) {
    // Each stream we receive, and when its last piece came.
    let mut streams: HashMap<Stream, (Assembler, Instant)> = HashMap::new();
    let mut pruned = Instant::now();
    while !sh.stop.load(Relaxed) {
        if let Ok((id, p)) = rx.recv_timeout(Duration::from_millis(500)) {
            match parse(&p) {
                Some(Payload::KeyRequest(to, kind)) if to == sh.id => {
                    sh.video.key_wanted[kind as usize].store(true, Relaxed);
                }
                Some(Payload::Fragment(kind, p)) => {
                    let (asm, last) = match streams.entry((id, kind)) {
                        Entry::Occupied(e) => e.into_mut(),
                        Entry::Vacant(e) => match Assembler::new() {
                            Ok(a) => e.insert((a, Instant::now())),
                            Err(_) => continue,
                        },
                    };
                    *last = Instant::now();
                    match asm.push(p) {
                        Assembled::Picture(pic) => {
                            let now = Instant::now();
                            (sh.video.pictures.lock().unwrap())
                                .insert((id, kind), (Arc::new(pic), now));
                        }
                        Assembled::NeedKey => sh.send_relayed(&key_request(id, kind)),
                        Assembled::Nothing => {}
                    }
                }
                _ => {}
            }
        }
        if pruned.elapsed() > Duration::from_secs(1) {
            pruned = Instant::now();
            (sh.video.pictures.lock().unwrap()).retain(|_, (_, at)| at.elapsed() < STALE);
            streams.retain(|_, (_, last)| last.elapsed() < STALE); // and its decoder's memory
        }
    }
}

/// One video we send. Feed it the captured images; dropping it stops the video.
pub struct VideoOut {
    sh: Arc<Shared>,
    kind: Kind,
    encoder: Encoder,
    /// What we send, for our own tile: refreshed up to 30 times a second.
    preview: Preview,
    previewed: Instant,
}

impl VideoOut {
    /// One captured image, RGBA `width`×`height` (any size: it is scaled to the quality).
    /// Skipped when it comes early for the frame rate. Call it from the capture thread.
    pub fn push(&mut self, rgba: &[u8], width: u32, height: u32) {
        if self.sh.video.key_wanted[self.kind as usize].swap(false, Relaxed) {
            self.encoder.want_keyframe();
        }
        let sh = &*self.sh;
        let sent = (self.encoder).push(rgba, width, height, |p| sh.send_relayed(p));
        if sent && self.previewed.elapsed() >= Duration::from_millis(30) {
            self.previewed = Instant::now();
            *self.preview.lock().unwrap() = Some(Arc::new(self.encoder.last_sent()));
        }
    }

    /// Our own picture as sent, to show in our tile; keep it, the VideoOut goes to its thread.
    /// See `Encoder::due`.
    pub fn due(&self) -> bool {
        self.encoder.due()
    }

    pub fn preview(&self) -> Preview {
        self.preview.clone()
    }
}

/// An image to show: whose, which video, the latest picture.
pub struct Video {
    pub name: String,
    pub kind: Kind,
    pub picture: Arc<Picture>,
}

/// The videos we receive, readable from anywhere (the video window) while the call lasts.
#[derive(Clone)]
pub struct VideoFeed(Arc<Shared>);

impl VideoFeed {
    /// By player name, then camera before screen. A picture is a new `Arc` for each image:
    /// compare with `Arc::ptr_eq` to redraw only when it changed.
    pub fn videos(&self) -> Vec<Video> {
        let members = self.0.members.lock().unwrap();
        let mut videos: Vec<Video> = (self.0.video.pictures.lock().unwrap().iter())
            .map(|((id, kind), (picture, _))| Video {
                name: members.get(id).map(|m| m.name.clone()).unwrap_or_default(),
                kind: *kind,
                picture: picture.clone(),
            })
            .collect();
        videos.sort_by(|a, b| (&a.name, a.kind as u8).cmp(&(&b.name, b.kind as u8)));
        videos
    }
}

impl Session {
    /// Starts sending a video; a camera's quality is Quality::CAMERA, a screen's the sharer's.
    pub fn video_out(&self, kind: Kind, quality: Quality) -> Result<VideoOut, Box<dyn Error>> {
        Ok(VideoOut {
            sh: self.shared.clone(),
            kind,
            encoder: Encoder::new(kind, quality)?,
            preview: Arc::default(),
            previewed: Instant::now(),
        })
    }

    /// The videos we receive (see VideoFeed::videos).
    pub fn video_feed(&self) -> VideoFeed {
        VideoFeed(self.shared.clone())
    }
}

/// A's camera reaches B through a fake server (relay only), is decoded and shows under A's
/// name; B's request for a complete image reaches A.
#[test]
fn camera_reaches_the_other_player() {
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
        let rx_sh = sh.clone();
        std::thread::spawn(move || receive(sock, &rx_sh, &random(), &Speakers::default()));
        spawn(&sh);
        sh
    };
    let (a, b) = (player("Alice"), player("Bob"));
    let b_addr = b.sock.local_addr().unwrap();
    let mut out = VideoOut {
        sh: a.clone(),
        kind: Kind::Camera,
        encoder: Encoder::new(Kind::Camera, Quality::CAMERA).unwrap(),
        preview: Arc::default(),
        previewed: Instant::now(),
    };
    // A sends 5 images; the "server" passes A's packets on to B (and drops the rest).
    let image = vec![128; 640 * 360 * 4];
    let mut buf = [0; 1500];
    for _ in 0..5 {
        out.push(&image, 640, 360);
        std::thread::sleep(Duration::from_millis(40)); // 30 images/s
        while let Ok((n, from)) = relay.recv_from(&mut buf) {
            if from == a.sock.local_addr().unwrap() && n > 50 {
                relay.send_to(&buf[..n], b_addr).unwrap(); // video, not A's keepalive or presence
            }
        }
    }
    std::thread::sleep(Duration::from_millis(300));
    let pictures = b.video.pictures.lock().unwrap();
    let ((from, kind), (pic, _)) = pictures.iter().next().expect("no picture at B");
    assert_eq!(
        (*from, *kind, pic.width, pic.height),
        (a.id, Kind::Camera, 640, 360)
    );
    drop(pictures);
    // B's request for a complete image of A's camera: A takes it (and only for A).
    b.send_relayed(&key_request(a.id, Kind::Camera));
    let (n, _) = relay.recv_from(&mut buf).unwrap();
    relay
        .send_to(&buf[..n], a.sock.local_addr().unwrap())
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(a.video.key_wanted[Kind::Camera as usize].load(Relaxed));
    assert!(!a.video.key_wanted[Kind::Screen as usize].load(Relaxed));
    a.stop.store(true, Relaxed);
    b.stop.store(true, Relaxed);
}
