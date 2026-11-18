//! Appli de bureau (Windows, macOS) : la même `Session` que le client terminal, dans une fenêtre.
//! La voix ne passe jamais par l'interface : elle lit seulement le niveau du micro 20 fois par seconde.
#![cfg_attr(windows, windows_subsystem = "windows")]

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, DeviceId};
use gpui::{
    App, Application, Bounds, Context, FocusHandle, FontWeight, Hsla, KeyDownEvent, SharedString,
    Task, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, div, point, prelude::*, px, relative, rgb, rgba, size, svg,
};
use std::{borrow::Cow, path::PathBuf, time::Duration};
use voix::{NAME_MAX, Person, Session, clean_name, default_device, level_pos, parse_invite};

const BG: u32 = 0x0F1316;
const SURFACE: u32 = 0x1A2025;
const LINE: u32 = 0x2A3239;
const TEXT: u32 = 0xE9EDF0;
const MUTED: u32 = 0x8B959E;
const VOICE: u32 = 0x4CD6A8;
const IDLE: u32 = 0x56616B;
const HANGUP: u32 = 0xE5534B;
/// Corner radius of fields, lists and buttons (discs and switches are fully round).
const RADIUS: f32 = 8.;

/// Threshold in dB (-60..0), -40 dB = RMS 0.01, the terminal client's default.
const DEFAULT_DB: i32 = -40;

struct Voix {
    invite: String,
    /// Shown to the others; typed in the "Ton nom" field.
    name: String,
    name_focus: FocusHandle,
    /// Always-on-top list of who talks, during calls (setting saved).
    overlay_on: bool,
    overlay: Option<WindowHandle<Overlay>>,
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
    connecting: bool,
    status: (String, u32),
    /// Mic level on the -60..0 dB bar (0..1), smoothed like the Android meter.
    level: f32,
    _tick: Task<()>,
}

