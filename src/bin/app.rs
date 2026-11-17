//! Appli de bureau (Windows, macOS) : la même `Session` que le client terminal, dans une fenêtre.
//! La voix ne passe jamais par l'interface : elle lit seulement le niveau du micro 20 fois par seconde.
#![cfg_attr(windows, windows_subsystem = "windows")]

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, DeviceId};
use gpui::{
    App, Application, Bounds, Context, FocusHandle, Hsla, KeyDownEvent, SharedString, Task,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, div, point, prelude::*, px, relative, rgb, rgba, size,
};
use std::{path::PathBuf, time::Duration};
use voix::{NAME_MAX, Person, Session, clean_name, default_device, level_pos, parse_invite};

const BG: u32 = 0x0F1316;
const SURFACE: u32 = 0x1A2025;
const LINE: u32 = 0x2A3239;
const TEXT: u32 = 0xE9EDF0;
const MUTED: u32 = 0x8B959E;
const VOICE: u32 = 0x4CD6A8;
const IDLE: u32 = 0x56616B;
const HANGUP: u32 = 0xE5534B;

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

    fn device_list(&self, input: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(rows.iter().cloned().enumerate().map(|(i, (id, name))| {
                let on = i == selected;
                div()
                    .id(SharedString::from(format!("{input}-{i}")))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if on { LINE } else { SURFACE }))
                    .border_1()
                    .border_color(rgb(if on { VOICE } else { SURFACE }))
                    .text_color(rgb(if on { TEXT } else { MUTED }))
                    .hover(|s| s.bg(rgb(LINE)))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick(input, id.clone());
                        cx.notify();
                    }))
            }))
    }
}

/// `1.2.3.4:4000/••••` : the key is the secret, never shown.
fn masked(invite: &str) -> String {
    match invite.rsplit_once('/') {
        Some((addr, _)) => format!("{addr}/••••••••"),
        None => String::new(),
    }
}

fn label(text: &'static str) -> impl IntoElement {
    div()
        .mt_5()
        .mb_2()
        .text_sm()
        .text_color(rgb(MUTED))
        .child(text)
}

fn button(
    id: &'static str,
    text: impl Into<SharedString>,
    bg: u32,
    fg: u32,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_4()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .active(|s| s.opacity(0.8))
        .flex()
        .justify_center()
        .child(text.into())
}

impl Render for Voix {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.session.as_ref();
        let talking = connected.is_some_and(|s| s.talking());
        let muted = connected.is_some_and(|s| s.muted());
        // Who is in the call stays visible even when a note (error) shows below it.
        let call = connected.map(|s| {
            let glitches = match s.glitches() {
                0 => String::new(),
                g => format!(" · coupures : {g}"),
            };
            match s.players() {
                _ if s.reconnecting() => format!("Reconnexion…{glitches}"),
                n if n <= 1 => format!("Connecté · seul pour l'instant{glitches}"),
                n => format!("Connecté · {n} personnes{glitches}"),
            }
        });
        let people = connected.map(|s| s.people()).unwrap_or_default();
        let (note, note_color) = match connected.and_then(|s| s.audio_error()) {
            Some(e) => (format!("{e} : choisis un autre périphérique."), HANGUP),
            None => self.status.clone(),
        };
        let invite_text = if self.invite.is_empty() {
            "Aucune invitation".to_string()
        } else {
            masked(&self.invite)
        };
        let (join_text, join_bg, join_fg) = if connected.is_some() {
            ("Raccrocher", HANGUP, TEXT)
        } else if self.connecting {
            ("Connexion…", IDLE, TEXT)
        } else {
            ("Rejoindre", VOICE, BG)
        };
        let tick: Hsla = gpui::white();

