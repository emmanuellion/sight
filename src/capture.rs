//! Capture vidéo de l'appli de bureau : la caméra (nokhwa) et les écrans (xcap). Chaque capture
//! tourne sur son fil et donne ses images à un `VideoOut`, jusqu'à son arrêt.

use crate::{AudioOut, VideoOut, video::Quality};
use nokhwa::{
    Camera,
    pixel_format::RgbAFormat,
    utils::{
        CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution,
    },
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::Duration,
};

/// A screen to share, as listed for the sharer.
pub struct Screen {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

/// The screens, in the order `screen` takes them (the main one first).
pub fn screens() -> Vec<Screen> {
    platform::screens()
}

/// A window to share alone, as listed for the sharer: "title — app".
pub struct Window {
    pub id: u32,
    pub name: String,
}

/// The windows that can be shared, sight's own left out.
pub fn windows() -> Vec<Window> {
    platform::windows()
}

/// Shares window `id` (of `windows()`) alone at `quality`; with `audio`, the sound of its app
/// alone. Ends when the window closes.
pub fn window(id: u32, quality: Quality, video: VideoOut, audio: Option<AudioOut>) -> Capture {
    platform::window(id, quality, video, audio)
}

/// Shares screen number `index` of `screens()` at `quality`; its sound too when `audio` is given,
/// without sight's own sound (the others' voices would come back to them).
pub fn screen(index: usize, quality: Quality, video: VideoOut, audio: Option<AudioOut>) -> Capture {
    platform::screen(index, quality, video, audio)
}

/// A capture running on its thread; dropping it stops the capture (and the video it feeds).
pub struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Why it stopped on its own (camera taken, access refused…), for the player.
    pub error: Arc<Mutex<Option<String>>>,
}

impl Capture {
    /// Stopped on its own: by the system (the player stopped sharing from the menu bar), the
    /// camera unplugged, or an error (see `error`).
    pub fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(body: impl FnOnce(&AtomicBool) -> Result<(), String> + Send + 'static) -> Capture {
    let (stop, error) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)));
    let (s, e) = (stop.clone(), error.clone());
    let thread = std::thread::spawn(move || {
        if let Err(msg) = body(&s) {
            *e.lock().unwrap() = Some(msg);
        }
    });
    Capture {
        stop,
        thread: Some(thread),
        error,
    }
}

/// The first camera, in the first format it accepts from a short list. Cameras only take some
/// requests (on a Mac, nokhwa can neither list the formats nor open 640×360): 720p first, the
/// video scales it to 640×360 anyway.
pub fn camera(mut out: VideoOut) -> Capture {
    run(move |stop| {
        allow_camera()?;
        let mut cam = open_camera()?;
        cam.open_stream()
            .map_err(|e| format!("Caméra indisponible (une autre appli l'utilise ?) : {e}"))?;
        while !stop.load(Relaxed) {
            let frame = cam
                .frame()
                .map_err(|e| format!("La caméra s'est arrêtée : {e}"))?;
            if let Ok(img) = frame.decode_image::<RgbAFormat>() {
                out.push(img.as_raw(), img.width(), img.height());
            }
        }
        let _ = cam.stop_stream();
        Ok(())
    })
}

