//! Appli de bureau (Windows, macOS) : la même `Session` que le client terminal, dans une fenêtre.
//! La voix ne passe jamais par l'interface : elle lit seulement le niveau du micro 20 fois par seconde.
#![cfg_attr(windows, windows_subsystem = "windows")]

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, DeviceId};
use gpui::{
    Animation, AnimationExt, App, Application, Bounds, Context, Entity, FocusHandle, FontWeight, Hsla,
    KeyDownEvent, ScrollHandle, SharedString, Task, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, ease_out_quint, point, prelude::*,
    pulsating_between, px, relative, size, svg, WindowAppearance,
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    f32::consts::TAU,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};
use sight::{
    CHAT_TEXT, ChatLine, NAME_MAX, Person, Session, clean_name, default_device, level_pos,
    parse_invite,
};

/// Intel Macs: the Swift bridges of ScreenCaptureKit ask for libswiftCompatibility56, which
/// macOS 27's developer tools only ship for ARM. It only patches Swift runtimes older than macOS
/// 12.3, the oldest the app runs on: the symbol that pulls it in is enough.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[unsafe(export_name = "_swift_FORCE_LOAD_$_swiftCompatibility56")]
pub static SWIFT_COMPATIBILITY_56: u8 = 0;

mod chat;
mod player;
mod update;
mod video;
mod input;
use video::{FPS, SIZES, Sending, SharePanel, Stage, choice, share_quality};
use sight::video::{Kind, Quality};

const BG: u32 = 0x0F1316;
/// The sidebar, a shade lighter than the stage.
const SIDEBAR: u32 = 0x141A1E;
const SURFACE: u32 = 0x1A2025;
const LINE: u32 = 0x2A3239;
/// Under the pointer: a button whose resting colour is LINE.
const HOVER: u32 = 0x36404A;
const TEXT: u32 = 0xE9EDF0;
const MUTED: u32 = 0x8B959E;
const VOICE: u32 = 0x4CD6A8;
const IDLE: u32 = 0x56616B;
const HANGUP: u32 = 0xE5534B;
/// A fair connection, between VOICE (good) and HANGUP (poor).
const WARN: u32 = 0xF0B03C;

/// The colours above are the dark theme's. With the system in light mode, each one draws as
/// its light counterpart (the main window reads the mode at each draw).
static LIGHT: AtomicBool = AtomicBool::new(false);

fn themed(c: u32) -> u32 {
    if !LIGHT.load(Relaxed) {
        return c;
    }
    match c {
        BG => 0xF2F3F5,
        SIDEBAR => 0xFAFAFB,
        SURFACE => 0xE6E8EB,
        LINE => 0xD7DBDF,
        HOVER => 0xC9CED3,
        TEXT => 0x1B2126,
        MUTED => 0x5D6871,
        // Darker: white text on it stays readable, and so does it as text on white.
        VOICE => 0x0B8A66,
        IDLE => 0x8E98A1,
        HANGUP => 0xD63B33,
        WARN => 0xB7791F,
        c => c,
    }
}

/// GPUI's `rgb` and `rgba`, in the system's theme.
fn rgb(c: u32) -> gpui::Rgba {
    gpui::rgb(themed(c))
}

fn rgba(c: u32) -> gpui::Rgba {
    gpui::rgba(themed(c >> 8) << 8 | c & 0xFF)
}
/// Corner radius of fields, lists and buttons (discs and switches are fully round).
const RADIUS: f32 = 8.;
const TILE_RADIUS: f32 = 12.;
/// The main window's layout: the sidebar's width, the stage's margin, the call buttons' height.
const SIDEBAR_W: f32 = 320.;
const CHAT_W: f32 = 320.;
const STAGE_PAD: f32 = 20.;
const CONTROLS_H: f32 = 116.;

/// Motion, a few things only: a switch's thumb, a panel or an enlarged tile coming in, the
/// pulse of a connection on its way, the chat and the sidebar sliding in and out (a spring,
/// see Panel). Leaving is instant otherwise (GPUI does not keep a removed element: a panel
/// stays drawn while it slides out).
const DUR_FAST: Duration = Duration::from_millis(150);
const DUR_BASE: Duration = Duration::from_millis(220);
const PULSE: Duration = Duration::from_millis(1200);
/// The panels' spring (chat, sidebar): how fast they get there (s), like Apple's drawers.
const PANEL_RESPONSE: f32 = 0.3;

/// Threshold in dB (-60..0), -40 dB = RMS 0.01, the terminal client's default.
const DEFAULT_DB: i32 = -40;

