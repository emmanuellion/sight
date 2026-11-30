//! Videos shared in the chat, played in their bubble: MP4 and QuickTime files with H.264 images
//! (openh264) and AAC sound (symphonia), heard on the system's default output. The sound card
//! sets the pace: each image shows once the sound got to it. One video plays at a time.

use super::*;
use cpal::traits::StreamTrait;
use gpui::{
    FocusHandle, ImageSource, MouseButton, MouseDownEvent, Pixels, RenderImage, canvas, img, linear_color_stop,
    linear_gradient,
};
use openh264::{
    OpenH264API,
    decoder::{DecodedYUV, Decoder, DecoderConfig, Flush},
    formats::YUVSource,
};
use sight::default_device;
use std::{
    cell::{Cell, RefCell},
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
    fs::File,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
};
use symphonia::core::{
    codecs::{
        audio::AudioDecoder,
        video::well_known::{CODEC_ID_H264, extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG},
    },
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
    units::{Time, TimeBase, Timestamp},
};

/// The longer side of the images kept: the bubble shows them smaller, sharp on a HiDPI screen too.
const MAX_SIDE: usize = 480;
/// The longer side of the images kept while the video shows enlarged over the window.
const BIG_SIDE: usize = 1280;
/// Images decoded ahead of the clock (more while the sound lags behind them in the file, see `run`).
const AHEAD: usize = 4;

/// Files shown as videos: others' are fetched like images. Only MP4 and QuickTime may play here.
pub(super) fn is_video(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase());
    matches!(ext.as_deref(), Some("mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi"))
}

fn readable(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase());
    matches!(ext.as_deref(), Some("mp4" | "mov" | "m4v"))
}

/// What a local video shows in its bubble.
#[derive(Clone)]
pub(super) enum Look {
    Reading,
    Ready(Poster),
    /// Not H.264 in MP4 (HEVC, VP9, WebM…) or damaged: the card, to open it elsewhere.
    Unreadable,
}

/// A video's first image (its size as kept) and its length in seconds.
#[derive(Clone)]
pub(super) struct Poster {
    image: Arc<RenderImage>,
    w: f32,
    h: f32,
    length: f64,
}

/// The chat's videos: their first image by path, and the one playing.
#[derive(Default)]
pub(super) struct Videos {
    // In cells: the chat asks for a first image while it draws.
    looks: RefCell<HashMap<PathBuf, Look>>,
    playing: Option<Player>,
    ticking: Cell<bool>,
}