impl Voix {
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
        let mut app = Voix {
            invite: saved.first().cloned().unwrap_or_default(),
            name: saved.get(4).cloned().unwrap_or_default(),
            name_focus: cx.focus_handle(),
            overlay_on: saved.get(5).is_none_or(|s| s != "0"),
            overlay: None,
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
            connecting: false,
            status: (String::new(), MUTED),
            level: 0.0,
            _tick: tick,
        };
        app.refresh_devices();
        app
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.sync_overlay(cx); // the one place: after joining, hanging up or toggling it
        let Some(s) = &mut self.session else { return };
        if s.lost() {
            self.hang_up();
            self.status = (
                "Le serveur ne répond plus (nouvelle invitation ?)".into(),
                HANGUP,
            );
        } else {
            self.level = level_pos(s.take_level()).max(self.level * 0.85); // jumps up, falls back smoothly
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
    fn type_name(&mut self, ev: &KeyDownEvent) {
        let k = &ev.keystroke;
        if k.key == "backspace" {
            self.name.pop();
        } else if let Some(text) = k.key_char.as_deref()
            && !k.modifiers.control
            && !k.modifiers.platform
        {
            let room = NAME_MAX.saturating_sub(self.name.chars().count());
            self.name
                .extend(text.chars().filter(|c| !c.is_control()).take(room));
        }
        self.save();
    }

    /// Opens, refreshes or closes the overlay to match the call and the setting. The overlay
    /// gets its rows from here: reading this view from its own window would panic in GPUI.
    fn sync_overlay(&mut self, cx: &mut Context<Self>) {
        let people = (self.session.as_ref())
            .filter(|_| self.overlay_on)
            .map(|s| s.people());
        match (&self.overlay, people) {
            (None, Some(people)) => self.overlay = open_overlay(people, cx),
            (Some(w), Some(people)) => {
                let _ = w.update(cx, |o, _, cx| {
                    o.people = people;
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
        if parse_invite(&text).is_some() {
            self.invite = text.trim().to_string();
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
                        this.session = Some(s);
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
        self.session = None;
        self.level = 0.0;
        self.status = (String::new(), MUTED);
    }

    fn pick(&mut self, input: bool, id: Option<DeviceId>) {
        if input {
            self.mic = id;
        } else {
            self.out = id;
        }
        self.save();
        let Some(dev) = self.device(input) else {
            return;
        };
        if let Some(s) = &mut self.session {
            let r = if input {
                s.set_mic(&dev)
            } else {
                s.set_output(&dev)
            };
            self.status = match r {
                Ok(()) => (String::new(), MUTED),
                Err(e) => (format!("{e} (rien n'a changé)"), HANGUP),
            };
        }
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

    /// "voix", and the call's state when there is one.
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
            .child(div().text_xl().font_weight(FontWeight::BOLD).child("voix"))
            .when_some(state, |d, (text, color)| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .child(div().size(px(8.)).rounded_full().bg(rgb(color)))
                        .child(text),
                )
            })
    }

    /// Before the call: the invite, the name, and the button that joins.
    fn join_view(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.name_focus.is_focused(window);
        let busy = self.connecting;
        div()
            .flex()
            .flex_col()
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
                    })),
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
                    .when(!busy, |d| d.cursor_pointer().active(|s| s.opacity(0.85)))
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

    /// In the call: who is there, who talks, and the call's buttons.
    fn call_view(&self, s: &Session, cx: &mut Context<Self>) -> impl IntoElement {
        let people = s.people();
        let others = s.players() - 1; // the server's count: someone unexpected shows up there
        let mut summary = match others {
            0 => "Personne d'autre pour l'instant".to_string(),
            1 => "1 autre personne dans l'appel".to_string(),
            n => format!("{n} autres personnes dans l'appel"),
        };
        if s.glitches() > 0 {
            summary += &format!(", {} coupures audio", s.glitches());
        }
        let (muted, deaf) = (s.muted(), s.deafened());
        div()
            .flex()
            .flex_col()
            .child(div().text_sm().text_color(rgb(MUTED)).child(summary))
            .child(
                div()
                    .mt_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(people.iter().map(|p| person_row(p, 32.))),
            )
            .child(self.note(s.audio_error()))
            .child(
                div()
                    .mt_4()
                    .flex()
                    .justify_center()
                    .gap_8()
                    .child(
                        control(
                            "mute",
                            if muted { "mic-off" } else { "mic" },
                            if muted { "Micro coupé" } else { "Micro" },
                            muted,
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
                            deaf,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &this.session {
                                s.set_deafened(!s.deafened());
                            }
                            cx.notify();
                        })),
                    )
                    .child(control("hang-up", "hang-up", "Raccrocher", true).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.hang_up();
                            cx.notify();
                        }),
                    )),
            )
    }

    /// The latest problem or event, in red when it needs the player.
    fn note(&self, audio_error: Option<String>) -> impl IntoElement {
        let (text, color) = match audio_error {
            Some(e) => (format!("{e} : choisis un autre périphérique."), HANGUP),
            None => self.status.clone(),
        };
        div()
            .mt_2()
            .min_h(px(20.))
            .text_sm()
            .text_color(rgb(color))
            .child(text)
    }

    /// Devices, voice threshold and the processing switches: before and during the call.
    fn audio_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let talking = self.session.as_ref().is_some_and(|s| s.talking());
        let tick: Hsla = gpui::white();
        div()
            .mt_6()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Audio"),
            )
            .child(field_label("Micro").mt_3())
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
                            .child("Seuil de la voix (trait blanc)"),
                    )
                    .child(
                        small_button("lower", "−").on_click(cx.listener(|this, _, _, cx| {
                            this.set_threshold(this.threshold_db - 2);
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .w(px(52.))
                            .text_color(rgb(TEXT))
                            .flex()
                            .justify_center()
                            .child(format!("{} dB", self.threshold_db)),
                    )
                    .child(
                        small_button("raise", "+").on_click(cx.listener(|this, _, _, cx| {
                            this.set_threshold(this.threshold_db + 2);
                            cx.notify();
                        })),
                    ),
            )
            .child(field_label("Sortie").mt_4())
            .child(self.device_select(false, cx))
            .child(
                div()
                    .mt_4()
                    .flex()
                    .flex_col()
                    .child(
                        switch_row(
                            "denoise",
                            "Réduction de bruit",
                            "Ventilateur, souffle, rue. +10 ms de latence.",
                            self.denoise,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.denoise = !this.denoise;
                            this.apply_processing();
                            cx.notify();
                        })),
                    )
                    .child(
                        switch_row(
                            "unecho",
                            "Annulation d'écho",
                            "Sans casque seulement. +8 ms de latence.",
                            self.unecho,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.unecho = !this.unecho;
                            this.apply_processing();
                            cx.notify();
                        })),
                    )
                    .child(
                        switch_row(
                            "overlay",
                            "Overlay en jeu",
                            "Qui parle, en haut à gauche, par-dessus le jeu.",
                            self.overlay_on,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.overlay_on = !this.overlay_on;
                            this.save();
                            cx.notify();
                        })),
                    ),
            )
    }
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
                    $(concat!("icons/", $name, ".svg") => include_bytes!(concat!("../../assets/icons/", $name, ".svg")).as_slice(),)*
                    _ => return Ok(None),
                }
            };
        }
        let svg = icons!(
            "mic",
            "mic-off",
            "headphones",
            "headphones-off",
            "hang-up",
            "chevron-down",
            "chevron-up",
            "check"
        );
        Ok(Some(Cow::Borrowed(svg)))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