struct Sight {
    invite: String,
    /// Shown to the others; typed in the "Ton nom" field.
    name: String,
    name_focus: FocusHandle,
    /// The text being composed in the focused field (a dead key's ^), in bytes (see input).
    marked: Option<std::ops::Range<usize>>,
    /// Always-on-top list of who talks, during calls (setting saved).
    overlay_on: bool,
    overlay: Option<WindowHandle<Overlay>>,
    /// Opacity of the overlay's background, in % (setting saved): the names stay readable.
    overlay_opacity: u8,
    /// Mic processing, each a latency cost (settings saved): noise reduction, echo cancellation.
    denoise: bool,
    unecho: bool,
    threshold_db: i32,
    /// Device lists as shown, "Par défaut (…)" first (id None). Read once per refresh, not per
    /// frame: naming a device is a system call (several per device on Windows).
    mics: Vec<(Option<DeviceId>, String)>,
    outs: Vec<(Option<DeviceId>, String)>,
    /// None = system default.
    mic: Option<DeviceId>,
    out: Option<DeviceId>,
    /// The device list unfolded, if any: Some(true) the mics, Some(false) the outputs.
    open_list: Option<bool>,
    session: Option<Session>,
    /// Our camera and our screen while we send them.
    camera: Option<Sending>,
    screen: Option<Sending>,
    /// The screen sharing panel, while open; the size and frame rate picked (saved).
    share_panel: Option<SharePanel>,
    share_size: usize,
    share_fps: u32,
    /// The screen's sound shared with it (saved).
    share_sound: bool,
    /// Each player's volume by name, 0 to MAX_VOLUME (saved): set again at every call.
    volumes: HashMap<String, f32>,
    /// Players we do not play, by name (saved): set again at every call.
    silenced: HashSet<String>,
    /// When a click outside closed the share panel: that click on Écran must not open it again.
    share_closed: Option<Instant>,
    /// The player whose volume shows under their row (a right click on it).
    volume_menu: Option<String>,
    /// The call's grid (players, cameras, screens), during a call.
    stage: Option<Entity<Stage>>,
    /// The call's chat as received, the message being typed, its field, and the list's scroll.
    chat: Vec<ChatLine>,
    draft: String,
    draft_focus: FocusHandle,
    chat_scroll: ScrollHandle,
    /// The chat beside the call (shown or not: setting saved), and how many messages were
    /// there when it last showed: the others count as unread on its button.
    chat_panel: Panel,
    chat_seen: usize,
    /// The chat's `chat_version` last taken.
    chat_version: u64,
    /// The message being answered (number, author, its start), the one whose reactions are
    /// offered, others' images fetched to show them, our failed sends dismissed.
    replying: Option<(u32, String, String)>,
    picking: Option<u32>,
    /// Our message being changed (its new text in `draft`), and the one a click on its bin
    /// would take back (the first click only asks).
    editing_msg: Option<u32>,
    deleting: Option<u32>,
    /// The weak connection banner, dismissed then: not offered again for 5 minutes.
    trouble_dismissed: Option<Instant>,
    /// Our messages whose link preview was looked for (by number): once each.
    previewed: HashSet<(u32, String)>,
    /// Every emoji, open on a message; the last used, first offered (saved); images pasted.
    picker: Option<chat::Picker>,
    recent_emojis: Vec<String>,
    pasted: u32,
    previews: HashMap<[u8; 8], PathBuf>,
    dismissed: HashSet<[u8; 8]>,
    /// A newer release, once checked, and whether it is being installed.
    update: Option<String>,
    updating: bool,
    /// The sidebar: the call's players and the settings (shown or not: setting saved).
    side_panel: Panel,
    /// Light, dark or as the system (setting saved).
    theme: Theme,
    /// The switch clicked last, and when: its thumb slides then, not when the sidebar opens.
    switched: Option<(&'static str, Instant)>,
    connecting: bool,
    status: (String, u32),
    /// Mic level on the -60..0 dB bar (0..1), smoothed like the Android meter.
    level: f32,
    _tick: Task<()>,
    /// The chat's videos: their first image, and the one playing in its bubble.
    videos: player::Videos,
}

impl Sight {
    fn new(cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        });
        let saved = load();
        let mut app = Sight {
            invite: saved.first().cloned().unwrap_or_default(),
            name: saved.get(4).cloned().unwrap_or_default(),
            name_focus: cx.focus_handle(),
            marked: None,
            overlay_on: saved.get(5).is_none_or(|s| s != "0"),
            overlay: None,
            overlay_opacity: saved.get(11).and_then(|s| s.parse().ok()).unwrap_or(85),
            denoise: saved.get(6).is_none_or(|s| s != "0"),
            unecho: saved.get(7).is_some_and(|s| s == "1"),
            threshold_db: saved
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(DEFAULT_DB),
            mics: vec![],
            outs: vec![],
            mic: saved.get(2).and_then(|s| s.parse().ok()),
            out: saved.get(3).and_then(|s| s.parse().ok()),
            open_list: None,
            session: None,
            camera: None,
            screen: None,
            share_panel: None,
            share_size: saved.get(8).and_then(|s| s.parse().ok()).unwrap_or(0),
            share_fps: saved.get(9).and_then(|s| s.parse().ok()).unwrap_or(30),
            share_sound: saved.get(10).is_none_or(|s| s != "0"),
            volume_menu: None,
            share_closed: None,
            volumes: (saved.get(12).map(String::as_str).unwrap_or(""))
                .split('\t')
                .collect::<Vec<_>>()
                .chunks_exact(2)
                .filter_map(|nv| Some((nv[0].to_string(), nv[1].parse().ok()?)))
                .collect(),
            silenced: (saved.get(17).map(String::as_str).unwrap_or(""))
                .split('\t')
                .filter(|n| !n.is_empty())
                .map(String::from)
                .collect(),
            stage: None,
            chat: Vec::new(),
            draft: String::new(),
            draft_focus: cx.focus_handle(),
            chat_scroll: ScrollHandle::new(),
            chat_panel: Panel::new(saved.get(13).is_none_or(|s| s != "0"), CHAT_W),
            chat_seen: 0,
            chat_version: 0,
            replying: None,
            picking: None,
            editing_msg: None,
            deleting: None,
            trouble_dismissed: None,
            previewed: HashSet::new(),
            picker: None,
            // Saved newest first: used again oldest first, they come back in the same order.
            recent_emojis: (saved.get(16).map(String::as_str).unwrap_or("").split_whitespace().rev())
                .fold(sight::REACTIONS.map(String::from).to_vec(), |r, e| sight::used_emoji(&r, e)),
            pasted: 0,
            previews: HashMap::new(),
            dismissed: HashSet::new(),
            update: None,
            updating: false,
            side_panel: Panel::new(saved.get(15).is_none_or(|s| s != "0"), SIDEBAR_W),
            theme: match saved.get(14).map(String::as_str) {
                Some("1") => Theme::Light,
                Some("2") => Theme::Dark,
                _ => Theme::System,
            },
            switched: None,
            connecting: false,
            status: (String::new(), MUTED),
            level: 0.0,
            _tick: tick,
            videos: player::Videos::default(),
        };
        app.refresh_devices();
        update::clean();
        let _ = std::fs::remove_dir_all(chat::preview_dir());
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async { update::check() }).await;
            let _ = this.update(cx, |this, cx| {
                this.update = found;
                cx.notify();
            });
        })
        .detach();
        app
    }

    /// Downloads the new version while the call goes on, then hangs up and starts it.
    fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(tag) = self.update.clone().filter(|_| !self.updating) else { return };
        self.updating = true;
        cx.spawn(async move |this, cx| {
            let staged = cx.background_executor().spawn(async move { update::prepare(&tag) }).await;
            let _ = this.update(cx, |this, cx| {
                this.updating = false;
                // The others hear us leave, then the new version starts.
                let failed = staged.and_then(|s| {
                    this.hang_up();
                    update::swap(s)
                });
                if let Err(e) = failed {
                    this.status = (format!("Mise à jour impossible : {e}"), HANGUP);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// In the sidebar while a newer version is out.
    fn update_view(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let tag = self.update.as_ref()?;
        let label = if self.updating { "Installation…" } else { "Installer" };
        Some(
            div()
                .mt_4()
                .p_3()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(RADIUS))
                .bg(rgb(SURFACE))
                .border_1()
                .border_color(rgb(VOICE))
                .child(
                    // min_w 0: the text wraps instead of pushing the button out of the card.
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_sm()
                        .child(format!("Version {tag} disponible"))
                        .child(div().text_xs().text_color(rgb(MUTED)).child("Téléchargée pendant l'appel, puis sight redémarre.")),
                )
                .child(
                    small_button("update", label)
                        .flex_none()
                        .on_click(cx.listener(|this, _, _, cx| this.install_update(cx))),
                ),
        )
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.sync_overlay(cx); // the one place: after joining, hanging up or toggling it
        self.sync_video(cx);
        let Some(s) = &mut self.session else { return };
        if s.lost() {
            self.hang_up();
            self.status = (
                "Le serveur ne répond plus (nouvelle invitation ?)".into(),
                HANGUP,
            );
        } else {
            self.level = level_pos(s.take_level()).max(self.level * 0.85); // jumps up, falls back smoothly
            let version = s.chat_version();
            if version != self.chat_version {
                self.chat_version = version;
                let s = self.session.take().unwrap();
                self.chat_changed(&s);
                self.session = Some(s);
                self.preview_links(cx);
            }
            let Some(s) = &mut self.session else { return };
            let switched = [true, false].map(|input| s.recover(input).map(|d| (input, d)));
            for (input, dev) in switched.into_iter().flatten() {
                self.recovered(input, dev);
            }
        }
        cx.notify();
    }

    /// The session moved a dead stream to `dev`: show it as the selection. Not saved here: unless
    /// another setting changes meanwhile, the chosen headset is used again at the next launch.
    fn recovered(&mut self, input: bool, dev: Device) {
        self.refresh_devices();
        let default = default_device(input).and_then(|d| d.id().ok());
        let shown = dev.id().ok().filter(|id| default.as_ref() != Some(id));
        let what = if input { "Micro" } else { "Sortie audio" };
        if input {
            self.mic = shown;
        } else {
            self.out = shown;
        }
        self.status = (format!("{what} indisponible : passage sur {dev}."), MUTED);
    }

    fn refresh_devices(&mut self) {
        let host = cpal::default_host();
        let rows = |default: Option<Device>, devices: Option<Vec<Device>>| {
            let default = default.map_or("Par défaut".into(), |d| format!("Par défaut ({d})"));
            let mut rows = vec![(None, default)];
            rows.extend(
                devices
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|d| Some((Some(d.id().ok()?), d.to_string()))),
            );
            rows
        };
        self.mics = rows(
            host.default_input_device(),
            host.input_devices().ok().map(Iterator::collect),
        );
        self.outs = rows(
            host.default_output_device(),
            host.output_devices().ok().map(Iterator::collect),
        );
    }

    fn threshold(&self) -> f32 {
        10f32.powf(self.threshold_db as f32 / 20.0)
    }

    /// The chosen device, or the system default if it is unplugged or none was chosen.
    fn device(&self, input: bool) -> Option<Device> {
        let id = if input { &self.mic } else { &self.out };
        id.as_ref()
            .and_then(|id| cpal::default_host().device_by_id(id))
            .or_else(|| default_device(input))
    }

    fn save(&self) {
        let id = |d: &Option<DeviceId>| d.as_ref().map(|d| d.to_string()).unwrap_or_default();
        save(&[
            self.invite.clone(),
            self.threshold_db.to_string(),
            id(&self.mic),
            id(&self.out),
            self.name.clone(),
            (self.overlay_on as u8).to_string(),
            (self.denoise as u8).to_string(),
            (self.unecho as u8).to_string(),
            self.share_size.to_string(),
            self.share_fps.to_string(),
            (self.share_sound as u8).to_string(),
            self.overlay_opacity.to_string(),
            // Names have no tab (`clean_name`): name, volume, name, volume…
            (self.volumes.iter())
                .map(|(name, v)| format!("{name}\t{v}"))
                .collect::<Vec<_>>()
                .join("\t"),
            (self.chat_panel.open as u8).to_string(),
            (self.theme as u8).to_string(),
            (self.side_panel.open as u8).to_string(),
            self.recent_emojis.join(" "),
            self.silenced.iter().cloned().collect::<Vec<_>>().join("\t"),
        ]);
    }

    /// Applies the mic processing switches to the call, if any, and saves them.
    fn apply_processing(&self) {
        if let Some(s) = &self.session {
            s.set_noise_reduction(self.denoise);
            s.set_echo_cancellation(self.unecho);
        }
        self.save();
    }

    /// The name field: GPUI has no text input, so typed characters arrive as key presses.
    /// (See `typed`.)
    fn type_name(&mut self, ev: &KeyDownEvent) {
        let k = &ev.keystroke;
        if k.key == "backspace" && (k.modifiers.control || k.modifiers.alt) {
            pop_word(&mut self.name);
        } else if k.key == "backspace" {
            self.name.pop();
        }
        self.save();
    }

    /// Starts or stops our camera.
    fn toggle_camera(&mut self) {
        if self.camera.take().is_some() {
            return;
        }
        let Some(s) = &self.session else { return };
        match s.video_out(Kind::Camera, Quality::CAMERA) {
            Ok(out) => {
                let preview = out.preview();
                let capture = sight::capture::camera(out);
                self.camera = Some(Sending { capture, preview });
            }
            Err(e) => self.status = (format!("Caméra impossible : {e}"), HANGUP),
        }
    }

    /// Shares the screen picked in the panel, at the size and frame rate picked.
    fn start_share(&mut self) {
        let (Some(s), Some(panel)) = (&self.session, self.share_panel.take()) else {
            return;
        };
        self.save();
        let quality = share_quality(self.share_size, self.share_fps);
        match s.video_out(Kind::Screen, quality) {
            Ok(out) => {
                let preview = out.preview();
                let sound = (self.share_sound && !cfg!(target_os = "linux")).then(|| s.screen_audio().ok()).flatten();
                let capture = match panel.window {
                    Some(id) => sight::capture::window(id, quality, out, sound),
                    None => sight::capture::screen(panel.screen, quality, out, sound),
                };
                self.screen = Some(Sending { capture, preview });
            }
            Err(e) => self.status = (format!("Partage d'écran impossible : {e}"), HANGUP),
        }
    }

    /// Our videos stopped on their own (camera taken, sharing stopped from the system), and
    /// what the stage shows.
    fn sync_video(&mut self, cx: &mut Context<Self>) {
        for (slot, what) in [
            (&mut self.camera, "Caméra arrêtée"),
            (&mut self.screen, "Partage d'écran arrêté"),
        ] {
            let Some(v) = slot.as_ref().filter(|v| v.capture.ended()) else {
                continue;
            };
            // An error is the player's to read; a stop they made themselves (system control) is not.
            if let Some(e) = v.capture.error.lock().unwrap().clone() {
                self.status = (format!("{what} : {e}"), HANGUP);
            }
            *slot = None;
        }
        let Some(s) = &self.session else {
            self.stage = None;
            return;
        };
        let mine: Vec<_> = [(Kind::Camera, &self.camera), (Kind::Screen, &self.screen)]
            .into_iter()
            .filter_map(|(kind, v)| Some((kind, v.as_ref()?.preview.clone())))
            .collect();
        let people = s.people();
        let feed = s.video_feed();
        let stage = (self.stage).get_or_insert_with(|| cx.new(|cx| Stage::new(feed, cx)));
        stage.update(cx, |stage, _| {
            stage.people = people;
            stage.mine = mine;
        });
    }

    /// The screen sharing panel: which screen or window, what size, how many images a second.
    /// Within `room` (the stage's width and height): it scrolls when the window is small.
    fn share_view(&self, panel: &SharePanel, room: (f32, f32), cx: &mut Context<Self>) -> impl IntoElement {
        let quality = share_quality(self.share_size, self.share_fps);
        let mbits = quality.bitrate() as f32 / 1e6;
        let row = |title: &'static str| {
            div()
                .mt_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(rgb(MUTED)).child(title))
        };
        let one_window = panel.window.is_some();
        let screens = (panel.screens.iter().enumerate()).map(|(i, sc)| {
            choice(
                SharedString::from(format!("screen-{i}")),
                format!("{} ({}×{})", sc.name, sc.width, sc.height),
                i == panel.screen,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(p) = &mut this.share_panel {
                    p.screen = i;
                }
                cx.notify();
            }))
        });
        let windows = (panel.windows.iter().enumerate()).map(|(i, w)| {
            let id = w.id;
            choice(SharedString::from(format!("window-{i}")), w.name.clone(), panel.window == Some(id))
                .flex_none()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = &mut this.share_panel {
                        p.window = Some(id);
                    }
                    cx.notify();
                }))
        });
        // Screen or window: picking "Une fenêtre" picks the first.
        let first_window = panel.windows.first().map(|w| w.id);
        let source = [("Écran entier", None), ("Une fenêtre", first_window)].into_iter().enumerate().map(
            |(i, (label, window))| {
                choice(SharedString::from(format!("source-{i}")), label.to_string(), (i == 1) == one_window)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = &mut this.share_panel {
                            p.window = window;
                        }
                        cx.notify();
                    }))
            },
        );
        div()
            .id("share-panel")
            .w(px(440f32.min(room.0 - 16.)))
            .max_h(px(room.1 - 16.))
            .overflow_y_scroll()
            .p_5()
            .rounded(px(TILE_RADIUS))
            .bg(rgb(SIDEBAR))
            .border_1()
            .border_color(rgb(LINE))
            .shadow_lg()
            .occlude() // clicks stay on the panel, not the tiles under it
            // A click elsewhere closes it, like a menu.
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.share_panel.take().is_some() {
                    this.share_closed = Some(Instant::now());
                }
                cx.notify();
            }))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Partager l'écran"),
            )
            .when(!panel.windows.is_empty(), |d| {
                d.child(row("Quoi").child(div().flex().gap_2().children(source)))
            })
            .when(!one_window && panel.screens.len() > 1, |d| {
                d.child(row("Écran").child(div().flex().flex_wrap().gap_2().children(screens)))
            })
            .when(one_window, |d| {
                d.child(
                    row("Fenêtre").child(
                        div()
                            .id("share-windows")
                            .max_h(px(140.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(windows),
                    ),
                )
            })
            .child(row("Qualité").child(div().flex().flex_wrap().gap_2().children(
                SIZES.iter().enumerate().map(|(i, (label, _, _))| {
                    choice(
                        SharedString::from(format!("size-{i}")),
                        label.to_string(),
                        i == self.share_size,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.share_size = i;
                        cx.notify();
                    }))
                }),
            )))
            .child(
                row("Images par seconde").child(div().flex().gap_2().children(FPS.iter().map(
                    |&fps| {
                        choice(
                            SharedString::from(format!("fps-{fps}")),
                            fps.to_string(),
                            fps == self.share_fps,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.share_fps = fps;
                            cx.notify();
                        }))
                    },
                ))),
            )
            // Linux: no capture of the sound (see capture.rs), so no switch for it.
            .when(!cfg!(target_os = "linux"), |d| {
                d.child(
                    self.switch_row(
                        "share-sound",
                        match one_window {
                            true => ("Partager aussi le son", "Celui de cette appli seulement."),
                            false => ("Partager aussi le son", "Le jeu, une vidéo… sans les voix de l'appel."),
                        },
                        self.share_sound,
                        cx,
                        |this| this.share_sound = !this.share_sound,
                    )
                    .mt_2(),
                )
            })
            .child(div().mt_1().text_xs().text_color(rgb(MUTED)).child(format!(
                    "Jusqu'à {} Mbit/s envoyés pendant le partage.",
                    format!("{:.1}", mbits + if self.share_sound && !cfg!(target_os = "linux") { 0.064 } else { 0.0 })
                        .replace('.', ",")
                )))
            .child(
                div()
                    .mt_3()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .id("share-go")
                            .flex_1()
                            .h(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS))
                            .bg(rgb(VOICE))
                            .text_color(rgb(BG))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .active(|s| s.opacity(0.8))
                            .child("Partager")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_share();
                                cx.notify();
                            })),
                    )
                    .child(small_button("share-cancel", "Annuler").h(px(36.)).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.share_panel = None;
                            cx.notify();
                        }),
                    )),
            )
            // Comes in: fades up from 8 px lower, its holder being pinned by the bottom (each
            // opening is a new element, so it plays again).
            .with_animation(
                "share-panel-in",
                Animation::new(DUR_BASE).with_easing(ease_out_quint()),
                |d, t| d.opacity(t).mb(px(-8. * (1. - t))),
            )
    }

    /// Opens, refreshes or closes the overlay to match the call and the setting. The overlay
    /// gets its rows from here: reading this view from its own window would panic in GPUI.
    fn sync_overlay(&mut self, cx: &mut Context<Self>) {
        let people = (self.session.as_ref())
            .filter(|_| self.overlay_on)
            .map(|s| s.people());
        match (&self.overlay, people) {
            (None, Some(people)) => self.overlay = open_overlay(people, self.overlay_opacity, cx),
            (Some(w), Some(people)) => {
                let opacity = self.overlay_opacity;
                let _ = w.update(cx, |o, _, cx| {
                    o.people = people;
                    o.opacity = opacity;
                    cx.notify();
                });
            }
            (Some(w), None) => {
                let _ = w.update(cx, |_, window, _| window.remove_window());
                self.overlay = None;
            }
            (None, None) => {}
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let text = cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .unwrap_or_default();
        // The invite alone: copied from a message, it may come with words and line breaks
        // around it, which would also shift every line of the settings file.
        if let Some(invite) = find_invite(&text) {
            self.invite = invite.to_string();
            self.status = (String::new(), MUTED);
            self.save();
        } else {
            self.status = (
                "Le presse-papiers ne contient pas d'invitation (ip:port/clé).".into(),
                HANGUP,
            );
        }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.invite.is_empty() {
            self.status = ("Colle d'abord l'invitation.".into(), HANGUP);
            return;
        }
        let Some(name) = clean_name(&self.name) else {
            self.status = ("Écris d'abord ton nom.".into(), HANGUP);
            return;
        };
        self.refresh_devices();
        let (Some(mic), Some(out)) = (self.device(true), self.device(false)) else {
            self.status = ("Aucun micro ou aucune sortie audio.".into(), HANGUP);
            return;
        };
        self.connecting = true;
        self.status = ("Connexion…".into(), MUTED);
        let (invite, threshold) = (self.invite.clone(), self.threshold());
        let (asked_mic, asked_out) = (self.mic.clone(), self.out.clone());
        // Blocks up to 5 s (handshake): off the UI thread.
        let start = cx.background_executor().spawn(async move {
            Session::start(&invite, &name, &mic, &out, threshold).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = start.await;
            this.update(cx, |this, cx| {
                this.connecting = false;
                match result {
                    Ok(s) => {
                        // The threshold may have changed while connecting.
                        s.set_threshold(this.threshold());
                        for (name, v) in &this.volumes {
                            s.set_volume(name, *v);
                        }
                        for name in &this.silenced {
                            s.set_silenced(name, true);
                        }
                        this.session = Some(s);
                        this.previewed.clear(); // a new call numbers its messages from 0
                        this.apply_processing();
                        this.status = (String::new(), MUTED);
                        // So may the devices: switch to the ones picked meanwhile.
                        if this.mic != asked_mic {
                            this.pick(true, this.mic.clone());
                        }
                        if this.out != asked_out {
                            this.pick(false, this.out.clone());
                        }
                    }
                    Err(e) => this.status = (e, HANGUP),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn hang_up(&mut self) {
        // Captures first: they feed the call's video.
        self.camera = None;
        self.screen = None;
        self.share_panel = None;
        self.session = None;
        self.chat.clear(); // kept only during the call
        self.chat_seen = 0;
        self.chat_version = 0;
        (self.replying, self.picking, self.picker) = (None, None, None);
        // Numbers of this call's messages: in the next, Enter would edit another one.
        (self.editing_msg, self.deleting) = (None, None);
        (self.volume_menu, self.marked) = (None, None);
        // Its file is in the previews' folder: closed before the folder goes.
        self.videos.stop_now();
        self.previews.clear();
        self.dismissed.clear();
        let _ = std::fs::remove_dir_all(chat::preview_dir());
        self.draft.clear();
        self.level = 0.0;
        self.status = (String::new(), MUTED);
    }

    fn pick(&mut self, input: bool, id: Option<DeviceId>) {
        let slot = if input { &mut self.mic } else { &mut self.out };
        let before = std::mem::replace(slot, id);
        if let (Some(dev), Some(s)) = (self.device(input), &mut self.session) {
            let r = if input {
                s.set_mic(&dev)
            } else {
                s.set_output(&dev)
            };
            self.status = match r {
                Ok(()) => (String::new(), MUTED),
                Err(e) => {
                    // Not shown as picked, nor saved: the call goes on with the one before.
                    *(if input { &mut self.mic } else { &mut self.out }) = before;
                    (format!("{e} (rien n'a changé)"), HANGUP)
                }
            };
        }
        self.save();
    }

    fn set_threshold(&mut self, db: i32) {
        self.threshold_db = db.clamp(-60, 0);
        if let Some(s) = &self.session {
            s.set_threshold(self.threshold());
        }
        self.save();
    }

    /// A device picker: the device in use, and the whole list once opened.
    fn device_select(&self, input: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (rows, chosen) = if input {
            (&self.mics, &self.mic)
        } else {
            (&self.outs, &self.out)
        };
        // An unplugged choice falls back to the default: show the default as selected then.
        let selected = rows
            .iter()
            .position(|(id, _)| id.is_some() && id == chosen)
            .unwrap_or(0);
        let open = self.open_list == Some(input);
        let current = rows.get(selected).map(|r| r.1.clone()).unwrap_or_default();
        div()
            .flex()
            .flex_col()
            // Open, it closes on a click anywhere else (its own button toggles it).
            .when(open, |d| {
                d.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.open_list = None;
                    cx.notify();
                }))
            })
            .child(
                div()
                    .id(if input { "mic-select" } else { "out-select" })
                    .h(px(36.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(RADIUS))
                    .bg(rgb(SURFACE))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(LINE)))
                    .child(div().flex_1().text_sm().truncate().child(current))
                    .child(icon(
                        if open { "chevron-up" } else { "chevron-down" },
                        16.,
                        MUTED,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let opening = this.open_list != Some(input);
                        this.open_list = opening.then_some(input);
                        if opening {
                            this.refresh_devices(); // a headset plugged in meanwhile shows up
                        }
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .mt_1()
                        .p_1()
                        .rounded(px(RADIUS))
                        .bg(rgb(SURFACE))
                        .flex()
                        .flex_col()
                        .children(rows.iter().cloned().enumerate().map(|(i, (id, name))| {
                            let on = i == selected;
                            div()
                                .id(SharedString::from(format!("{input}-{i}")))
                                .h(px(32.))
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_2()
                                .rounded(px(RADIUS - 2.))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(LINE)))
                                .text_sm()
                                .text_color(rgb(if on { TEXT } else { MUTED }))
                                .child(
                                    div()
                                        .w(px(16.))
                                        .flex_none()
                                        .when(on, |d| d.child(icon("check", 14., VOICE))),
                                )
                                .child(div().flex_1().truncate().child(name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pick(input, id.clone());
                                    this.open_list = None;
                                    cx.notify();
                                }))
                        })),
                )
            })
    }

    /// "sight", and the call's state when there is one.
    fn header(&self) -> impl IntoElement {
        let state = match &self.session {
            Some(s) if s.reconnecting() => Some(("Reconnexion…", IDLE)),
            Some(_) => Some(("En appel", VOICE)),
            None if self.connecting => Some(("Connexion…", IDLE)),
            None => None,
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_xl().font_weight(FontWeight::BOLD).child("sight"))
            .when_some(state, |d, (text, color)| {
                let dot = div().size(px(8.)).rounded_full().bg(rgb(color));
                // Up to 5 s of handshake: the dot breathes meanwhile, so the wait shows it goes on.
                let dot = if color == IDLE {
                    dot.with_animation(
                        "pending",
                        Animation::new(PULSE).repeat().with_easing(pulsating_between(0.3, 1.)),
                        |d, t| d.opacity(t),
                    )
                    .into_any_element()
                } else {
                    dot.into_any_element()
                };
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .child(dot)
                        .child(text),
                )
            })
    }

    /// Before the call: the invite, the name, and the button that joins.
    fn join_view(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.name_focus.is_focused(window);
        let busy = self.connecting;
        div()
            .w(px(400.))
            .p_6()
            .rounded(px(TILE_RADIUS + 4.))
            .bg(rgb(SIDEBAR))
            .border_1()
            .border_color(rgb(LINE))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Rejoindre l'appel"),
            )
            .child(
                div()
                    .mt_1()
                    .mb_5()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("Colle l'invitation reçue, choisis ton nom, c'est parti."),
            )
            .child(field_label("Invitation"))
            .child(
                div()
                    .h(px(40.))
                    .pl_3()
                    .pr_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(RADIUS))
                    .bg(rgb(SURFACE))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(if self.invite.is_empty() { IDLE } else { TEXT }))
                            .child(if self.invite.is_empty() {
                                "Copie l'invitation reçue, puis colle-la ici".to_string()
                            } else {
                                masked(&self.invite)
                            }),
                    )
                    .child(
                        small_button("paste", "Coller")
                            .h(px(32.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.paste(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(field_label("Ton nom, vu par les autres").mt_4())
            .child(
                div()
                    .id("name")
                    .track_focus(&self.name_focus)
                    .h(px(40.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS))
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(if editing { VOICE } else { SURFACE }))
                    .cursor_text()
                    .text_sm()
                    .text_color(rgb(if self.name.is_empty() && !editing {
                        IDLE
                    } else {
                        TEXT
                    }))
                    .child(match (self.name.as_str(), editing) {
                        (n, true) => format!("{n}|"),
                        ("", false) => "Clique pour écrire ton nom".to_string(),
                        (n, false) => n.to_string(),
                    })
                    .on_click(cx.listener(|this, _, window, _| window.focus(&this.name_focus)))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        this.type_name(ev);
                        cx.notify();
                    }))
                    .relative()
                    .child(input::text_input(&self.name_focus, cx)),
            )
            .child(
                div()
                    .id("join")
                    .mt_5()
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS))
                    .bg(rgb(if busy { LINE } else { VOICE }))
                    .text_color(rgb(if busy { MUTED } else { BG }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(!busy, |d| {
                        (d.cursor_pointer())
                            .hover(|s| s.opacity(0.92))
                            .active(|s| s.opacity(0.85))
                    })
                    .child(if busy { "Connexion…" } else { "Rejoindre" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.connecting {
                            this.connect(cx);
                            cx.notify();
                        }
                    })),
            )
            .child(self.note(None))
    }

    /// In the sidebar during the call: who is there, who talks, each one's volume.
    fn people_view(&self, s: &Session, cx: &mut Context<Self>) -> impl IntoElement {
        let people = s.people();
        let mut summary = format!("Dans l'appel · {}", s.players());
        if s.glitches() > 0 {
            summary += &format!(" · {} coupures audio", s.glitches());
        }
        div()
            .mt_6()
            .flex()
            .flex_col()
            .child(section_title(summary).mb_2())
            .children(people.iter().enumerate().map(|(i, p)| {
                let other = !p.me && !p.name.is_empty();
                let menu = other && self.volume_menu.as_ref() == Some(&p.name);
                let row = div()
                    .px_2()
                    .mx(px(-8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(RADIUS))
                    .hover(|d| d.bg(rgb(SURFACE)))
                    .child(div().flex_1().min_w(px(0.)).child(person_row(p, 32.)))
                    // Ours in words; the others' in their bars' tooltip, room for their name.
                    .when_some(p.ping.filter(|_| p.me), |d, ms| {
                        d.child(div().flex_none().text_xs().text_color(rgb(MUTED)).child(format!("{ms} ms")))
                    })
                    .child(signal_bars(("signal", i), p).tooltip({
                        let (lines, history) = (p.details(), s.history((!p.me).then_some(p.name.as_str())));
                        move |_, cx| cx.new(|_| ConnTip(lines.clone(), history.clone())).into()
                    }))
                    // Not at 100 %: how loud, the rest in the right click's menu.
                    .when(other && p.volume != 1., |d| {
                        d.child(div().flex_none().text_xs().text_color(rgb(TEXT)).child(format!("{:.0} %", p.volume * 100.)))
                    })
                    .when(other, |d| {
                        let name = p.name.clone();
                        d.child(silence_button(i, p, cx)).on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                this.volume_menu = Some(name.clone());
                                cx.notify();
                            }),
                        )
                    });
                div().child(row).when(menu, |d| {
                    d.child(
                        div()
                            .mt_1()
                            .mb_2()
                            .px_3()
                            .py_2()
                            .flex()
                            .items_center()
                            .justify_between()
                            .rounded(px(RADIUS))
                            .bg(rgb(SURFACE))
                            .border_1()
                            .border_color(rgb(LINE))
                            .text_sm()
                            .child(div().text_color(rgb(MUTED)).child("Volume pour moi"))
                            .child(volume_control(i, p, cx))
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.volume_menu = None;
                                cx.notify();
                            })),
                    )
                })
            }))
    }

    /// Under the stage (`stage_w` wide): the latest note, and the call's buttons, smaller as the
    /// stage narrows (see Size).
    fn controls(&self, s: &Session, stage_w: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, deaf) = (s.muted(), s.deafened());
        let on = |sending: bool| if sending { VOICE } else { SURFACE };
        // The bar with labels, the panels' buttons beside it and the margins: about 560 px.
        // Narrower, the labels go (named on hover); narrower still, smaller buttons, and the
        // panels' buttons above the bar instead of beside it.
        let size = match stage_w {
            w if w >= 600. => Size::Full,
            w if w >= 420. => Size::Compact,
            _ => Size::Tiny,
        };
        let compact = size != Size::Full;
        let tiny = size == Size::Tiny;
        let control = |id, icon, label, bg| control(id, icon, label, bg, size);
        div()
            .h(px(CONTROLS_H))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .pb_4()
            .child(
                self.note(
                    (s.audio_error().map(|e| format!("{e} : choisis un autre périphérique.")))
                        .or_else(|| s.version_warning()),
                )
                .mb_2(),
            )
            .child(
                // The call's buttons centered; the chat's at the right edge, by the chat and
                // away from Raccrocher. In one row, so a narrow window pushes them apart instead
                // of laying one over the other.
                div()
                    .w_full()
                    .relative()
                    .px(px(if tiny { 8. } else { STAGE_PAD }))
                    .flex()
                    .items_center()
                    // Both toggles the same width: the call's buttons between them are centered.
                    .justify_between()
                    .when(tiny, |d| d.justify_center())
                    .gap_2()
                    .child(above(tiny, true, self.side_toggle(cx)))
                    .child(
                        div()
                            .px(px(if compact { 6. } else { 12. }))
                            .pt(px(if tiny { 6. } else if compact { 8. } else { 12. }))
                            .pb(px(if tiny { 6. } else { 8. }))
                            .flex()
                            .gap(px(if tiny { 2. } else { 4. }))
                            .rounded(px(TILE_RADIUS + 6.))
                            .bg(rgb(SIDEBAR))
                            .border_1()
                            .border_color(rgb(LINE))
                            .child(
                                control(
                                    "mute",
                                    if muted { "mic-off" } else { "mic" },
                                    if muted { "Micro coupé" } else { "Micro" },
                                    if muted { HANGUP } else { SURFACE },
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(s) = &this.session {
                                        s.set_muted(!s.muted());
                                    }
                                    cx.notify();
                                })),
                            )
                            .child(
                                control(
                                    "deafen",
                                    if deaf { "headphones-off" } else { "headphones" },
                                    if deaf { "Son coupé" } else { "Son" },
                                    if deaf { HANGUP } else { SURFACE },
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(s) = &this.session {
                                        s.set_deafened(!s.deafened());
                                    }
                                    cx.notify();
                                })),
                            )
                            .child(
                                // Green while on: the label stays short.
                                control("camera", "video", "Caméra", on(self.camera.is_some()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_camera();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                control("screen", "screen-share", "Écran", on(self.screen.is_some()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        // Sharing: stops it. Else opens (or closes) the choice panel.
                                        // Its click outside the panel just closed it (see share_view).
                                        let closing = this.share_closed.take().is_some_and(|t| t.elapsed() < Duration::from_millis(500));
                                        if this.screen.take().is_none() && !closing {
                                            this.share_panel = match this.share_panel {
                                                Some(_) => None,
                                                None => Some(SharePanel {
                                                    screens: sight::capture::screens(),
                                                    screen: 0,
                                                    windows: sight::capture::windows(),
                                                    window: None,
                                                }),
                                            };
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                // Set apart from the others: a missed click on Écran must not hang up.
                                control("hang-up", "hang-up", "Raccrocher", HANGUP).ml(px(match size {
                                    Size::Full => 16.,
                                    Size::Compact => 8.,
                                    Size::Tiny => 6.,
                                })).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.hang_up();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(above(tiny, false, self.chat_toggle(cx))),
            )
    }

    /// Over the stage's top while our connection cannot keep up with the videos: offers to take
    /// the screens light and leave the cameras out, or to be left alone for 5 minutes.
    fn trouble_banner(&self, s: &Session, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let quiet = self.trouble_dismissed.is_some_and(|t| t.elapsed() < Duration::from_secs(300));
        if quiet || !s.video_feed().trouble() {
            return None;
        }
        Some(
            div().absolute().top(px(12.)).left_0().right_0().flex().justify_center().child(
                div()
                    .id("trouble")
                    .occlude()
                    .max_w(px(520.))
                    .mx_3()
                    .pl_4()
                    .pr_2()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded(px(RADIUS))
                    .bg(rgb(SIDEBAR))
                    .border_1()
                    .border_color(rgb(WARN))
                    .shadow_lg()
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child("Connexion faible : les vidéos arrivent mal. Les alléger ?"),
                    )
                    .child(small_button("trouble-light", "Alléger").on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = &this.session {
                            let feed = s.video_feed();
                            for v in feed.videos() {
                                let r = match v.kind {
                                    Kind::Screen => sight::Reception::Light,
                                    Kind::Camera => sight::Reception::Off,
                                };
                                feed.set_reception(&v.name, v.kind, r);
                            }
                        }
                        this.trouble_dismissed = Some(Instant::now());
                        cx.notify();
                    })))
                    .child(small_button("trouble-ignore", "Ignorer").on_click(cx.listener(|this, _, _, cx| {
                        this.trouble_dismissed = Some(Instant::now());
                        cx.notify();
                    }))),
            ),
        )
    }

    /// At the right edge, level with the call's buttons: shows or hides the chat, its arrow
    /// pointing where the chat will go. A tooltip names it (no label under it).
    fn chat_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // The others' messages: ours, or a note from sight, are not news.
        let news = || (self.chat[self.chat_seen.min(self.chat.len())..].iter()).filter(|l| !l.me && !l.name.is_empty());
        let unread = news().count();
        // Named in one of them: "@", in red.
        let mentioned = news().any(|l| l.mention);
        let open = self.chat_panel.open;
        let (name, tip) = match open {
            true => ("panel-right-close", "Masquer le chat"),
            false => ("panel-right-open", "Afficher le chat"),
        };
        panel_button("chat-toggle", name, tip)
                .when(!open && unread > 0, |d| d.child(badge(unread, mentioned)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.chat_panel.toggle();
                    this.chat_seen = this.chat.len();
                    this.chat_scroll.scroll_to_bottom();
                    this.save();
                    cx.notify();
                }))
    }

    /// The sidebar's button, the chat's mirror: bottom left, its arrow pointing where the
    /// sidebar will go.
    fn side_toggle(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (name, tip) = match self.side_panel.open {
            true => ("panel-left-close", "Masquer le panneau"),
            false => ("panel-left-open", "Afficher le panneau"),
        };
        panel_button("side-toggle", name, tip).on_click(cx.listener(|this, _, _, cx| {
            this.side_panel.toggle();
            this.save();
            cx.notify();
        }))
    }

    /// The latest problem or event, in red when it needs the player: `problem` (a dead device,
    /// another version in the call) before the status.
    fn note(&self, problem: Option<String>) -> gpui::Div {
        let (text, color) = match problem {
            Some(e) => (e, HANGUP),
            None => self.status.clone(),
        };
        div()
            .mt_2()
            .min_h(px(20.))
            .text_sm()
            .text_color(rgb(color))
            .child(text)
    }

    /// Devices, voice threshold and the processing switches, before and during the call, with
    /// no title (the whole sidebar hides with its button).
    fn settings_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let talking = self.session.as_ref().is_some_and(|s| s.talking());
        let tick = rgb(TEXT);
        div()
            .mt_6()
            .flex()
            .flex_col()
            .child(field_label("Micro"))
            .child(self.device_select(true, cx))
            .child(
                div()
                    .mt_3()
                    .h(px(6.))
                    .w_full()
                    .rounded_full()
                    .bg(rgb(SURFACE))
                    .relative()
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .w(relative(self.level))
                            .bg(rgb(if talking { VOICE } else { IDLE })),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-3.))
                            .h(px(12.))
                            .w(px(2.))
                            .rounded_full()
                            .bg(tick)
                            .left(relative(level_pos(self.threshold()).min(0.99))),
                    ),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .child("Seuil (le trait)"),
                    )
                    .child(stepper(
                        ["lower".into(), "raise".into()],
                        format!("{} dB", self.threshold_db),
                        TEXT,
                        [-2, 2].map(|delta| {
                            cx.listener(move |this: &mut Sight, _, _, cx| {
                                this.set_threshold(this.threshold_db + delta);
                                cx.notify();
                            })
                        }),
                    )),
            )
            .child(field_label("Sortie").mt_4())
            .child(self.device_select(false, cx))
            .child(
                div()
                    .mt_4()
                    .flex()
                    .flex_col()
                    .child(self.switch_row(
                        "denoise",
                        ("Réduction de bruit", "Ventilateur, souffle, rue. +10 ms de latence."),
                        self.denoise,
                        cx,
                        |this| {
                            this.denoise = !this.denoise;
                            this.apply_processing();
                        },
                    ))
                    .child(self.switch_row(
                        "unecho",
                        ("Annulation d'écho", "Sans casque seulement. +8 ms de latence."),
                        self.unecho,
                        cx,
                        |this| {
                            this.unecho = !this.unecho;
                            this.apply_processing();
                        },
                    ))
                    .child(self.switch_row(
                        "overlay",
                        ("Overlay en jeu", "Qui parle, en haut à gauche, par-dessus le jeu."),
                        self.overlay_on,
                        cx,
                        |this| {
                            this.overlay_on = !this.overlay_on;
                            this.save();
                        },
                    ))
                    .when(self.overlay_on, |d| d.child(self.opacity_row(cx))),
            )
            .child(field_label("Thème").mt_4())
            .child(div().flex().gap_2().children(
                [(Theme::System, "Système"), (Theme::Light, "Clair"), (Theme::Dark, "Sombre")].map(
                    |(theme, text)| {
                        choice(format!("theme-{text}").into(), text.into(), self.theme == theme)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.theme = theme;
                                this.save();
                                cx.notify();
                            }))
                    },
                ),
            ))
    }
}