impl Videos {
    /// What the video at `path` shows: read the first time it is asked, off the UI thread.
    pub(super) fn look(&self, name: &str, path: &Path, cx: &mut Context<Sight>) -> Look {
        if let Some(look) = self.looks.borrow().get(path) {
            return look.clone();
        }
        let look = if readable(name) { Look::Reading } else { Look::Unreadable };
        self.looks.borrow_mut().insert(path.to_path_buf(), look.clone());
        if matches!(look, Look::Unreadable) {
            return look;
        }
        let p = path.to_path_buf();
        // A damaged file must not take the app down with it.
        let read = cx.background_executor().spawn(async move { catch_unwind(|| first_image(&p)).ok().flatten() });
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let found = read.await;
            let _ = this.update(cx, |this, cx| {
                let look = found.map_or(Look::Unreadable, |(f, length)| {
                    let (w, h) = (f.w as f32, f.h as f32);
                    Look::Ready(Poster { image: render(f), w, h, length })
                });
                this.videos.looks.borrow_mut().insert(path, look);
                this.videos.tick(cx);
                cx.notify();
            });
        })
        .detach();
        look
    }

    /// Keeps the videos going (images due, end of the call) while there are any.
    fn tick(&self, cx: &mut Context<Sight>) {
        if self.ticking.replace(true) {
            return;
        }
        let Some(window) = cx.windows().into_iter().find_map(|w| w.downcast::<Sight>()) else {
            self.ticking.set(false);
            return;
        };
        cx.spawn(async move |_, cx| {
            while let Ok(Some(wait)) = window.update(cx, |this, window, cx| this.video_tick(window, cx)) {
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
    }

    /// Stops the one playing now, its file closed (its image goes with the next tick).
    pub(super) fn stop_now(&mut self) {
        if let Some(p) = &self.playing {
            p.sh.stop.store(true, Relaxed);
        }
    }

    /// Stops the one playing, its image off the GPU.
    fn stop(&mut self, window: &mut Window) {
        if let Some(image) = self.playing.take().and_then(|mut p| p.image.take()) {
            let _ = window.drop_image(image);
        }
    }
}

impl Sight {
    /// One step of the chat's videos; how long until the next, None once there are none.
    fn video_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Duration> {
        if self.session.is_none() {
            // The call ended: its files are gone, their images too.
            self.videos.stop(window);
            for (_, look) in self.videos.looks.get_mut().drain() {
                if let Look::Ready(p) = look {
                    let _ = window.drop_image(p.image);
                }
            }
            self.videos.ticking.set(false);
            return None;
        }
        // Out of the chat as drawn (its last 200 lines, see chat_view), taken back, or the chat
        // hidden: stopped.
        let id = self.videos.playing.as_ref().map(|p| p.id);
        let shown = |id| {
            self.chat_panel.w() > 0.
                && (self.chat.iter().rev().take(200)).any(|l| !l.deleted && l.file.as_ref().is_some_and(|f| f.id == id))
        };
        if id.is_some_and(|id| !shown(id)) {
            self.videos.stop(window);
            cx.notify();
        }
        match &mut self.videos.playing {
            Some(p) => {
                if p.step(window) {
                    cx.notify();
                }
                Some(Duration::from_millis(8))
            }
            None => Some(Duration::from_millis(100)),
        }
    }

    /// A click on a video: plays it, or pauses it if it is the one playing.
    fn play_video(&mut self, id: [u8; 8], path: &Path, poster: &Poster, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.videos.playing {
            Some(p) if p.id == id => p.toggle(),
            _ => {
                self.videos.stop(window);
                self.videos.playing = Some(Player::start(id, path, poster.clone()));
                self.videos.tick(cx);
            }
        }
        cx.notify();
    }

    /// A video in its bubble: its image (the first one until it plays), and while it is the one
    /// playing, its controls over it.
    pub(super) fn video_view(&self, i: usize, id: [u8; 8], path: &Path, p: &Poster, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        // The card's width inside its padding and border.
        let w = CHAT_W - 106.;
        let h = (p.h * w / p.w).min(220.);
        self.screen(("video", i), id, path, p, (w, h), cx)
    }

    /// The video playing, enlarged over the whole window: Échap or its button brings it back.
    pub(super) fn video_overlay(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let pl = self.videos.playing.as_ref()?;
        let focus = pl.big.clone()?;
        let p = &pl.poster;
        let view = window.viewport_size();
        let (vw, vh) = (f32::from(view.width) - 96., f32::from(view.height) - 96.);
        let scale = (vw / p.w).min(vh / p.h).max(0.1);
        let close = control("video-close", "x", "Fermer (Échap)", 0xFFFFFF)
            .absolute()
            .top(px(16.))
            .right(px(16.))
            .size(px(32.))
            .on_click(cx.listener(|this, _, window, cx| this.enlarge(None, window, cx)));
        Some(
            div()
                .id("video-overlay")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgba(0x000000E8))
                .occlude() // nothing under it takes the pointer
                .track_focus(&focus)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    match ev.keystroke.key.as_str() {
                        "escape" => this.enlarge(None, window, cx),
                        "space" => {
                            if let Some(p) = &mut this.videos.playing {
                                p.toggle();
                            }
                        }
                        _ => return,
                    }
                    cx.notify();
                }))
                .child(self.screen("video-big", pl.id, &pl.path, p, (p.w * scale, p.h * scale), cx))
                .child(close),
        )
    }

    /// Enlarges the video playing over the window (`Some`, focused to take Échap), or back in
    /// its bubble; its images decoded as large as they show.
    fn enlarge(&mut self, focus: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) {
        match &focus {
            Some(f) => window.focus(f),
            None => window.focus(&self.draft_focus), // the keys back to the chat's field
        }
        if let Some(p) = &mut self.videos.playing {
            p.sh.side.store(if focus.is_some() { BIG_SIDE } else { MAX_SIDE }, Relaxed);
            // The small images decoded ahead: the large ones at once.
            p.sh.frames.lock().unwrap().clear();
            p.big = focus;
        }
        cx.notify();
    }

    /// A video's picture, `w`×`h` with the image fit inside on black: a click plays or pauses
    /// it. Before it plays, a play disc and its length; while it is the one playing, its
    /// controls over its bottom (hidden while it plays, until the pointer comes over it).
    fn screen(
        &self,
        key: impl Into<gpui::ElementId>,
        id: [u8; 8],
        path: &Path,
        p: &Poster,
        (w, h): (f32, f32),
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let key = key.into();
        let group = SharedString::from(format!("screen-{key}"));
        let player = self.videos.playing.as_ref().filter(|pl| pl.id == id);
        let playing = player.is_some_and(|pl| pl.sh.playing.load(Relaxed));
        let image = player.and_then(|pl| pl.image.clone()).unwrap_or_else(|| p.image.clone());
        let scale = (w / p.w).min(h / p.h);
        let (path, poster) = (path.to_path_buf(), p.clone());
        let disc = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(gpui::rgba(0x000000A0))
                    .group_hover(group.clone(), |s| s.bg(gpui::rgba(0x000000D8)))
                    .child(icon("play", 20., 0xFFFFFF)),
            );
        let badge = div()
            .absolute()
            .right(px(6.))
            .bottom(px(6.))
            .px_1()
            .rounded(px(4.))
            .bg(gpui::rgba(0x000000A0))
            .text_xs()
            .text_color(gpui::rgb(0xFFFFFF))
            .child(clock_text(p.length));
        div()
            .id(key)
            .group(group.clone())
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(gpui::rgb(0x000000))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.play_video(id, &path, &poster, window, cx)))
            .child(img(ImageSource::Render(image)).w(px(p.w * scale)).h(px(p.h * scale)).rounded(px(10.)))
            .when(!playing, |d| d.child(disc))
            .when(player.is_none() && p.length > 0., |d| d.child(badge))
            .children(player.map(|pl| self.video_controls(pl, playing, group, cx)))
    }

    /// Over the bottom of the picture: the progress bar (a click there seeks), then play or
    /// pause, the time, the sound on or off, enlarge or back.
    fn video_controls(&self, pl: &Player, playing: bool, group: SharedString, cx: &mut Context<Self>) -> gpui::Div {
        let (at, length) = (pl.at(), pl.length);
        let share = if length > 0. { (at / length).clamp(0., 1.) as f32 } else { 0. };
        let muted = pl.sh.muted.load(Relaxed);
        let big = pl.big.is_some();
        let (bar, drawn) = (pl.bar.clone(), pl.bar.clone());
        let shade = linear_gradient(
            180.,
            linear_color_stop(gpui::rgba(0x00000000), 0.),
            linear_color_stop(gpui::rgba(0x000000C8), 1.),
        );
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .pt_6()
            .px_2()
            .pb_1()
            .flex()
            .flex_col()
            .rounded_b(px(10.))
            .bg(shade)
            .text_color(gpui::rgb(0xFFFFFF))
            .when(playing, |d| d.invisible().group_hover(group, |s| s.visible()))
            // Clicks here stay on the controls: the picture under them would play or pause.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(12.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let b = bar.get();
                            let x = f32::from(ev.position.x - b.origin.x) / f32::from(b.size.width).max(1.);
                            if let Some(p) = &mut this.videos.playing {
                                p.seek(x.clamp(0., 1.) as f64 * p.length);
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(gpui::rgba(0xFFFFFF40))
                            .child(div().h_full().w(relative(share)).rounded_full().bg(rgb(VOICE)))
                            // Where the bar is on screen, for the click above.
                            .child(canvas(move |b, _, _| drawn.set(b), |_, _, _, _| {}).absolute().size_full()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        control("video-play", if playing { "pause" } else { "play" }, if playing { "Pause" } else { "Lire" }, 0xFFFFFF)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(p) = &mut this.videos.playing {
                                    p.toggle();
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1().text_xs().child(format!("{} / {}", clock_text(at), clock_text(length))))
                    .child(
                        control(
                            "video-mute",
                            if muted { "volume-off" } else { "volume" },
                            if muted { "Remettre le son" } else { "Couper le son" },
                            0xFFFFFF,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(p) = &this.videos.playing {
                                p.sh.muted.fetch_xor(true, Relaxed);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        control(
                            "video-enlarge",
                            if big { "minimize" } else { "maximize" },
                            if big { "Réduire (Échap)" } else { "Agrandir" },
                            0xFFFFFF,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let focus = (!big).then(|| cx.focus_handle());
                            this.enlarge(focus, window, cx);
                        })),
                    ),
            )
    }
}