fn field_label(text: &'static str) -> gpui::Div {
    div().mb_2().text_xs().text_color(rgb(MUTED)).child(text)
}

fn small_button(id: &'static str, text: &'static str) -> gpui::Stateful<gpui::Div> {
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
        .active(|s| s.opacity(0.8))
        .child(text)
}

/// A round call button with its label below; red while its thing is off (and for hanging up).
fn control(
    id: &'static str,
    icon_name: &'static str,
    label: &'static str,
    red: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .active(|s| s.opacity(0.8))
        .child(
            div()
                .size(px(52.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(if red { HANGUP } else { SURFACE }))
                .child(icon(icon_name, 22., TEXT)),
        )
        .child(div().text_xs().text_color(rgb(MUTED)).child(label))
}

/// A setting: its name, what it does and costs, and a switch.
fn switch_row(
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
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
                .p(px(2.))
                .flex()
                .when(on, |d| d.justify_end())
                .rounded_full()
                .bg(rgb(if on { VOICE } else { LINE }))
                .child(
                    div()
                        .size(px(16.))
                        .rounded_full()
                        .bg(rgb(if on { BG } else { MUTED })),
                ),
        )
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

/// One player: initial (ringed while talking), name, red icons when muted or deaf.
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

impl Render for Voix {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let call = match &self.session {
            Some(s) => self.call_view(s, cx).into_any_element(),
            None => self.join_view(window, cx).into_any_element(),
        };
        div()
            .id("root")
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(".SystemUIFont")
            .px_5()
            .pt_4()
            .pb_6()
            .flex()
            .flex_col()
            .child(self.header())
            .child(div().mt_6().child(call))
            .child(self.audio_view(cx))
    }
}

/// The always-on-top window: the call's players, the ones talking ringed in green, like
/// Discord's overlay. It stays above other windows and full-screen apps but cannot draw inside
/// a game running in exclusive full screen (that needs injecting code into the game).
struct Overlay {
    people: Vec<Person>,
    rows: usize,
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
            .bg(rgba(0x0F1316D9)) // BG, see-through over the game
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
fn open_overlay(people: Vec<Person>, cx: &mut App) -> Option<WindowHandle<Overlay>> {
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
                #[cfg(not(windows))]
                let _ = window;
                let rows = people.len();
                cx.new(|_| Overlay { people, rows })
            },
        )
        .ok()?;
    Some(handle)
}

/// Windows: GPUI's pop-up windows are not "topmost". Make it so, and never activated by a
/// click, so the game keeps the keyboard and mouse.
#[cfg(windows)]
fn keep_on_top(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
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
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE);
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOSIZE_NOMOVE_NOACTIVATE);
    }
}

/// Settings file, one per line: invite, threshold (dB), mic id, output id, name, overlay on,
/// noise reduction on, echo cancellation on.
fn config_path() -> Option<PathBuf> {
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let base = if cfg!(windows) {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    Some(base?.join("voix").join("reglages"))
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
        let bounds = Bounds::centered(None, size(px(420.), px(840.)), cx);
        let main = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("voix".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |_, cx| cx.new(Voix::new),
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