impl Sight {
    /// "Opacité du fond − 85 % +": 0 (names only) to 100 %, by steps of 10.
    fn opacity_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .pb_2()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(rgb(MUTED))
            .child(div().flex_1().min_w(px(0.)).child("Opacité du fond de l'overlay"))
            .child(stepper(
                ["overlay-clearer".into(), "overlay-darker".into()],
                format!("{} %", self.overlay_opacity),
                TEXT,
                [-1, 1].map(|delta: i8| {
                    cx.listener(move |this: &mut Sight, _, _, cx| {
                        let now = (this.overlay_opacity as i8 / 10 + delta) * 10;
                        this.overlay_opacity = now.clamp(0, 100) as u8;
                        this.save();
                        cx.notify();
                    })
                }),
            ))
    }
}

/// The invite in a pasted text: the last word that is one.
fn find_invite(text: &str) -> Option<&str> {
    text.split_whitespace().rev().find(|w| parse_invite(w).is_some())
}

#[test]
fn invite_is_found_in_a_message() {
    let invite = format!("1.2.3.4:4000/{}", "ab".repeat(32));
    assert_eq!(find_invite(&format!("Invitation :\n{invite}\n")), Some(invite.as_str()));
    assert_eq!(find_invite(&invite), Some(invite.as_str()));
    assert_eq!(find_invite("salut\n1.2.3.4:4000"), None);
}