/// A small icon button, like the chat's.
fn control(id: impl Into<gpui::ElementId>, name: &'static str, tip: &'static str, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS - 2.))
        .cursor_pointer()
        .hover(|s| s.bg(gpui::rgba(0xFFFFFF26)))
        .active(|s| s.opacity(0.8))
        .child(icon(name, 14., color))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip.into())).into())
}

/// The video playing: its decoding thread, its sound, its image on screen.
pub(super) struct Player {
    id: [u8; 8],
    path: PathBuf,
    poster: Poster,
    length: f64,
    /// Enlarged over the window, this taking the keys.
    big: Option<FocusHandle>,
    sh: Arc<Shared>,
    image: Option<Arc<RenderImage>>,
    /// The progress bar as last drawn.
    bar: Rc<Cell<Bounds<Pixels>>>,
    /// Played to the end: playing again starts over.
    done: bool,
    /// Sought: its first image shows, paused too.
    fresh: bool,
    /// The last step, the clock's when there is no sound card.
    stepped: Instant,
    second: u64,
    sound: Option<cpal::Stream>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.sh.stop.store(true, Relaxed);
    }
}

/// Between the player, its decoding thread and the sound card.
#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    playing: AtomicBool,
    muted: AtomicBool,
    /// The longer side of the images decoded from now on: MAX_SIDE, BIG_SIDE enlarged.
    side: AtomicUsize,
    /// The thread got to the end of the file.
    ended: AtomicBool,
    /// Where playback is, in µs: moved on by the sound card as it plays (by `step` without one).
    clock: AtomicU64,
    seek: Mutex<Option<f64>>,
    frames: Mutex<VecDeque<Frame>>,
    sound: Mutex<Sound>,
}

