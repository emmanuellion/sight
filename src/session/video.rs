//! La vidéo dans l'appel : envoi au serveur (qui la redistribue), réception sur son propre fil.
//! Paquets chiffrés comme la voix, numéros de séquence avec le bit VIDEO.

use super::*;
use crate::video::{
    Adapt, Assembled, Assembler, Encoder, Kind, Pacer, Payload, Picture, Preview, Quality,
    VIDEO_HOLD, key_request, light_wanted, parse,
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

/// A light screen is sent this long after the last viewer asked (they ask every 2 s).
const LIGHT_FOR: Duration = Duration::from_secs(6);
/// Images lost (asked again) this recently, while video comes, count against our connection.
const TROUBLE_WINDOW: Duration = Duration::from_secs(15);
/// That many lost in the window: our connection cannot keep up with the videos.
const TROUBLE_LOSSES: usize = 4;

/// Video bits of `Shared`.
#[derive(Default)]
pub(super) struct VideoState {
    /// Someone asked for a complete image of our camera [0] / screen [1], of our light screen.
    key_wanted: [AtomicBool; 2],
    key_wanted_light: AtomicBool,
    /// When a viewer last asked for our screen's light version.
    light_asked: Mutex<Option<Instant>>,
    /// When images we receive were lost on the way, the last TROUBLE_WINDOW.
    lost: Mutex<VecDeque<Instant>>,
    /// Those requests since the sender last looked: images lost on the way (see Adapt).
    losses: [AtomicU32; 2],
    /// Latest image of each stream we receive, and when it came.
    pictures: Mutex<HashMap<Stream, (Arc<Picture>, Instant)>>,
    /// Video payloads from the receive thread to the video thread.
    inbox: Mutex<Option<Inbox>>,
    /// How late to play the voice (and screen sound) of each player whose video we show, so
    /// it stays in sync with their pictures: the video's own delay.
    voice_delay: Mutex<HashMap<[u8; 8], Duration>>,
}

impl VideoState {
    /// From the receive thread: handed over at once, the voice never waits for a decode.
    pub(super) fn deliver(&self, id: [u8; 8], payload: &[u8]) {
        if let Some(tx) = &*self.inbox.lock().unwrap() {
            let _ = tx.try_send((id, payload.to_vec()));
        }
    }

    /// How late to play player `id`'s sound, in 10 ms packets: 0 without video from them.
    pub(super) fn voice_delay(&self, id: [u8; 8]) -> usize {
        let delays = self.voice_delay.lock().unwrap();
        delays.get(&id).map_or(0, |d| d.as_millis().div_ceil(10) as usize)
    }

    /// Player `id`'s video delay: the pace's hold, the slowest of their streams' transfer and
    /// decoding, and the sender's part.
    fn set_voice_delay(&self, id: [u8; 8], streams: &HashMap<Stream, Incoming>) {
        let pipeline = (streams.iter())
            .filter(|((i, _), _)| *i == id)
            .map(|(_, s)| s.pipeline)
            .max()
            .unwrap_or_default();
        let delay = VIDEO_HOLD + pipeline + SENDER_VIDEO;
        self.voice_delay.lock().unwrap().insert(id, delay);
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

/// One stream we receive.
struct Incoming {
    asm: Assembler,
    /// When its last piece came: STALE after that, it is gone.
    last: Instant,
    /// The image being put together, and when its first piece came.
    frame: Option<(u32, Instant)>,
    /// From an image's first piece to its picture (transfer of its pieces, decoding), averaged.
    pipeline: Duration,
    pacer: Pacer,
    /// Decoded pictures waiting for their time (Pacer), in order.
    queue: VecDeque<(Instant, Picture)>,
}

/// Pictures waiting to show, per stream, beyond which the oldest is dropped (the sender is
/// faster than the pace, e.g. after a pause).
const QUEUED: usize = 8;
/// What the sender adds before an image leaves (scaling, compressing), not measured here.
/// shortcut: a guess, a timestamp in the video packets would measure it (protocol change).
const SENDER_VIDEO: Duration = Duration::from_millis(20);

fn receive_video(rx: mpsc::Receiver<([u8; 8], Vec<u8>)>, sh: &Shared) {
    let mut streams: HashMap<Stream, Incoming> = HashMap::new();
    let mut pruned = Instant::now();
    while !sh.stop.load(Relaxed) {
        // Woken for the next picture due, else every 500 ms to prune.
        let due = (streams.values()).filter_map(|s| s.queue.front()).map(|(at, _)| *at).min();
        let wait = due.map_or(Duration::from_millis(500), |at| at.saturating_duration_since(Instant::now()));
        if let Ok((id, p)) = rx.recv_timeout(wait.min(Duration::from_millis(500))) {
            match parse(&p) {
                Some(Payload::KeyRequest(to, _, true)) if to == sh.id => {
                    sh.video.key_wanted_light.store(true, Relaxed);
                }
                Some(Payload::KeyRequest(to, kind, false)) if to == sh.id => {
                    sh.video.key_wanted[kind as usize].store(true, Relaxed);
                    sh.video.losses[kind as usize].fetch_add(1, Relaxed);
                }
                Some(Payload::LightWanted(to)) if to == sh.id => {
                    *sh.video.light_asked.lock().unwrap() = Some(Instant::now());
                }
                // Full or light, one stream: we take one of them (see `wants`), and a switch
                // starts on a complete image of the other.
                Some(Payload::Fragment(kind, light, p)) => {
                    let now = Instant::now();
                    let s = match streams.entry((id, kind)) {
                        Entry::Occupied(e) => e.into_mut(),
                        Entry::Vacant(e) => match Assembler::new() {
                            Ok(asm) => e.insert(Incoming {
                                asm,
                                last: now,
                                frame: None,
                                pipeline: Duration::ZERO,
                                pacer: Pacer::default(),
                                queue: VecDeque::new(),
                            }),
                            Err(_) => continue,
                        },
                    };
                    s.last = now;
                    let frame = u32::from_be_bytes(p[1..5].try_into().unwrap());
                    if s.frame.is_none_or(|(f, _)| f != frame) {
                        s.frame = Some((frame, now));
                    }
                    match s.asm.push(p) {
                        Assembled::Picture(pic) => {
                            let ready = Instant::now();
                            let took = s.frame.map_or(Duration::ZERO, |(_, first)| ready - first);
                            s.pipeline = (s.pipeline * 7 + took) / 8;
                            s.queue.push_back((s.pacer.show_at(ready), pic));
                            if s.queue.len() > QUEUED {
                                s.queue.pop_front();
                            }
                            sh.video.set_voice_delay(id, &streams);
                        }
                        Assembled::NeedKey => {
                            // After a first picture, a loss on the way (not a stream starting).
                            if s.pipeline != Duration::ZERO {
                                sh.video.lost.lock().unwrap().push_back(Instant::now());
                            }
                            sh.send_relayed(&key_request(id, kind, light));
                        }
                        Assembled::Nothing => {}
                    }
                }
                _ => {}
            }
        }
        let now = Instant::now();
        for ((id, kind), s) in &mut streams {
            while s.queue.front().is_some_and(|(at, _)| *at <= now) {
                let (_, pic) = s.queue.pop_front().unwrap();
                (sh.video.pictures.lock().unwrap()).insert((*id, *kind), (Arc::new(pic), now));
            }
        }
        if pruned.elapsed() > Duration::from_secs(1) {
            pruned = now;
            let mut lost = sh.video.lost.lock().unwrap();
            while lost.front().is_some_and(|t| t.elapsed() > TROUBLE_WINDOW) {
                lost.pop_front();
            }
            drop(lost);
            (sh.video.pictures.lock().unwrap()).retain(|_, (_, at)| at.elapsed() < STALE);
            streams.retain(|_, s| s.last.elapsed() < STALE); // and its decoder's memory
            // Their video stopped: their voice goes back to playing as soon as it can.
            (sh.video.voice_delay.lock().unwrap()).retain(|id, _| streams.keys().any(|(i, _)| i == id));
        }
    }
}

/// One video we send. Feed it the captured images; dropping it stops the video.
pub struct VideoOut {
    sh: Arc<Shared>,
    kind: Kind,
    encoder: Encoder,
    /// A screen's light version, while someone takes it.
    light: Option<Encoder>,
    /// Lower quality when the network worsens, back up when it recovers.
    adapt: Adapt,
    /// What we send, for our own tile: refreshed up to 30 times a second.
    preview: Preview,
    previewed: Instant,
}

impl VideoOut {
    /// One captured image, RGBA `width`×`height` (any size: it is scaled to the quality).
    /// Skipped when it comes early for the frame rate. Call it from the capture thread.
    pub fn push(&mut self, rgba: &[u8], width: u32, height: u32) {
        let sh = &*self.sh;
        if sh.video.key_wanted[self.kind as usize].swap(false, Relaxed) {
            self.encoder.want_keyframe();
        }
        let losses = sh.video.losses[self.kind as usize].swap(0, Relaxed);
        if let Some(level) = self.adapt.update(Instant::now(), losses, sh.ping()) {
            let _ = self.encoder.set_level(level); // on failure the previous encoder goes on
        }
        let sent = (self.encoder).push(rgba, width, height, |p| sh.send_relayed(p));
        let asked = (sh.video.light_asked.lock().unwrap()).is_some_and(|t| t.elapsed() < LIGHT_FOR);
        if self.kind == Kind::Screen && asked {
            if self.light.is_none() {
                self.light = Encoder::light().ok();
            }
            if let Some(light) = &mut self.light {
                if sh.video.key_wanted_light.swap(false, Relaxed) {
                    light.want_keyframe();
                }
                light.push(rgba, width, height, |p| sh.send_relayed(p));
            }
        } else {
            self.light = None; // nobody takes it any more
        }
        if sent && self.previewed.elapsed() >= Duration::from_millis(30) {
            self.previewed = Instant::now();
            *self.preview.lock().unwrap() = Some(Arc::new(self.encoder.last_sent()));
        }
    }

    /// Our own picture as sent, to show in our tile; keep it, the VideoOut goes to its thread.
    /// See `Encoder::due`.
    pub fn due(&self) -> bool {
        self.encoder.due() || self.light.as_ref().is_some_and(Encoder::due)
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
        let paused = self.0.paused.lock().unwrap();
        // Players still in the call only: a hung-up player's last image waits STALE to go.
        // Nor a paused one: a picture decoded just before shows no more.
        let mut videos: Vec<Video> = (self.0.video.pictures.lock().unwrap().iter())
            .filter_map(|((id, kind), (picture, _))| Some((members.get(id)?, kind, picture)))
            .filter(|(m, kind, _)| !paused.contains(&(m.name.clone(), stream(**kind))))
            .map(|(m, kind, picture)| Video {
                name: m.name.clone(),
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
            light: None,
            adapt: Adapt::new(Instant::now()),
            preview: Arc::default(),
            previewed: Instant::now(),
        })
    }

    /// The videos we receive (see VideoFeed::videos).
    pub fn video_feed(&self) -> VideoFeed {
        VideoFeed(self.shared.clone())
    }
}

/// How we take another player's camera or screen, for us alone (they are not told).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reception {
    /// As they send it.
    Full,
    /// A screen's light version (Quality::LIGHT): small, 5 images a second, its sound kept.
    /// A camera is light already: taken as Full.
    Light,
    /// Not at all: the server stops sending it to us.
    Off,
}

impl VideoFeed {
    /// Takes player `name`'s camera or screen as `r`: the server sends us only that (see SKIP),
    /// our connection is spared; they are not told and go on sending to the others. Until
    /// hang-up.
    pub fn set_reception(&self, name: &str, kind: Kind, r: Reception) {
        let sh = &self.0;
        let ids: Vec<[u8; 8]> = (sh.members.lock().unwrap().iter())
            .filter(|(_, m)| m.name == name)
            .map(|(id, _)| *id)
            .collect();
        {
            let mut list = sh.paused.lock().unwrap();
            list.retain(|(n, s)| !(n == name && (*s == stream(kind) || (kind == Kind::Screen && *s == SCREEN_LOW_STREAM))));
            match (r, kind) {
                (Reception::Off, _) => list.push((name.into(), stream(kind))),
                (Reception::Light, Kind::Screen) => list.push((name.into(), SCREEN_LOW_STREAM)),
                _ => {}
            }
        }
        if r == Reception::Off {
            // Its last picture goes at once, not when it gets stale.
            (sh.video.pictures.lock().unwrap()).retain(|(id, k), _| !(*k == kind && ids.contains(id)));
        }
        if r == Reception::Light && kind == Kind::Screen {
            // At once, not at the next keepalive: the light version starts from a complete image.
            for id in &ids {
                sh.send_relayed(&light_wanted(*id));
                sh.send_relayed(&key_request(*id, Kind::Screen, true));
            }
        }
        sh.send_skip(&sh.sock);
    }

    /// How we take player `name`'s camera or screen.
    pub fn reception(&self, name: &str, kind: Kind) -> Reception {
        let list = self.0.paused.lock().unwrap();
        let has = |s: u8| list.iter().any(|(n, k)| n == name && *k == s);
        match kind {
            _ if has(stream(kind)) => Reception::Off,
            Kind::Screen if has(SCREEN_LOW_STREAM) => Reception::Light,
            _ => Reception::Full,
        }
    }

    /// The videos we do not take (Reception::Off), by player name: show them as such, with a
    /// way to take them again.
    pub fn paused(&self) -> Vec<(String, Kind)> {
        let list = self.0.paused.lock().unwrap();
        (list.iter())
            .filter_map(|(n, s)| match *s {
                CAMERA_STREAM => Some((n.clone(), Kind::Camera)),
                SCREEN_STREAM => Some((n.clone(), Kind::Screen)),
                _ => None,
            })
            .collect()
    }

    /// Our connection cannot keep up with the videos we take as sent: images keep getting lost
    /// on the way, or someone's voice is. Worth offering to take them lighter.
    pub fn trouble(&self) -> bool {
        let sh = &self.0;
        let full = {
            // Members first, like heard() (which takes `paused` under it): the other order deadlocks.
            let members = sh.members.lock().unwrap();
            let list = sh.paused.lock().unwrap();
            (sh.video.pictures.lock().unwrap().keys()).any(|(id, kind)| {
                members.get(id).is_some_and(|m| {
                    let light = *kind == Kind::Screen && list.iter().any(|(n, s)| *n == m.name && *s == SCREEN_LOW_STREAM);
                    !light
                })
            })
        };
        let lost = sh.video.lost.lock().unwrap().iter().filter(|t| t.elapsed() < TROUBLE_WINDOW).count();
        let voice = sh.members.lock().unwrap().values().any(|m| m.loss.percent().is_some_and(|l| l >= 5));
        full && (lost >= TROUBLE_LOSSES || voice)
    }
}

/// With each keepalive: to each player whose screen we take light, "keep sending it".
pub(super) fn keep_light(sh: &Shared) {
    let names: Vec<String> = (sh.paused.lock().unwrap().iter())
        .filter(|(_, s)| *s == SCREEN_LOW_STREAM)
        .map(|(n, _)| n.clone())
        .collect();
    let ids: Vec<[u8; 8]> = (sh.members.lock().unwrap().iter())
        .filter(|(_, m)| names.contains(&m.name))
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        sh.send_relayed(&light_wanted(id));
    }
}

fn stream(kind: Kind) -> u8 {
    match kind {
        Kind::Camera => CAMERA_STREAM,
        Kind::Screen => SCREEN_STREAM,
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
        light: None,
        adapt: Adapt::new(Instant::now()),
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
    b.send_relayed(&key_request(a.id, Kind::Camera, false));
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