/// `1.2.3.4:4000/••••` : the key is the secret, never shown.
fn masked(invite: &str) -> String {
    match invite.rsplit_once('/') {
        Some((addr, _)) => format!("{addr}/••••••••"),
        None => String::new(),
    }
}

/// One of the icons in assets/icons, drawn in `color`.
fn icon(name: &str, size: f32, color: u32) -> impl IntoElement {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .flex_none()
        .text_color(rgb(color))
}

/// The icons, built into the executable.
struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        macro_rules! icons {
            ($($name:literal),*) => {
                match path {
                    $(concat!("icons/", $name, ".svg") => include_bytes!(concat!("../../../assets/icons/", $name, ".svg")).as_slice(),)*
                    _ => return Ok(None),
                }
            };
        }
        let svg = icons!(
            "mic",
            "panel-right-open",
            "panel-right-close",
            "panel-left-open",
            "panel-left-close",
            "mic-off",
            "headphones",
            "headphones-off",
            "hang-up",
            "chevron-down",
            "chevron-up",
            "check",
            "video",
            "screen-share",
            "paperclip",
            "reply",
            "smile-plus",
            "download",
            "x",
            "file",
            "volume",
            "volume-off",
            "pencil",
            "trash",
            "eye",
            "eye-off",
            "pin",
            "play",
            "pause",
            "maximize",
            "minimize"
        );
        Ok(Some(Cow::Borrowed(svg)))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