/// Decoded sound waiting to be played, at the output's rate and channels, and when its first
/// sample plays (s).
#[derive(Default)]
struct Sound {
    samples: VecDeque<f32>,
    at: f64,
}

/// A decoded image, BGRA, and when it shows (s).
struct Frame {
    at: f64,
    w: usize,
    h: usize,
    bgra: Vec<u8>,
}

impl Player {
    fn start(id: [u8; 8], path: &Path, poster: Poster) -> Player {
        let sh = Arc::new(Shared::default());
        sh.playing.store(true, Relaxed);
        sh.side.store(MAX_SIDE, Relaxed);
        let length = poster.length;
        let sound = default_device(false).and_then(|d| open_sound(&d, &sh));
        let out = sound.as_ref().map(|&(_, rate, och)| (rate, och));
        let (file, thread_sh) = (path.to_path_buf(), sh.clone());
        let _ = std::thread::Builder::new().name("sight-video".into()).spawn(move || {
            let _ = catch_unwind(AssertUnwindSafe(|| run(&file, &thread_sh, out)));
            thread_sh.ended.store(true, Relaxed);
        });
        Player {
            id,
            path: path.to_path_buf(),
            poster,
            length,
            big: None,
            sh,
            image: None,
            bar: Rc::default(),
            done: false,
            fresh: true,
            stepped: Instant::now(),
            second: 0,
            sound: sound.map(|(s, _, _)| s),
        }
    }

    /// Where playback is (s).
    fn at(&self) -> f64 {
        self.sh.clock.load(Relaxed) as f64 / 1e6
    }

    fn toggle(&mut self) {
        if self.done {
            self.seek(0.);
            self.done = false;
        }
        self.sh.playing.fetch_xor(true, Relaxed);
    }

    fn seek(&mut self, t: f64) {
        *self.sh.seek.lock().unwrap() = Some(t);
        self.sh.clock.store((t * 1e6) as u64, Relaxed);
        (self.fresh, self.done) = (true, false);
    }

    /// Moves on to the image due now (freeing the previous one); true when what shows changed.
    fn step(&mut self, window: &mut Window) -> bool {
        let sh = &self.sh;
        let now = Instant::now();
        if self.sound.is_none() && sh.playing.load(Relaxed) {
            sh.clock.fetch_add((now - self.stepped).as_micros() as u64, Relaxed);
        }
        self.stepped = now;
        let at = self.at();
        let mut due = None;
        let mut frames = sh.frames.lock().unwrap();
        if self.fresh && !frames.is_empty() {
            self.fresh = false;
            due = frames.pop_front();
        }
        while frames.front().is_some_and(|f| f.at <= at) {
            due = frames.pop_front();
        }
        let over = frames.is_empty()
            && sh.ended.load(Relaxed)
            && sh.seek.lock().unwrap().is_none()
            && (self.sound.is_none() || sh.sound.lock().unwrap().samples.is_empty());
        drop(frames);
        let mut changed = due.is_some();
        if over && sh.playing.load(Relaxed) {
            sh.playing.store(false, Relaxed);
            sh.clock.store((self.length.max(at) * 1e6) as u64, Relaxed);
            (self.done, changed) = (true, true);
        }
        if let Some(f) = due
            && let Some(old) = self.image.replace(render(f))
        {
            let _ = window.drop_image(old);
        }
        let second = self.at() as u64;
        changed || std::mem::replace(&mut self.second, second) != second
    }
}