        div()
            .id("root")
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(".SystemUIFont")
            .px_6()
            .py_6()
            .child(
                div()
                    .text_3xl()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child("voix"),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Chat vocal chiffré, sur invitation"),
            )
            .child(label("Invitation"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(SURFACE))
                            .font_family(".ZedMono")
                            .text_sm()
                            .text_color(rgb(if self.invite.is_empty() { IDLE } else { TEXT }))
                            .child(invite_text),
                    )
                    .when(connected.is_none() && !self.connecting, |d| {
                        d.child(
                            button("paste", "Coller", SURFACE, TEXT)
                                .border_1()
                                .border_color(rgb(LINE))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.paste(cx);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(label("Ton nom (vu par les autres)"))
            .child({
                let editing = connected.is_none() && self.name_focus.is_focused(window);
                let shown = match (&self.name, editing) {
                    (n, true) => format!("{n}|"),
                    (n, false) if n.is_empty() => "Clique ici pour écrire ton nom".into(),
                    (n, false) => n.clone(),
                };
                div()
                    .id("name")
                    .track_focus(&self.name_focus)
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(if editing { VOICE } else { SURFACE }))
                    .text_sm()
                    .text_color(rgb(if self.name.is_empty() { IDLE } else { TEXT }))
                    .child(shown)
                    // The name travels with each presence: fixed for the whole call.
                    .when(connected.is_none(), |d| {
                        d.cursor_text()
                            .on_click(
                                cx.listener(|this, _, window, _| window.focus(&this.name_focus)),
                            )
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                this.type_name(ev);
                                cx.notify();
                            }))
                    })
            })
            // The call first (join, mute, who is there), the audio settings below.
            .child(
                button("join", join_text, join_bg, join_fg)
                    .mt_5()
                    .py_3()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.connecting {
                            return;
                        }
                        if this.session.is_some() {
                            this.hang_up();
                        } else {
                            this.connect(cx);
                        }
                        cx.notify();
                    })),
            )
            .when_some(
                connected.map(|s| (s.muted(), s.deafened())),
                |d, (muted, deaf)| {
                    // Red while off, labelled with what a click does.
                    let toggle = |id, off: bool, text: [&'static str; 2]| {
                        button(
                            id,
                            text[off as usize],
                            if off { HANGUP } else { SURFACE },
                            TEXT,
                        )
                        .flex_1()
                        .border_1()
                        .border_color(rgb(LINE))
                    };
                    d.child(
                        div()
                            .mt_2()
                            .flex()
                            .gap_2()
                            .child(
                                toggle("mute", muted, ["Couper le micro", "Rétablir le micro"])
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(s) = &this.session {
                                            s.set_muted(!s.muted());
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                toggle("deafen", deaf, ["Couper le son", "Rétablir le son"])
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(s) = &this.session {
                                            s.set_deafened(!s.deafened());
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                },
            )
            .child(
                div()
                    .mt_4()
                    .min_h(px(20.))
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .children(call),
            )
            .children(people.iter().map(person_row))
            .child(
                div()
                    .id("overlay")
                    .mt_2()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .child(if self.overlay_on {
                        "Overlay pendant l'appel : affiché (cliquer pour le masquer)"
                    } else {
                        "Overlay pendant l'appel : masqué (cliquer pour l'afficher)"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.overlay_on = !this.overlay_on;
                        this.save();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .min_h(px(20.))
                    .text_sm()
                    .text_color(rgb(note_color))
                    .child(note),
            )
            .child(label("Micro"))
            .child(
                div()
                    .h(px(10.))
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
                            .top_0()
                            .h_full()
                            .w(px(3.))
                            .rounded_sm()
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
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(rgb(match (muted, talking) {
                                (true, _) => HANGUP,
                                (_, true) => VOICE,
                                _ => MUTED,
                            }))
                            .child(match (muted, talking) {
                                (true, _) => "✕ micro coupé",
                                (_, true) => "● voix envoyée",
                                _ => "○ silence",
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .child(format!("seuil {} dB", self.threshold_db)),
                    )
                    .child(button("lower", "−", SURFACE, TEXT).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.set_threshold(this.threshold_db - 2);
                            cx.notify();
                        },
                    )))
                    .child(button("raise", "+", SURFACE, TEXT).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.set_threshold(this.threshold_db + 2);
                            cx.notify();
                        },
                    ))),
            )
            .child(
                switch(
                    "denoise",
                    "Réduction de bruit (+10 ms de latence)",
                    self.denoise,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.denoise = !this.denoise;
                    this.apply_processing();
                    cx.notify();
                })),
            )
            .child(
                switch(
                    "unecho",
                    "Annulation d'écho, sans casque (+8 ms)",
                    self.unecho,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.unecho = !this.unecho;
                    this.apply_processing();
                    cx.notify();
                })),
            )
            .child(div().mt_3().child(self.device_list(true, cx)))
            .child(
                div()
                    .flex()
                    .items_end()
                    .child(div().flex_1().child(label("Sortie audio")))
                    .child(
                        div()
                            .id("refresh")
                            .mb_2()
                            .text_sm()
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(TEXT)))
                            .child("Actualiser les périphériques")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_devices();
                                cx.notify();
                            })),
                    ),
            )
            .child(self.device_list(false, cx))
            .child(
                div()
                    .mt_3()
                    .text_xs()
                    .text_color(rgb(IDLE))
                    .child("Casque conseillé. Sur haut-parleurs, active l'annulation d'écho."),
            )
    }
}

/// A setting switched by a click: "label : activée / désactivée".
fn switch(id: &'static str, label: &str, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .mt_2()
        .flex()
        .gap_1()
        .text_sm()
        .cursor_pointer()
        .text_color(rgb(MUTED))
        .hover(|s| s.text_color(rgb(TEXT)))
        .child(format!("{label} :"))
        .child(
            div()
                .text_color(rgb(if on { VOICE } else { IDLE }))
                .child(if on { "activée" } else { "désactivée" }),
        )
}

/// One player: their name lit up in green while they talk, red marks when muted or deaf.
fn person_row(p: &Person) -> impl IntoElement {
    let name = match (p.name.as_str(), p.me) {
        ("", _) => "…".to_string(),
        (n, true) => format!("{n} (toi)"),
        (n, false) => n.to_string(),
    };
    div()
        .mt_1()
        .px_3()
        .py_1()
        .flex()
        .gap_2()
        .items_center()
        .rounded_md()
        .bg(rgba(0x0F1316E6)) // BG, slightly see-through over a game
        .border_2()
        .border_color(rgb(if p.talking { VOICE } else { LINE }))
        .text_sm()
        .child(
            div()
                .flex_1()
                .text_color(rgb(if p.talking { VOICE } else { TEXT }))
                .child(name),
        )
        .when(p.muted, |d| {
            d.child(div().text_color(rgb(HANGUP)).child("✕ micro"))
        })
        .when(p.deafened, |d| {
            d.child(div().text_color(rgb(HANGUP)).child("✕ son"))
        })
}

/// The always-on-top window: the call's players, the ones talking lit up, like Discord's overlay.
/// It stays above other windows and full-screen apps but cannot draw inside a game running in
/// exclusive full screen (that needs injecting code into the game).
struct Overlay {
    people: Vec<Person>,
    rows: usize,
}

const OVERLAY_W: f32 = 240.;
const ROW_H: f32 = 36.;

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.people.len() != self.rows {
            self.rows = self.people.len();
            window.resize(size(px(OVERLAY_W), px(ROW_H * self.rows as f32)));
        }
        div()
            .size_full()
            .font_family(".SystemUIFont")
            .children(self.people.iter().map(person_row))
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
        size(px(OVERLAY_W), px(ROW_H * people.len() as f32)),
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
    Application::new().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(460.), px(940.)), cx);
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