/// The title of a sidebar section, small capitals.
fn section_title(text: String) -> gpui::Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child(text.to_uppercase())
}

fn field_label(text: &'static str) -> gpui::Div {
    div().mb_2().text_xs().text_color(rgb(MUTED)).child(text)
}

fn small_button(id: impl Into<gpui::ElementId>, text: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(28.))
        .min_w(px(28.))
        .px_2()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS - 2.))
        .bg(rgb(LINE))
        .text_sm()
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(HOVER)))
        .active(|s| s.opacity(0.8))
        .child(text)
}

/// Where a scrolled list is, as a thin bar along its right edge: its length is the share shown,
/// its place the place in the list. None while it all fits. From the last frame's layout.
fn scrollbar(scroll: &ScrollHandle) -> Option<gpui::Div> {
    let view = f32::from(scroll.bounds().size.height);
    let max = f32::from(scroll.max_offset().height);
    if max < 1. || view < 1. {
        return None;
    }
    let thumb = (view * view / (view + max)).max(24.);
    let top = (-f32::from(scroll.offset().y) / max).clamp(0., 1.) * (view - thumb);
    Some(
        div()
            .absolute()
            .right(px(3.))
            .top(px(top))
            .w(px(4.))
            .h(px(thumb))
            .rounded_full()
            .bg(rgb(HOVER)),
    )
}