/// The default output, playing the video's sound as the clock goes: (stream, rate, channels).
fn open_sound(dev: &cpal::Device, sh: &Arc<Shared>) -> Option<(cpal::Stream, u32, usize)> {
    let cfg = dev.default_output_config().ok()?.config();
    let (rate, och) = (cfg.sample_rate, cfg.channels as usize);
    let sh = sh.clone();
    let stream = dev
        .build_output_stream(
            cfg,
            move |data: &mut [f32], _: &_| play(&sh, data, rate, och),
            |e| eprintln!("vidéo, son : {e}"),
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some((stream, rate, och))
}

/// The sound card's callback: the sound due now, and the clock moved on by as much.
fn play(sh: &Shared, data: &mut [f32], rate: u32, och: usize) {
    data.fill(0.);
    if !sh.playing.load(Relaxed) {
        return;
    }
    let n = data.len() / och;
    let now = sh.clock.load(Relaxed) as f64 / 1e6;
    {
        let mut s = sh.sound.lock().unwrap();
        let frames = s.samples.len() / och;
        // Sound behind the clock (a seek, slow decoding) is dropped, sound ahead waits: 40 ms either way.
        let late = ((now - s.at) * rate as f64) as i64;
        let mut start = 0;
        if late > rate as i64 / 25 {
            let drop = (late as usize).min(frames);
            s.samples.drain(..drop * och);
            s.at += drop as f64 / rate as f64;
        } else if late < -(rate as i64 / 25) {
            start = ((-late) as usize).min(n);
        }
        let take = (n - start).min(s.samples.len() / och);
        let muted = sh.muted.load(Relaxed);
        for (d, x) in data[start * och..(start + take) * och].iter_mut().zip(s.samples.drain(..take * och)) {
            *d = if muted { 0. } else { x };
        }
        s.at += take as f64 / rate as f64;
    }
    sh.clock.fetch_add(n as u64 * 1_000_000 / rate as u64, Relaxed);
}

/// An opened file: its H.264 track (NAL length size, SPS and PPS ready for openh264) and its
/// sound if it has one we decode.
struct Source {
    format: Box<dyn FormatReader>,
    video: u32,
    tb: TimeBase,
    nal_len: usize,
    params: Vec<u8>,
    length: f64,
    audio: Option<(u32, TimeBase, Box<dyn AudioDecoder>)>,
}

impl Source {
    fn open(path: &Path) -> Option<Source> {
        let mss = MediaSourceStream::new(Box::new(File::open(path).ok()?), Default::default());
        let probe = symphonia::default::get_probe();
        let format = probe.probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default()).ok()?;
        let track = (format.tracks().iter())
            .find(|t| (t.codec_params.as_ref().and_then(|c| c.video())).is_some_and(|v| v.codec == CODEC_ID_H264))?;
        let v = track.codec_params.as_ref()?.video()?;
        let config = v.extra_data.iter().find(|e| e.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)?;
        let (nal_len, params) = avcc(&config.data)?;
        let tb = track.time_base?;
        let length = (track.duration.and_then(|d| Timestamp::try_from(d.get()).ok()))
            .map_or(0., |d| secs(tb, d));
        let video = track.id;
        let audio = format.tracks().iter().find_map(|t| {
            let params = t.codec_params.as_ref()?.audio()?;
            let decoder = symphonia::default::get_codecs().make_audio_decoder(params, &Default::default()).ok()?;
            Some((t.id, t.time_base?, decoder))
        });
        Some(Source { format, video, tb, nal_len, params, length, audio })
    }
}

fn secs(tb: TimeBase, ts: Timestamp) -> f64 {
    tb.calc_time_saturating(ts).as_secs_f64()
}

/// openh264, keeping the images it must reorder (B-frames): by default it flushes them after each
/// packet, and the next ones fail.
fn decoder() -> Option<Decoder> {
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    Decoder::with_api_config(OpenH264API::from_source(), config).ok()
}

/// The first image of a video and its length, for its bubble.
fn first_image(path: &Path) -> Option<(Frame, f64)> {
    let mut src = Source::open(path)?;
    let mut decoder = decoder()?;
    let mut nals = vec![];
    for _ in 0..300 {
        let Ok(Some(p)) = src.format.next_packet() else { break };
        if p.track_id != src.video {
            continue;
        }
        nals.clear();
        if annex_b(&p.data, src.nal_len, &mut nals) {
            nals.splice(0..0, src.params.iter().copied());
        }
        if let Ok(Some(yuv)) = decoder.decode(&nals) {
            return Some((frame(&yuv, 0., MAX_SIDE), src.length));
        }
    }
    // A very short video: its image may still wait in the decoder.
    let rest = decoder.flush_remaining().ok()?;
    rest.first().map(|yuv| (frame(yuv, 0., MAX_SIDE), src.length))
}