fn open_camera() -> Result<Camera, String> {
    let near = |w, h, format| {
        RequestedFormatType::Closest(CameraFormat::new(Resolution::new(w, h), format, 30))
    };
    let requests = [
        near(1280, 720, FrameFormat::YUYV), // what a MacBook camera accepts
        near(1280, 720, FrameFormat::MJPEG),
        near(1280, 720, FrameFormat::NV12),
        near(640, 480, FrameFormat::MJPEG),
        near(640, 480, FrameFormat::YUYV),
        RequestedFormatType::AbsoluteHighestFrameRate, // the camera's own choice
    ];
    let mut last = String::new();
    for request in requests {
        match Camera::new(
            CameraIndex::Index(0),
            RequestedFormat::new::<RgbAFormat>(request),
        ) {
            Ok(cam) => return Ok(cam),
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("aucune caméra utilisable ({last})"))
}

/// macOS asks the player once; elsewhere, nothing to do.
fn allow_camera() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        nokhwa::nokhwa_initialize(move |granted| {
            let _ = tx.send(granted);
        });
        // The player answers a system dialog: give them time.
        if rx.recv_timeout(Duration::from_secs(120)) != Ok(true) {
            return Err(
                "Accès à la caméra refusé : Réglages Système, Confidentialité et sécurité, Caméra."
                    .into(),
            );
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod platform {
    //! ScreenCaptureKit: macOS scales the screen to the size asked, keeps to the frame rate and
    //! gives the sound of everything but sight.
    use super::*;
    use screencapturekit::{cv::CVPixelBufferLockFlags, prelude::*};

    pub fn screens() -> Vec<Screen> {
        let displays = SCShareableContent::get()
            .map(|c| c.displays())
            .unwrap_or_default();
        (displays.iter().enumerate())
            .map(|(i, d)| Screen {
                name: format!("Écran {}", i + 1),
                width: d.width(),
                height: d.height(),
            })
            .collect()
    }

    struct Sink {
        video: Mutex<VideoOut>,
        audio: Option<Mutex<AudioOut>>,
        /// The image in RGBA, reused from one image to the next.
        rgba: Mutex<Vec<u8>>,
    }

    /// ScreenCaptureKit wants one handler per output (image, sound): both share the sink.
    struct Output(Arc<Sink>);

    impl SCStreamOutputTrait for Output {
        fn did_output_sample_buffer(&self, sample: CMSampleBuffer, kind: SCStreamOutputType) {
            match kind {
                SCStreamOutputType::Screen => {
                    let Some(px) = sample.pixel_buffer() else {
                        return;
                    };
                    let Ok(guard) = px.lock(CVPixelBufferLockFlags::READ_ONLY) else {
                        return;
                    };
                    let (w, h, stride) = (guard.width(), guard.height(), guard.bytes_per_row());
                    let Some(bgra) = (unsafe { guard.as_slice() }) else {
                        return;
                    };
                    let mut rgba = self.0.rgba.lock().unwrap();
                    rgba.clear();
                    for row in bgra.chunks(stride).take(h) {
                        for p in row[..w * 4].as_chunks::<4>().0 {
                            rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
                        }
                    }
                    self.0.video.lock().unwrap().push(&rgba, w as u32, h as u32);
                }
                SCStreamOutputType::Audio => {
                    let (Some(audio), Ok(list)) = (&self.0.audio, sample.audio_buffer_list())
                    else {
                        return;
                    };
                    if let Some(buf) = list.buffer(0) {
                        // Mono float, 48 kHz: what the configuration below asks.
                        let samples: Vec<f32> = (buf.data().as_chunks::<4>().0.iter())
                            .map(|b| f32::from_ne_bytes(*b))
                            .collect();
                        audio.lock().unwrap().push(&samples, 1, 48_000);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn windows() -> Vec<Window> {
        let windows = SCShareableContent::get().map(|c| c.windows()).unwrap_or_default();
        let me = std::process::id() as i32;
        (windows.iter())
            .filter(|w| w.is_on_screen() && w.window_layer() == 0)
            .filter_map(|w| {
                let app = w.owning_application()?;
                let title = w.title().filter(|t| !t.is_empty())?;
                (app.process_id() != me).then(|| Window {
                    id: w.window_id(),
                    name: format!("{title} — {}", app.application_name()),
                })
            })
            .collect()
    }

    fn refused(e: &dyn std::fmt::Display) -> String {
        format!("refusé (Réglages Système, Confidentialité, Enregistrement de l'écran) : {e}")
    }

    pub fn screen(index: usize, q: Quality, video: VideoOut, audio: Option<AudioOut>) -> Capture {
        run(move |stop| {
            let content = SCShareableContent::get().map_err(|e| refused(&e))?;
            let displays = content.displays();
            let display = displays.get(index).ok_or("cet écran n'est plus branché")?;
            let (w, h) = crate::video::fit(display.width(), display.height(), q.width, q.height);
            let filter = SCContentFilter::create()
                .with_display(display)
                .with_excluding_windows(&[])
                .build()
                .map_err(|e| format!("partage d'écran impossible : {e}"))?;
            stream(filter, (w, h), q, video, audio, stop)
        })
    }

    pub fn window(id: u32, q: Quality, video: VideoOut, audio: Option<AudioOut>) -> Capture {
        run(move |stop| {
            let content = SCShareableContent::get().map_err(|e| refused(&e))?;
            let windows = content.windows();
            let window = (windows.iter()).find(|w| w.window_id() == id).ok_or("cette fenêtre a été fermée")?;
            let size = window.frame().size;
            let (w, h) = crate::video::fit(size.width as u32, size.height as u32, q.width, q.height);
            // Its own content, wherever it is and even covered; with its app's sound.
            let filter = SCContentFilter::create()
                .with_window(window)
                .build()
                .map_err(|e| format!("partage de fenêtre impossible : {e}"))?;
            stream(filter, (w, h), q, video, audio, stop)
        })
    }

    /// Captures `filter` at `w`×`h` until `stop`, or until macOS stops it.
    fn stream(
        filter: SCContentFilter,
        (w, h): (u32, u32),
        q: Quality,
        video: VideoOut,
        audio: Option<AudioOut>,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        {
            let mut config = SCStreamConfiguration::new()
                .with_width(w)
                .with_height(h)
                .with_pixel_format(PixelFormat::BGRA)
                .with_minimum_frame_interval(&CMTime::new(1, q.fps as i32))
                .with_shows_cursor(true);
            if audio.is_some() {
                config = config
                    .with_captures_audio(true)
                    .with_excludes_current_process_audio(true)
                    .with_sample_rate(48_000)
                    .with_channel_count(1);
            }
            let sink = Arc::new(Sink {
                video: Mutex::new(video),
                audio: audio.map(Mutex::new),
                rgba: Mutex::default(),
            });
            let failed = |e: SCError| format!("partage d'écran impossible : {e}");
            // Stopped by macOS: from the menu bar's sharing control, or the screen unplugged.
            let ended = Arc::new(AtomicBool::new(false));
            let flag = ended.clone();
            let on_stop = screencapturekit::stream::delegate_trait::ErrorHandler::new(move |_| {
                flag.store(true, Relaxed)
            });
            let mut stream = SCStream::new_with_delegate(&filter, &config, on_stop).map_err(failed)?;
            (stream.add_output_handler(Output(sink.clone()), SCStreamOutputType::Screen))
                .map_err(failed)?;
            if sink.audio.is_some() {
                (stream.add_output_handler(Output(sink), SCStreamOutputType::Audio))
                    .map_err(failed)?;
            }
            stream.start_capture().map_err(|e| refused(&e))?;
            while !stop.load(Relaxed) && !ended.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = stream.stop_capture();
            Ok(())
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    //! xcap for the image (Windows.Graphics.Capture), WASAPI for the sound of every program but
    //! sight (Windows 10 2004 and later). Linux: xcap's X11 capture, or PipeWire through the
    //! desktop's screen sharing dialog on Wayland (which lists no windows); no sound shared.
    use super::*;
    use std::sync::mpsc::RecvTimeoutError;

    fn monitors() -> Result<Vec<xcap::Monitor>, String> {
        let mut monitors =
            xcap::Monitor::all().map_err(|e| format!("écrans introuvables : {e}"))?;
        monitors.sort_by_key(|m| !m.is_primary().unwrap_or(false));
        Ok(monitors)
    }

    pub fn screens() -> Vec<Screen> {
        (monitors().unwrap_or_default().iter())
            .map(|m| Screen {
                name: m.name().unwrap_or_default(),
                width: m.width().unwrap_or(0),
                height: m.height().unwrap_or(0),
            })
            .collect()
    }

    pub fn windows() -> Vec<Window> {
        let me = std::process::id();
        let all = xcap::Window::all().unwrap_or_default();
        (all.iter())
            .filter(|w| w.pid().is_ok_and(|p| p != me) && !w.is_minimized().unwrap_or(true))
            .filter(|w| w.width().unwrap_or(0) >= 100 && w.height().unwrap_or(0) >= 100)
            .filter_map(|w| {
                let title = w.title().ok().filter(|t| !t.trim().is_empty())?;
                // Its program's name; for some, its whole path: the file's name then.
                let app = w.app_name().unwrap_or_default();
                let app = app.rsplit(['\\', '/']).next().unwrap_or_default();
                let app = app.strip_suffix(".exe").unwrap_or(app);
                Some(Window { id: w.id().ok()?, name: format!("{title} — {app}") })
            })
            .collect()
    }

    /// One image at a time, at the frame rate: xcap has no recorder for a window. Each image
    /// is drawn by the window itself (PrintWindow), so it shows even when covered.
    /// shortcut: some games (exclusive full screen, some GPU windows) come out black; share
    /// the screen then.
    pub fn window(id: u32, q: Quality, mut video: VideoOut, audio: Option<AudioOut>) -> Capture {
        run(move |stop| {
            let all = xcap::Window::all().map_err(|e| format!("fenêtres introuvables : {e}"))?;
            let window = (all.into_iter()).find(|w| w.id().is_ok_and(|i| i == id)).ok_or("cette fenêtre a été fermée")?;
            let pid = window.pid().map_err(|e| format!("partage de fenêtre impossible : {e}"))?;
            std::thread::scope(|scope| {
                // The sound of its app alone, on its own thread.
                #[cfg(windows)]
                if let Some(a) = audio {
                    scope.spawn(move || windows_sound(a, stop, pid, true));
                }
                // Linux: no per-app capture of the sound here (PipeWire could, not written yet).
                #[cfg(not(windows))]
                let _ = (audio, scope, pid);
                let shots = poll(stop, q.fps, &mut video, || {
                    window.capture_image().map_err(|_| "la fenêtre a été fermée".to_string())
                });
                stop.store(true, Relaxed); // the sound's thread ends too: the scope waits for it
                shots
            })
        })
    }

    /// Images taken one at a time by `grab`, at the frame rate, until stopped or `grab` fails.
    fn poll(
        stop: &AtomicBool,
        fps: u32,
        video: &mut VideoOut,
        mut grab: impl FnMut() -> Result<xcap::image::RgbaImage, String>,
    ) -> Result<(), String> {
        let every = Duration::from_secs(1) / fps.max(1);
        let mut next = std::time::Instant::now();
        // Failing for a moment (the secure desktop of a UAC prompt, a window being redrawn): the
        // last image stays; failing for 3 s, it is over.
        let mut failing: Option<std::time::Instant> = None;
        while !stop.load(Relaxed) {
            match grab() {
                Ok(shot) => {
                    failing = None;
                    video.push(shot.as_raw(), shot.width(), shot.height());
                }
                Err(e) if failing.get_or_insert_with(std::time::Instant::now).elapsed() >= Duration::from_secs(3) => {
                    return Err(e);
                }
                Err(_) => {}
            }
            next += every;
            let now = std::time::Instant::now();
            match next.checked_duration_since(now) {
                Some(wait) => std::thread::sleep(wait),
                None => next = now, // slower than the frame rate: no catching up
            }
        }
        Ok(())
    }

    pub fn screen(
        index: usize,
        q: Quality,
        mut video: VideoOut,
        audio: Option<AudioOut>,
    ) -> Capture {
        run(move |stop| {
            let monitors = monitors()?;
            let monitor = monitors.get(index).ok_or("cet écran n'est plus branché")?;
            #[cfg(windows)]
            return windows_screen(monitor, q, &mut video, audio, stop);
            #[cfg(not(windows))]
            {
                let _ = q;
                let (recorder, frames) = (monitor.video_recorder())
                    .map_err(|e| format!("partage d'écran impossible : {e}"))?;
                recorder
                    .start()
                    .map_err(|e| format!("partage d'écran refusé : {e}"))?;
                // Linux: the image only, the screen's sound is not shared.
                let _ = audio;
                while !stop.load(Relaxed) {
                    match frames.recv_timeout(Duration::from_millis(100)) {
                        Ok(f) => video.push(&f.raw, f.width, f.height),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                let _ = recorder.stop();
                Ok(())
            }
        })
    }

    /// xcap's recorders (DXGI duplication), one per screen, made once and kept: the thread of
    /// one never ends and holds its screen, so a second one for the same screen fails
    /// ("Paramètre incorrect").
    #[cfg(windows)]
    type Recorder = (u32, xcap::VideoRecorder, std::sync::mpsc::Receiver<xcap::Frame>);
    #[cfg(windows)]
    static RECORDERS: Mutex<Vec<Recorder>> = Mutex::new(Vec::new());

    /// A screen on Windows: DXGI's images as the screen changes, GDI's (one at a time) while
    /// DXGI says nothing, and instead of it when it cannot start; the sound of all but sight.
    #[cfg(windows)]
    fn windows_screen(
        monitor: &xcap::Monitor,
        q: Quality,
        video: &mut VideoOut,
        audio: Option<AudioOut>,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        let id = monitor.id().map_err(|e| format!("partage d'écran impossible : {e}"))?;
        let kept = {
            let mut all = RECORDERS.lock().unwrap();
            all.iter().position(|r| r.0 == id).map(|at| all.swap_remove(at))
        };
        let recorder = match kept {
            Some((_, r, frames)) => Ok((r, frames)),
            None => monitor.video_recorder().map_err(|e| e.to_string()),
        }
        .and_then(|(r, frames)| r.start().map(|()| (r, frames)).map_err(|e| e.to_string()));
        let grab = || monitor.capture_image().map_err(|e| format!("partage d'écran impossible : {e}"));
        std::thread::scope(|scope| {
            if let Some(a) = audio {
                scope.spawn(move || windows_sound(a, stop, std::process::id(), false));
            }
            let shared = match recorder {
                Ok((r, frames)) => {
                    let alive = duplicated(stop, q.fps, video, &frames, grab);
                    let _ = r.stop();
                    // A dead one let go (its screen with it): the next share makes a new one.
                    if alive {
                        RECORDERS.lock().unwrap().push((id, r, frames));
                    }
                    Ok(())
                }
                Err(e) => {
                    eprintln!("partage d'écran : {e} ; image par image");
                    poll(stop, q.fps, video, grab)
                }
            };
            stop.store(true, Relaxed); // the image ended by itself: the sound's thread too
            shared
        })
    }

    /// DXGI's images until stopped. DXGI sends none while the screen stays still (the others
    /// would lose its picture, a newcomer would get none), nor ever again once it lost the
    /// screen (UAC, lock screen, a game in full screen): after 1 s without any, GDI's image
    /// each second, and at the frame rate once the screen changes without DXGI (dead: false).
    #[cfg(windows)]
    fn duplicated(
        stop: &AtomicBool,
        fps: u32,
        video: &mut VideoOut,
        frames: &std::sync::mpsc::Receiver<xcap::Frame>,
        grab: impl Fn() -> Result<xcap::image::RgbaImage, String>,
    ) -> bool {
        use std::time::Instant;
        let every = Duration::from_secs(1) / fps.max(1);
        let (mut alive, mut last, mut taken) = (true, Instant::now(), Instant::now());
        let mut previous: Option<Vec<u8>> = None;
        while !stop.load(Relaxed) {
            match frames.recv_timeout(if alive { Duration::from_millis(100) } else { every }) {
                Ok(f) => {
                    video.push(&f.raw, f.width, f.height);
                    (alive, last, previous) = (true, Instant::now(), None);
                }
                Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) => {
                    let due = if alive { Duration::from_secs(1) } else { every };
                    if last.elapsed() < Duration::from_secs(1) || taken.elapsed() < due {
                        continue;
                    }
                    taken = Instant::now();
                    let Ok(shot) = grab() else { continue }; // the secure desktop: none to take
                    if previous.as_deref().is_some_and(|p| p != shot.as_raw().as_slice()) {
                        alive = false;
                    }
                    video.push(shot.as_raw(), shot.width(), shot.height());
                    previous = Some(shot.into_raw());
                }
            }
        }
        alive
    }

    /// What process `pid` and its children play (`include`), or everything else (sight's own
    /// sound left out of a screen), 48 kHz stereo.
    #[cfg(windows)]
    fn windows_sound(mut out: AudioOut, stop: &AtomicBool, pid: u32, include: bool) {
        use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat, initialize_mta};
        let mut run = || -> Result<(), Box<dyn std::error::Error>> {
            initialize_mta().ok()?;
            let format = WaveFormat::new(32, 32, &SampleType::Float, 48_000, 2, None);
            let mut client =
                AudioClient::new_application_loopback_client(pid, include)?;
            let mode = StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: 0,
            };
            client.initialize_client(&format, &Direction::Capture, &mode)?;
            let event = client.set_get_eventhandle()?;
            let capture = client.get_audiocaptureclient()?;
            let mut bytes = std::collections::VecDeque::new();
            client.start_stream()?;
            while !stop.load(Relaxed) {
                if event.wait_for_event(100).is_err() {
                    continue; // nothing played for 100 ms
                }
                capture.read_from_device_to_deque(&mut bytes)?;
                let (a, b) = bytes.as_slices();
                let samples: Vec<f32> = (a.iter().chain(b).copied().collect::<Vec<u8>>())
                    .chunks_exact(4)
                    .map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
                    .collect();
                bytes.clear();
                out.push(&samples, 2, 48_000);
            }
            client.stop_stream()?;
            Ok(())
        };
        if let Err(e) = run() {
            eprintln!("son de l'écran partagé : {e}"); // the image goes on without it
        }
    }
}