/// A panel that slides in and out beside the call (the chat, the sidebar): shown or not, its
/// full width, and when its button was clicked last with its width and speed (px/s) then.
struct Panel {
    open: bool,
    full: f32,
    moved: Option<Instant>,
    from: f32,
    speed: f32,
}

impl Panel {
    fn new(open: bool, full: f32) -> Self {
        Panel { open, full, moved: None, from: 0., speed: 0. }
    }

    /// Its width and speed while it slides, None once still. A critically damped spring (no
    /// overshoot: a click carries no momentum) toward open or closed, from the width and speed
    /// of the last click: turned back mid-way, it neither jumps nor halts.
    fn motion(&self) -> Option<(f32, f32)> {
        let to = if self.open { self.full } else { 0. };
        let t = self.moved?.elapsed().as_secs_f32();
        let (d, v) = spring(self.from - to, self.speed, t);
        (d.abs() >= 0.5 || v.abs() >= 10.).then_some((to + d, v))
    }

    /// Its width now.
    fn w(&self) -> f32 {
        let still = if self.open { self.full } else { 0. };
        self.motion().map_or(still, |(w, _)| w.clamp(0., self.full))
    }

    /// Turns it the other way, from where it is and how fast it goes.
    fn toggle(&mut self) {
        (self.from, self.speed) = self.motion().unwrap_or((self.w(), 0.));
        self.open = !self.open;
        self.moved = Some(Instant::now());
    }
}

/// The colours: as the system, or one kept whatever it says. Saved as its number.
#[derive(Clone, Copy, PartialEq)]
enum Theme {
    System = 0,
    Light = 1,
    Dark = 2,
}

/// A panel's button: its icon only, named by a tooltip.
fn panel_button(
    id: &'static str,
    icon_name: &'static str,
    tip: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .size(px(40.))
        .rounded(px(RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SURFACE)))
        .active(|s| s.opacity(0.8))
        .child(icon(icon_name, 22., MUTED))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip.into())).into())
}

/// A critically damped spring of PANEL_RESPONSE: its distance to the target and its speed
/// `t` s after starting at distance `d0` with speed `v0`.
fn spring(d0: f32, v0: f32, t: f32) -> (f32, f32) {
    let w = TAU / PANEL_RESPONSE;
    let decay = (-w * t).exp();
    let d = (d0 + (v0 + w * d0) * t) * decay;
    let v = (v0 - w * (v0 + w * d0) * t) * decay;
    (d, v)
}

#[test]
fn spring_settles_without_overshoot_and_keeps_its_speed() {
    assert_eq!(spring(-280., 0., 0.), (-280., 0.));
    let (d, v) = spring(-280., 0., 0.5);
    assert!(d.abs() < 0.5 && v.abs() < 10.); // still within half a second
    for i in 1..50 {
        let (d, _) = spring(-280., 0., i as f32 * 0.01);
        assert!((-280. ..=0.).contains(&d)); // never past the target
    }
    // The speed is the distance's rate of change: no jump when a click turns it back.
    let (t, h) = (0.1, 1e-3);
    let (_, v) = spring(-280., 0., t);
    let slope = (spring(-280., 0., t + h).0 - spring(-280., 0., t - h).0) / (2. * h);
    assert!((v - slope).abs() < 5.);
}

/// A tooltip: a line of text, or several (separated by "\n").
struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(RADIUS))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(LINE))
            .text_xs()
            .text_color(rgb(TEXT))
            .children(self.0.split('\n').map(|l| div().child(l.to_string())))
    }
}

/// A connection's tooltip in the player list: its details, then the last 5 minutes as bars (the
/// round trip, coloured like the signal bars: losses in orange or red).
struct ConnTip(Vec<String>, Vec<sight::Sample>);

impl Render for ConnTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let top = (self.1.iter().filter_map(|s| s.ping).max().unwrap_or(0) as f32).max(100.);
        let (chart_h, bar_w) = (40., 2.);
        let bars = self.1.iter().map(|s| {
            let color = match (s.ping.unwrap_or(0), s.loss.unwrap_or(0)) {
                (p, l) if p > 150 || l >= 5 => HANGUP,
                (p, l) if p > 80 || l >= 2 => WARN,
                _ => VOICE,
            };
            let h = s.ping.map_or(2., |p| (p as f32 / top * chart_h).max(2.));
            div().w(px(bar_w)).h(px(h)).flex_none().bg(rgb(if s.ping.is_some() { color } else { LINE }))
        });
        div()
            .px_2()
            .py_1()
            .rounded(px(RADIUS))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(LINE))
            .text_xs()
            .text_color(rgb(TEXT))
            .children(match self.0.is_empty() {
                true => vec![div().child("Connexion : mesure en cours")],
                false => self.0.iter().map(|l| div().child(l.clone())).collect(),
            })
            .when(self.1.len() > 1, |d| {
                d.child(
                    div()
                        .mt_2()
                        .text_color(rgb(MUTED))
                        .child(format!("{} dernières minutes (jusqu'à {top:.0} ms)", (self.1.len() * 2).div_ceil(60))),
                )
                .child(
                    div()
                        .mt_1()
                        .h(px(chart_h))
                        .flex()
                        .items_end()
                        .gap(px(1.))
                        .children(bars),
                )
            })
    }
}

/// Unread messages, over the chat's button while the chat is hidden.
fn badge(count: usize, mentioned: bool) -> gpui::Div {
    div()
        .absolute()
        .top(px(-6.))
        .right(px(-6.))
        .min_w(px(20.))
        .h(px(20.))
        .px_1()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(if mentioned { HANGUP } else { VOICE }))
        .text_color(rgb(BG))
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .child(match count {
            _ if mentioned => "@".to_string(),
            100.. => "99+".to_string(),
            n => n.to_string(),
        })
}