/// The decoding thread: images and sound into `sh` a little ahead of the clock, until stopped.
/// `out`: the sound card's rate and channels, None without one (the sound is not decoded).
fn run(path: &Path, sh: &Shared, out: Option<(u32, usize)>) {
    let Some(mut src) = Source::open(path) else { return };
    let Some(mut decoder) = decoder() else { return };
    let mut audio = src.audio.take().filter(|_| out.is_some());
    let (rate, och) = out.unwrap_or((1, 1));
    let mut resample: Option<Resample> = None;
    // openh264 gives images in display order, their timestamps come in decoding order: each
    // image takes the smallest pending.
    let mut pending = BinaryHeap::new();
    // Keyframes met (s): a seek back starts from one, the file gives no index of them.
    let mut keys: Vec<f64> = vec![];
    let (mut need_key, mut skip, mut nals, mut pcm) = (true, 0., vec![], vec![]);
    let keep = |yuv: &DecodedYUV, at: f64| sh.frames.lock().unwrap().push_back(frame(yuv, at, sh.side.load(Relaxed)));
    while !sh.stop.load(Relaxed) {
        if let Some(t) = sh.seek.lock().unwrap().take() {
            // Opened again: once at its end, the MP4 reader can no longer seek ("no atom pending").
            let Some(again) = Source::open(path) else { return };
            src = again;
            audio = src.audio.take().filter(|_| out.is_some());
            let from = keys.iter().rev().find(|&&k| k <= t).copied().unwrap_or(t);
            if let Some(time) = Time::try_from_secs_f64(from) {
                let _ = src.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(src.video) });
            }
            let Some(fresh) = self::decoder() else { return };
            decoder = fresh;
            (resample, need_key, skip) = (None, true, t - 0.001);
            pending.clear();
            sh.frames.lock().unwrap().clear();
            sh.sound.lock().unwrap().samples.clear();
            sh.ended.store(false, Relaxed);
            continue;
        }
        let (queued, bytes) = {
            let f = sh.frames.lock().unwrap();
            (f.len(), f.iter().map(|f| f.bgra.len()).sum::<usize>())
        };
        let sound = sh.sound.lock().unwrap().samples.len() as f64 / (rate as usize * och) as f64;
        // 60 small images, fewer large ones (64 MB at most).
        let full = queued >= 60 || bytes >= 64 << 20 || sound >= 3. || (queued >= AHEAD && (audio.is_none() || sound >= 0.5));
        if full || sh.ended.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let Ok(Some(packet)) = src.format.next_packet() else {
            // The end: the images still in the decoder too.
            for yuv in decoder.flush_remaining().unwrap_or_default() {
                let Some(Reverse(ts)) = pending.pop() else { break };
                keep(&yuv, secs(src.tb, Timestamp::new(ts)));
            }
            sh.ended.store(true, Relaxed);
            continue;
        };
        if packet.track_id == src.video {
            let at = secs(src.tb, packet.pts);
            nals.clear();
            let key = annex_b(&packet.data, src.nal_len, &mut nals);
            if key && keys.last().is_none_or(|&k| at > k) {
                keys.push(at);
            }
            if need_key && !key {
                continue; // decoding starts at a keyframe, garbage otherwise
            }
            need_key = false;
            if key {
                nals.splice(0..0, src.params.iter().copied());
            }
            pending.push(Reverse(packet.pts.get()));
            match decoder.decode(&nals) {
                Ok(Some(yuv)) => {
                    let at = pending.pop().map_or(at, |Reverse(ts)| secs(src.tb, Timestamp::new(ts)));
                    if at >= skip {
                        keep(&yuv, at);
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    pending.pop();
                }
            }
            if pending.len() > 16 {
                pending.pop(); // images the decoder never gave
            }
        } else if let Some((id, tb, a)) = &mut audio
            && packet.track_id == *id
        {
            let at = secs(*tb, packet.pts);
            let Ok(buf) = a.decode(&packet) else { continue };
            let (from, ich) = (buf.spec().rate(), buf.spec().channels().count());
            buf.copy_to_vec_interleaved(&mut pcm);
            let r = resample.get_or_insert_with(|| Resample::new(from, ich, rate, och));
            let mut s = sh.sound.lock().unwrap();
            if s.samples.is_empty() {
                s.at = at;
            }
            r.push(&pcm, &mut s.samples);
        }
    }
}

/// A decoded image in BGRA (as GPUI draws it), no bigger than `side`: pixels picked, the
/// picture is smaller still.
fn frame(yuv: &DecodedYUV, at: f64, side: usize) -> Frame {
    let (w, h) = yuv.dimensions();
    let mut rgba = vec![0; w * h * 4];
    yuv.write_rgba8(&mut rgba);
    let (ow, oh) = fit(w, h, side);
    let mut bgra = Vec::with_capacity(ow * oh * 4);
    for y in 0..oh {
        let row = y * h / oh * w;
        for x in 0..ow {
            let p = &rgba[(row + x * w / ow) * 4..][..4];
            bgra.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    Frame { at, w: ow, h: oh, bgra }
}

/// `w`×`h` scaled down to fit `max` on its longer side (never up).
fn fit(w: usize, h: usize, max: usize) -> (usize, usize) {
    let s = (max as f64 / w.max(h).max(1) as f64).min(1.);
    (((w as f64 * s).round() as usize).max(1), ((h as f64 * s).round() as usize).max(1))
}

fn render(f: Frame) -> Arc<RenderImage> {
    let frame = image::RgbaImage::from_raw(f.w as u32, f.h as u32, f.bgra)
        .map(image::Frame::new)
        .expect("frame size matches its data");
    Arc::new(RenderImage::new(vec![frame]))
}

/// The avcC box (AVCDecoderConfigurationRecord): the size of the NAL lengths in the samples, and
/// the SPS and PPS with start codes, as openh264 reads them.
fn avcc(c: &[u8]) -> Option<(usize, Vec<u8>)> {
    let len = (*c.get(4)? & 3) as usize + 1;
    let (mut out, mut at) = (vec![], 5);
    for mask in [0x1F, 0xFF] {
        let count = *c.get(at)? & mask;
        at += 1;
        for _ in 0..count {
            let n = u16::from_be_bytes([*c.get(at)?, *c.get(at + 1)?]) as usize;
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(c.get(at + 2..at + 2 + n)?);
            at += 2 + n;
        }
    }
    Some((len, out))
}

/// An MP4 sample (each NAL unit after its length, on `len` bytes) as openh264 reads it: each
/// after a start code. True if it holds an IDR picture, where decoding can start.
fn annex_b(sample: &[u8], len: usize, out: &mut Vec<u8>) -> bool {
    let (mut idr, mut rest) = (false, sample);
    while rest.len() > len {
        let n = rest[..len].iter().fold(0, |n, &b| n << 8 | b as usize);
        let Some(nal) = rest[len..].get(..n) else { break }; // cut short: what came whole
        idr |= nal.first().is_some_and(|b| b & 0x1F == 5);
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
        rest = &rest[len + n..];
    }
    idr
}

/// Linear resampling to the output's rate and channels, carried on from one packet to the next.
struct Resample {
    step: f64,
    ich: usize,
    och: usize,
    /// The next output's place in the next packet's frames; -1..0 is between `last` and its first.
    pos: f64,
    last: Vec<f32>,
}

impl Resample {
    fn new(from: u32, ich: usize, to: u32, och: usize) -> Resample {
        let ich = ich.max(1);
        Resample { step: from as f64 / to as f64, ich, och, pos: 0., last: vec![0.; ich] }
    }

    fn push(&mut self, input: &[f32], out: &mut VecDeque<f32>) {
        let (ich, n) = (self.ich, input.len() / self.ich);
        let last = &self.last;
        let frame = |i: isize| if i < 0 { &last[..] } else { &input[i as usize * ich..][..ich] };
        let mut pos = self.pos;
        while pos + 1. < n as f64 {
            let i = pos.floor();
            let (a, b, t) = (frame(i as isize), frame(i as isize + 1), (pos - i) as f32);
            // Mono to every channel, stereo as it is, extra channels silent.
            for c in 0..self.och {
                let k = if ich == 1 { 0 } else { c };
                out.push_back(if k < ich { a[k] + (b[k] - a[k]) * t } else { 0. });
            }
            pos += self.step;
        }
        if n > 0 {
            self.pos = pos - n as f64;
            self.last = frame(n as isize - 1).to_vec();
        } else {
            self.pos = pos;
        }
    }
}

/// "1:05", "1:02:03".
fn clock_text(secs: f64) -> String {
    let s = secs.max(0.) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

#[test]
fn mp4_samples_become_annex_b() {
    let mut out = vec![];
    // An IDR slice (type 5) then a non-IDR one, lengths on 4 bytes.
    assert!(annex_b(&[0, 0, 0, 2, 0x65, 0xAA, 0, 0, 0, 1, 0x41], 4, &mut out));
    assert_eq!(out, [0, 0, 0, 1, 0x65, 0xAA, 0, 0, 0, 1, 0x41]);
    out.clear();
    // Not a keyframe; a NAL cut short is left out.
    assert!(!annex_b(&[0, 1, 0x41, 0, 9, 0x65], 2, &mut out));
    assert_eq!(out, [0, 0, 0, 1, 0x41]);
    // One SPS, one PPS, NAL lengths on 4 bytes (0xFF: lengthSizeMinusOne = 3).
    let record = [1, 0x64, 0, 0x1F, 0xFF, 0xE1, 0, 2, 0x67, 0x64, 1, 0, 1, 0x68];
    assert_eq!(avcc(&record), Some((4, vec![0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68])));
    assert_eq!(avcc(&record[..9]), None);
}

#[test]
fn times_and_sizes_read_well() {
    assert_eq!(clock_text(0.), "0:00");
    assert_eq!(clock_text(65.4), "1:05");
    assert_eq!(clock_text(3723.), "1:02:03");
    assert_eq!(fit(1920, 1080, 480), (480, 270));
    assert_eq!(fit(1080, 1920, 480), (270, 480));
    assert_eq!(fit(320, 240, 480), (320, 240));
    assert!(is_video("Clip.MP4") && readable("a.mov") && is_video("a.webm") && !readable("a.webm"));
}

#[test]
fn sound_is_resampled_across_packets() {
    let mut out = VecDeque::new();
    // Same rate, mono: each sample once, one packet's last coming with the next.
    let mut r = Resample::new(48000, 1, 48000, 1);
    r.push(&[1., 2., 3., 4.], &mut out);
    r.push(&[5., 6.], &mut out);
    assert_eq!(out, [1., 2., 3., 4., 5.]);
    // Half the rate, mono to stereo: every other sample, on both channels.
    let (mut out, mut r) = (VecDeque::new(), Resample::new(48000, 1, 24000, 2));
    r.push(&[1., 2., 3., 4., 5., 6.], &mut out);
    assert_eq!(out, [1., 1., 3., 3., 5., 5.]);
}

/// A real file, made by ffmpeg if it is installed: H.264 High (B-frames) and AAC, all decoded in
/// order; HEVC turned down.
#[test]
fn videos_decode() {
    let dir = std::env::temp_dir().join("sight-player-test");
    let _ = std::fs::create_dir_all(&dir);
    let (mp4, hevc) = (dir.join("test.mp4"), dir.join("hevc.mp4"));
    let ffmpeg = |args: &str, out: &Path| {
        let mut c = std::process::Command::new("ffmpeg");
        c.args("-loglevel error -y -f lavfi -i testsrc2=size=640x360:rate=30".split(' '));
        c.args(args.split(' ')).arg(out);
        c.status().is_ok_and(|s| s.success())
    };
    let made = "-f lavfi -i sine=frequency=440:sample_rate=44100 -t 3 -c:v libx264 -profile:v high -bf 2 -g 30 -pix_fmt yuv420p -c:a aac -ac 2";
    if !ffmpeg(made, &mp4) {
        eprintln!("ffmpeg absent: videos_decode skipped");
        return;
    }
    let (first, length) = first_image(&mp4).expect("H.264 + AAC reads");
    assert_eq!((first.w, first.h, first.bgra.len()), (480, 270, 480 * 270 * 4));
    assert!((length - 3.).abs() < 0.1, "{length}");
    if ffmpeg("-t 1 -c:v libx265 -tag:v hvc1", &hevc) {
        assert!(first_image(&hevc).is_none());
    }
    // The whole file, drained as fast as it comes.
    let sh = Arc::new(Shared::default());
    let thread_sh = sh.clone();
    let t = std::thread::spawn(move || run(&mp4, &thread_sh, Some((48000, 2))));
    let (mut times, mut samples, start) = (vec![], 0, Instant::now());
    while !sh.ended.load(Relaxed) || !sh.frames.lock().unwrap().is_empty() {
        times.extend(sh.frames.lock().unwrap().drain(..).map(|f| f.at));
        samples += sh.sound.lock().unwrap().samples.drain(..).count();
        assert!(start.elapsed() < Duration::from_secs(20), "decoding stalled at {} images", times.len());
        std::thread::sleep(Duration::from_millis(1));
    }
    samples += sh.sound.lock().unwrap().samples.drain(..).count();
    // Back to 1.5 s: decoded from the keyframe at 1 s, shown from 1.5 s.
    *sh.seek.lock().unwrap() = Some(1.5);
    while sh.frames.lock().unwrap().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(20), "nothing after the seek");
        std::thread::sleep(Duration::from_millis(1));
    }
    let after = sh.frames.lock().unwrap()[0].at;
    assert!((1.49..1.55).contains(&after), "{after}");
    sh.stop.store(true, Relaxed);
    t.join().unwrap();
    assert_eq!(times.len(), 90);
    assert!(times.windows(2).all(|w| w[1] > w[0]), "images in display order");
    // 3 s at 48 kHz, stereo (AAC's last frame may be cut).
    assert!((samples as f64 / 96000. - 3.).abs() < 0.1, "{samples}");
}