/// How much room the call's buttons have: with their labels, without (named on hover), and
/// smaller still with the panels' buttons above the bar.
#[derive(Clone, Copy, PartialEq)]
enum Size {
    Full,
    Compact,
    Tiny,
}

/// A panel's button beside the call's bar; `tiny`, over its end (`left` or right), so the bar
/// keeps the whole width.
fn above(tiny: bool, left: bool, button: impl IntoElement) -> gpui::Div {
    let d = div().flex_none().child(button);
    match (tiny, left) {
        (false, _) => d,
        (true, true) => d.absolute().left(px(8.)).bottom(px(56.)),
        (true, false) => d.absolute().right(px(8.)).bottom(px(56.)),
    }
}

/// A round call button with its label below, or without (named on hover) when there is less
/// room. `bg`: red while its thing is off (and for hanging up), green while we send video,
/// grey otherwise.
fn control(
    id: &'static str,
    icon_name: &'static str,
    label: &'static str,
    bg: u32,
    size: Size,
) -> gpui::Stateful<gpui::Div> {
    let compact = size != Size::Full;
    let button = match size {
        Size::Full => 52.,
        Size::Compact => 44.,
        Size::Tiny => 36.,
    };
    div()
        .id(id)
        .w(px(button + if compact { 4. } else { 24. }))
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .group(id)
        .active(|s| s.opacity(0.8))
        .when(compact, |d| d.tooltip(move |_, cx| cx.new(|_| Tip(label.into())).into()))
        .child(
            div()
                .size(px(button))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(bg))
                // Anywhere over the button, label included: grey lightens, a colour softens.
                .group_hover(id, move |s| {
                    if bg == SURFACE { s.bg(rgb(LINE)) } else { s.opacity(0.88) }
                })
                .child(icon(icon_name, if size == Size::Tiny { 18. } else { 22. }, if bg == VOICE { BG } else { TEXT })),
        )
        .when(!compact, |d| {
            d.child(div().text_xs().whitespace_nowrap().text_color(rgb(MUTED)).child(label))
        })
}

impl Sight {
    /// A setting: its name, what it does and costs, and a switch. A click runs `toggle`.
    fn switch_row(
        &self,
        id: &'static str,
        (title, detail): (&'static str, &'static str),
        on: bool,
        cx: &mut Context<Self>,
        toggle: impl Fn(&mut Sight) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        // The thumb's left edge, off and on.
        let (off_x, on_x) = (2., 18.);
        let thumb = div()
            .absolute()
            .top(px(2.))
            .left(px(if on { on_x } else { off_x }))
            .size(px(16.))
            .rounded_full()
            .bg(rgb(if on { BG } else { MUTED }));
        // Slides from the other side right after a click, so its id names that click.
        let clicked = (self.switched)
            .filter(|&(s, at)| s == id && at.elapsed() < DUR_FAST * 2)
            .map(|(_, at)| at);
        let thumb = match clicked {
            Some(at) => thumb
                .with_animation(
                    SharedString::from(format!("{id}-{at:?}")),
                    Animation::new(DUR_FAST).with_easing(ease_out_quint()),
                    move |d, t| {
                        let (from, to) = if on { (off_x, on_x) } else { (on_x, off_x) };
                        d.left(px(from + (to - from) * t))
                    },
                )
                .into_any_element(),
            None => thumb.into_any_element(),
        };
        div()
            .id(id)
            .py_2()
            .flex()
            .items_center()
            .gap_4()
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.)) // let the text wrap instead of pushing the switch out
                    .flex()
                    .flex_col()
                    .child(div().text_sm().child(title))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(detail)),
            )
            .child(
                div()
                    .w(px(36.))
                    .h(px(20.))
                    .flex_none()
                    .relative()
                    .rounded_full()
                    .bg(rgb(if on { VOICE } else { LINE }))
                    .child(thumb),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this);
                this.switched = Some((id, Instant::now()));
                cx.notify();
            }))
    }
}

/// A player's initial in a disc, ringed in green while they talk.
fn avatar(name: &str, talking: bool, size: f32) -> impl IntoElement {
    let initial: String = name
        .chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    let ring: Hsla = if talking {
        rgb(VOICE).into()
    } else {
        gpui::transparent_black()
    };
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(LINE))
        .border_2()
        .border_color(ring)
        .text_size(px(size * 0.42))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial)
}

/// "− 100 % +": how loud another player plays for us, by steps of 10 %, 0 to 200 %.
fn volume_control(row: usize, p: &Person, cx: &mut Context<Sight>) -> impl IntoElement {
    stepper(
        [("volume-down", row).into(), ("volume-up", row).into()],
        format!("{:.0} %", p.volume * 100.),
        if p.volume == 1. { MUTED } else { TEXT },
        [-1., 1.].map(|delta| {
            let (name, now) = (p.name.clone(), p.volume);
            cx.listener(move |this: &mut Sight, _, _, cx| {
                let v = (((now * 10.).round() + delta) / 10.).clamp(0., sight::MAX_VOLUME);
                if let Some(s) = &this.session {
                    s.set_volume(&name, v);
                }
                // Kept for the next calls; back at 100 %, forgotten.
                if v == 1. {
                    this.volumes.remove(&name);
                } else {
                    this.volumes.insert(name.clone(), v);
                }
                this.save();
                cx.notify();
            })
        }),
    )
}

/// A speaker, crossed out in red while we do not play that player (for us alone: they are not
/// told). Their volume is kept for when they are played again.
fn silence_button(row: usize, p: &Person, cx: &mut Context<Sight>) -> impl IntoElement {
    let (on, name) = (p.silenced, p.name.clone());
    let tip = SharedString::from(if on {
        "Réactiver pour moi · clic droit sur la ligne : volume"
    } else {
        "Couper pour moi · clic droit sur la ligne : volume"
    });
    div()
        .id(("silence", row))
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS - 2.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(LINE)))
        .child(icon(if on { "volume-off" } else { "volume" }, 16., if on { HANGUP } else { MUTED }))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(s) = &this.session {
                s.set_silenced(&name, !on);
            }
            match on {
                true => this.silenced.remove(&name),
                false => this.silenced.insert(name.clone()),
            };
            this.save();
            cx.notify();
        }))
}

/// "− value +": two small buttons around a value (voice threshold, volumes, opacity).
fn stepper(
    ids: [gpui::ElementId; 2],
    value: String,
    color: u32,
    [down, up]: [impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static; 2],
) -> gpui::Div {
    let [down_id, up_id] = ids;
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_sm()
        .child(small_button(down_id, "−").on_click(down))
        .child(
            div()
                .w(px(52.))
                .flex()
                .justify_center()
                .text_color(rgb(color))
                .child(value),
        )
        .child(small_button(up_id, "+").on_click(up))
}

/// One player: initial (ringed while talking), name, red icons when muted or deaf.
/// A connection as signal bars: 3 green, 2 orange, 1 red, grey while it is measured. Its
/// details (ping, direct or through the server, voice lost) on hover.
fn signal(id: impl Into<gpui::ElementId>, p: &Person) -> gpui::Stateful<gpui::Div> {
    let tip = SharedString::from(match p.details() {
        d if d.is_empty() => "Connexion : mesure en cours".to_string(),
        d => d.join("\n"),
    });
    signal_bars(id, p).tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
}

/// The signal bars alone, for a tooltip of the caller's.
fn signal_bars(id: impl Into<gpui::ElementId>, p: &Person) -> gpui::Stateful<gpui::Div> {
    let bars = p.bars();
    let color = match bars {
        Some(3) => VOICE,
        Some(2) => WARN,
        Some(_) => HANGUP,
        None => IDLE,
    };
    div()
        .id(id)
        .flex_none()
        .h(px(12.))
        .flex()
        .items_end()
        .gap(px(2.))
        .children((1..=3u8).map(|b| {
            let lit = bars.is_some_and(|n| b <= n);
            div().w(px(3.)).h(px(4. * b as f32)).rounded(px(1.)).bg(rgb(if lit { color } else { LINE }))
        }))
}

fn person_row(p: &Person, size: f32) -> impl IntoElement {
    let name = if p.name.is_empty() { "…" } else { &p.name };
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_1()
        .child(avatar(name, p.talking, size))
        .child(
            div()
                .flex_1()
                .flex()
                .gap_1()
                .overflow_hidden()
                .text_sm()
                .child(div().truncate().child(name.to_string()))
                .when(p.me, |d| {
                    d.child(div().text_color(rgb(MUTED)).child("(toi)"))
                }),
        )
        .when(p.muted, |d| d.child(icon("mic-off", size * 0.5, HANGUP)))
        .when(p.deafened, |d| {
            d.child(icon("headphones-off", size * 0.5, HANGUP))
        })
}

impl Render for Sight {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let light = match self.theme {
            Theme::System => {
                matches!(window.appearance(), WindowAppearance::Light | WindowAppearance::VibrantLight)
            }
            theme => theme == Theme::Light,
        };
        LIGHT.store(light, Relaxed);
        let chat_w = if self.session.is_some() { self.chat_panel.w() } else { 0. };
        let side_w = self.side_panel.w();
        if self.chat_panel.motion().is_some() || self.side_panel.motion().is_some() {
            window.request_animation_frame(); // sliding: draw again at the next frame
        }
        if let Some(stage) = &self.stage {
            stage.update(cx, |stage, _| stage.beside = side_w + chat_w);
        }
        let viewport = window.viewport_size();
        let stage_w = f32::from(viewport.width) - side_w - chat_w;
        let stage_h = f32::from(viewport.height) - CONTROLS_H;
        let sidebar = div()
            .id("sidebar")
            .w(px(SIDEBAR_W))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(LINE))
            .px_5()
            .pt(px(if cfg!(target_os = "macos") { 44. } else { 16. })) // under the window's buttons
            .pb_6()
            .flex()
            .flex_col()
            .child(self.header())
            .children(self.update_view(cx))
            .when_some(self.session.as_ref(), |d, s| d.child(self.people_view(s, cx)))
            .child(self.settings_view(cx));
        let main = match (&self.session, &self.stage) {
            (Some(s), Some(stage)) => div()
                .flex_1()
                .min_w(px(0.)) // shrinks for the chat beside it, whatever the stage asks for
                .h_full()
                .relative()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h(px(0.)).p(px(STAGE_PAD)).child(stage.clone()))
                .child(self.controls(s, stage_w, cx))
                .children(self.trouble_banner(s, cx))
                .when_some(self.share_panel.as_ref(), |d, panel| {
                    // Above the call's buttons, over the stage.
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom(px(CONTROLS_H))
                            .flex()
                            .justify_center()
                            .child(self.share_view(panel, (stage_w, stage_h), cx)),
                    )
                }),
            // Joined, the stage comes at the next tick (50 ms).
            (Some(_), None) => div().flex_1(),
            (None, _) => div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .relative()
                .child(self.join_view(window, cx))
                .child(
                    div()
                        .absolute()
                        .left(px(STAGE_PAD))
                        .bottom(px(STAGE_PAD))
                        .child(self.side_toggle(cx)),
                ),
        };
        div()
            .size_full()
            .flex()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(".SystemUIFont")
            // Slides like the chat, from the left: the sidebar keeps its width, pinned right.
            .when(side_w > 0., |d| {
                let holder = div().w(px(side_w)).flex_none().h_full().overflow_hidden();
                d.child(holder.flex().justify_end().child(sidebar))
            })
            .child(main)
            // Slides: its holder widens or narrows, the chat inside keeps its width.
            .when(chat_w > 0., |d| {
                let holder = div().w(px(chat_w)).flex_none().h_full().overflow_hidden();
                d.child(holder.child(self.chat_view(window, cx)))
            })
            .children(self.video_overlay(window, cx))
    }
}

/// The always-on-top window: the call's players, the ones talking ringed in green, like
/// Discord's overlay. It stays above other windows and full-screen apps but cannot draw inside
/// a game running in exclusive full screen (that needs injecting code into the game).
struct Overlay {
    people: Vec<Person>,
    rows: usize,
    /// Background opacity, in %.
    opacity: u8,
}

const OVERLAY_W: f32 = 200.;
const OVERLAY_ROW: f32 = 28.;
const OVERLAY_PAD: f32 = 6.;

fn overlay_height(rows: usize) -> f32 {
    OVERLAY_ROW * rows as f32 + 2. * OVERLAY_PAD
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.people.len() != self.rows {
            self.rows = self.people.len();
            window.resize(size(px(OVERLAY_W), px(overlay_height(self.rows))));
        }
        div()
            .size_full()
            .p(px(OVERLAY_PAD))
            .rounded(px(RADIUS + 2.))
            .bg(rgba(BG << 8 | (self.opacity as u32 * 255 / 100))) // see-through over the game
            .font_family(".SystemUIFont")
            .text_color(rgb(TEXT))
            .flex()
            .flex_col()
            .children(self.people.iter().map(|p| {
                let name = if p.name.is_empty() { "…" } else { &p.name };
                div()
                    .h(px(OVERLAY_ROW))
                    .px_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(avatar(name, p.talking, 22.))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(if p.talking { TEXT } else { MUTED }))
                            .child(name.to_string()),
                    )
                    .when(p.muted, |d| d.child(icon("mic-off", 14., HANGUP)))
                    .when(p.deafened, |d| d.child(icon("headphones-off", 14., HANGUP)))
            }))
    }
}

/// Top-left of the main screen, never taking the focus from the game.
fn open_overlay(people: Vec<Person>, opacity: u8, cx: &mut App) -> Option<WindowHandle<Overlay>> {
    let origin = cx
        .primary_display()
        .map(|d| d.bounds().origin)
        .unwrap_or_default();
    let bounds = Bounds::new(
        origin + point(px(16.), px(48.)), // below the menu bar on macOS
        size(px(OVERLAY_W), px(overlay_height(people.len()))),
    );
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: false,
                kind: WindowKind::PopUp, // above everything on macOS, full-screen apps included
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            |window, cx| {
                #[cfg(windows)]
                keep_on_top(window);
                #[cfg(target_os = "macos")]
                click_through(window);
                // Linux: on X11 GPUI makes it a notification window (above, no frame) but clicks
                // stop on it; Wayland lets no app place itself or stay above: a plain window.
                #[cfg(target_os = "linux")]
                let _ = window;
                let rows = people.len();
                cx.new(|_| Overlay {
                    people,
                    rows,
                    opacity,
                })
            },
        )
        .ok()?;
    Some(handle)
}

/// macOS: clicks and scrolls go through the overlay to the window behind it.
#[cfg(target_os = "macos")]
fn click_through(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::{c_char, c_void};
    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> *const c_void;
        fn objc_msgSend();
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    // objc_msgSend has to be called through the exact signature of each method (arm64).
    type GetWindow = unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void;
    type SetBool = unsafe extern "C" fn(*mut c_void, *const c_void, bool);
    unsafe {
        let get: GetWindow = std::mem::transmute(objc_msgSend as *const ());
        let set: SetBool = std::mem::transmute(objc_msgSend as *const ());
        let ns_window = get(h.ns_view.as_ptr(), sel_registerName(c"window".as_ptr()));
        if !ns_window.is_null() {
            set(
                ns_window,
                sel_registerName(c"setIgnoresMouseEvents:".as_ptr()),
                true,
            );
        }
    }
}

/// Windows: GPUI's pop-up windows are not "topmost". Make it so, never activated by a click
/// so the game keeps the keyboard, and transparent to the mouse: clicks reach the game.
#[cfg(windows)]
fn keep_on_top(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
        fn SetLayeredWindowAttributes(hwnd: isize, key: u32, alpha: u8, flags: u32) -> i32;
        fn SetWindowPos(
            hwnd: isize,
            after: isize,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            flags: u32,
        ) -> i32;
    }
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_NOACTIVATE: isize = 0x0800_0000;
    // Layered + transparent: the mouse goes through. A layered window shows nothing until it
    // gets an opacity, hence SetLayeredWindowAttributes (fully opaque: GPUI draws the see-through).
    const WS_EX_LAYERED: isize = 0x0008_0000;
    const WS_EX_TRANSPARENT: isize = 0x0000_0020;
    const LWA_ALPHA: u32 = 0x2;
    const HWND_TOPMOST: isize = -1;
    const SWP_NOSIZE_NOMOVE_NOACTIVATE: u32 = 0x1 | 0x2 | 0x10;
    // GPUI's own `window_handle()` (a GPUI handle) shadows the raw one: name the trait.
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let hwnd = h.hwnd.get();
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let through = WS_EX_LAYERED | WS_EX_TRANSPARENT;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE | through);
        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOSIZE_NOMOVE_NOACTIVATE);
    }
}

/// Ctrl+Backspace: the last word and the spaces after it.
fn pop_word(s: &mut String) {
    let word = s.trim_end().trim_end_matches(|c: char| !c.is_whitespace()).len();
    s.truncate(word);
}

#[test]
fn ctrl_backspace_takes_a_word() {
    let mut s = "10\u{a0}€ et  plus  ".to_string();
    pop_word(&mut s);
    assert_eq!(s, "10\u{a0}€ et  ");
    pop_word(&mut s);
    pop_word(&mut s);
    assert_eq!(s, "10\u{a0}"); // a non-breaking space (2 bytes): no panic
    pop_word(&mut s);
    assert_eq!(s, "");
}

/// Settings file, one per line: invite, threshold (dB), mic id, output id, name, overlay on,
/// noise reduction on, echo cancellation on, screen sharing size (index of SIZES), frame rate,
/// sound on, the overlay's background opacity (%), the players' volumes, chat shown, theme
/// (0 system, 1 light, 2 dark), sidebar shown.
fn config_path() -> Option<PathBuf> {
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let base = if cfg!(windows) {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    let (old, dir) = (base.as_ref()?.join("voix"), base?.join("sight"));
    // The app was called voix: its settings move over once, the invite and name with them.
    if !dir.exists() && old.exists() {
        let _ = std::fs::rename(&old, &dir);
    }
    Some(dir.join("reglages"))
}

fn load() -> Vec<String> {
    config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// Best effort: losing the settings only means pasting the invite again.
fn save(lines: &[String]) {
    let Some(path) = config_path() else { return };
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let mut f = std::fs::OpenOptions::new();
    f.write(true).create(true).truncate(true);
    // The invite holds the call's secret key: readable by this user only.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut f, 0o600);
    if let Ok(mut f) = f.open(path) {
        let _ = std::io::Write::write_all(&mut f, lines.join("\n").as_bytes());
    }
}

fn main() {
    Application::new().with_assets(Assets).run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1120.), px(720.)), cx);
        let main = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(860.), px(560.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("sight".into()),
                        // macOS: the window's buttons over the sidebar, no separate title bar.
                        appears_transparent: cfg!(target_os = "macos"),
                        traffic_light_position: Some(point(px(14.), px(16.))),
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    // Light or dark, as the system: switching draws again in the other colours.
                    window.observe_window_appearance(|window, _| window.refresh()).detach();
                    cx.new(Sight::new)
                },
            )
            .unwrap();
        // Closing the main window ends the app (and the call), on macOS too. Not the overlay's.
        cx.on_window_closed(move |cx| {
            if !cx
                .windows()
                .iter()
                .any(|w| w.window_id() == main.window_id())
            {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}

#[test]
fn invite_key_never_shown() {
    assert_eq!(masked("1.2.3.4:4000/abcdef"), "1.2.3.4:4000/••••••••");
}
