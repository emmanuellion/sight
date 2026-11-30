//! La vidéo dans l'appli de bureau : ce qu'on envoie (caméra, écran) et la scène de l'appel,
//! une grille avec chaque joueur et chaque écran partagé, où un clic agrandit une tuile.

use super::*;
use gpui::{ImageSource, ObjectFit, RenderImage, img};
use std::{collections::HashMap, sync::Arc};
use sight::{
    Reception, VideoFeed,
    capture::{self, Capture, Screen},
    video::{Kind, Picture, Preview, Quality},
};

/// What we send for one video: its capture (dropping it stops all), and our own picture of it.
pub struct Sending {
    pub capture: Capture,
    pub preview: Preview,
}

/// Screen sharing sizes the sharer picks from: label, largest width and height. "Natif" keeps
/// the screen's own size.
pub const SIZES: [(&str, u32, u32); 4] = [
    ("720p", 1280, 720),
    ("1080p", 1920, 1080),
    ("1440p", 2560, 1440),
    ("Natif", 7680, 4320),
];
pub const FPS: [u32; 3] = [15, 30, 60];

/// The screen sharing panel, open: the screens and windows to pick from, the screen picked, and
/// the window picked if one is shared alone.
pub struct SharePanel {
    pub screens: Vec<Screen>,
    pub screen: usize,
    pub windows: Vec<capture::Window>,
    pub window: Option<u32>,
}

/// The quality the sharer picked.
pub fn share_quality(size: usize, fps: u32) -> Quality {
    let (_, width, height) = SIZES[size.min(SIZES.len() - 1)];
    Quality { width, height, fps: fps.clamp(1, 60) } // a bad settings file must not give 0
}

/// One tile of the stage: a player (their camera, else their initial) or a shared screen.
#[derive(Clone)]
struct Tile {
    /// The same from one image to the next: what the focus and the image cache go by.
    key: String,
    label: String,
    picture: Option<Arc<Picture>>,
    /// The player, on a player's tile.
    person: Option<Person>,
    /// Another player's video shown here (by name), or paused: what its button pauses or takes
    /// again.
    stream: Option<(String, Kind)>,
    paused: bool,
    /// Another's screen, taken in its light version (see Reception::Light).
    light: bool,
}

impl PartialEq for Tile {
    fn eq(&self, o: &Tile) -> bool {
        let same_picture = match (&self.picture, &o.picture) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        self.key == o.key
            && self.label == o.label
            && self.person == o.person
            && self.stream == o.stream
            && self.paused == o.paused
            && self.light == o.light
            && same_picture
    }
}

/// The call in the main window: a grid with a tile per player and per shared screen, ours
/// included; a click enlarges a tile. It reads the videos itself, 60 times a second, and draws
/// again only when something changed.
pub struct Stage {
    feed: VideoFeed,
    /// The call's players and our own videos as we send them: set by the main view.
    pub people: Vec<Person>,
    pub mine: Vec<(Kind, Preview)>,
    /// Width taken beside the stage by the sidebar and the chat, while they show.
    pub beside: f32,
    tiles: Vec<Tile>,
    /// The tile shown big, by key.
    focus: Option<String>,
    /// Pictures already turned into GPUI images, by key: redone only for a new picture.
    images: HashMap<String, (Arc<Picture>, Arc<RenderImage>)>,
    _tick: Task<()>,
}

impl Stage {
    pub fn new(feed: VideoFeed, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        Stage {
            feed,
            people: vec![],
            mine: vec![],
            beside: 0.,
            tiles: vec![],
            focus: None,
            images: HashMap::new(),
            _tick: tick,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let mine = |kind| {
            (self.mine.iter().find(|(k, _)| *k == kind)).and_then(|(_, p)| p.lock().unwrap().clone())
        };
        let mut videos = self.feed.videos();
        let paused = self.feed.paused();
        let feed = &self.feed;
        let mut tiles: Vec<Tile> = vec![];
        let mut add = |base: String, label: String, picture: Option<Arc<Picture>>, person, stream: Option<(String, Kind)>, paused| {
            // Two players with the same name: each their own tile.
            let mut key = base.clone();
            for n in 2.. {
                if !tiles.iter().any(|t| t.key == key) {
                    break;
                }
                key = format!("{base}#{n}");
            }
            let light = (stream.as_ref())
                .is_some_and(|(n, k): &(String, Kind)| *k == Kind::Screen && feed.reception(n, *k) == Reception::Light);
            tiles.push(Tile {
                key,
                label,
                picture,
                person,
                stream,
                paused,
                light,
            });
        };
        for p in &self.people {
            // A camera goes to the player by name: unique in the call (see Person::name).
            let picture = if p.me {
                mine(Kind::Camera)
            } else {
                (videos.iter().position(|v| v.kind == Kind::Camera && v.name == p.name))
                    .map(|i| videos.remove(i).picture)
            };
            let name = if p.name.is_empty() { "…" } else { &p.name };
            let label = if p.me { format!("{name} (toi)") } else { name.to_string() };
            let camera = (p.name.clone(), Kind::Camera);
            let off = !p.me && paused.contains(&camera);
            let stream = (off || (!p.me && picture.is_some())).then_some(camera);
            add(format!("p:{}:{}", p.me, p.name), label, picture, Some(p.clone()), stream, off);
        }
        if let Some(picture) = mine(Kind::Screen) {
            add("s:me".into(), "Ton écran".into(), Some(picture), None, None, false);
        }
        // Screens we paused, of players still there: a tile to take them again.
        for (name, _) in paused.iter().filter(|(n, k)| *k == Kind::Screen && self.people.iter().any(|p| !p.me && p.name == *n)) {
            let stream = Some((name.clone(), Kind::Screen));
            add(format!("{:?}:{name}", Kind::Screen), format!("Écran {}", of(name)), None, None, stream, true);
        }
        // Screens, and cameras of players not listed yet.
        for v in videos {
            let name = if v.name.is_empty() { "…" } else { &v.name };
            let label = match v.kind {
                Kind::Camera => name.to_string(),
                Kind::Screen => format!("Écran {}", of(name)),
            };
            let stream = Some((v.name.clone(), v.kind));
            add(format!("{:?}:{}", v.kind, v.name), label, Some(v.picture), None, stream, false);
        }
        if tiles != self.tiles {
            self.tiles = tiles;
            cx.notify();
        }
    }

    /// The GPUI image of a tile's picture: made once per new picture (BGRA, as GPUI wants), the
    /// previous one freed from the GPU, or the window would fill it at 30 images a second.
    fn image(&mut self, key: &str, p: &Arc<Picture>, window: &mut Window) -> Arc<RenderImage> {
        if let Some((pic, image)) = self.images.get(key)
            && Arc::ptr_eq(pic, p)
        {
            return image.clone();
        }
        let mut bgra = p.rgba.clone();
        bgra.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|px| px.swap(0, 2));
        let frame = image::RgbaImage::from_raw(p.width, p.height, bgra)
            .map(image::Frame::new)
            .expect("picture size matches its data");
        let image = Arc::new(RenderImage::new(vec![frame]));
        if let Some((_, old)) = (self.images).insert(key.to_string(), (p.clone(), image.clone())) {
            let _ = window.drop_image(old);
        }
        image
    }
}

/// Columns of the grid and size of its 16:9 tiles that make `n` tiles as big as `w`×`h` allows.
fn grid(n: usize, w: f32, h: f32, gap: f32) -> (usize, f32, f32) {
    (1..=n.max(1))
        .map(|cols| {
            let rows = n.max(1).div_ceil(cols);
            let cw = (w - gap * (cols - 1) as f32) / cols as f32;
            let ch = (h - gap * (rows - 1) as f32) / rows as f32;
            let tw = cw.min(ch * 16. / 9.).max(1.);
            (cols, tw, tw * 9. / 16.)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap()
}

#[test]
fn grid_fills_the_space() {
    // One tile: as wide as the space allows at 16:9.
    assert_eq!(grid(1, 1600., 900., 8.), (1, 1600., 900.));
    // Two side by side in a wide space, stacked in a tall one.
    assert_eq!(grid(2, 1600., 450., 0.).0, 2);
    assert_eq!(grid(2, 800., 900., 0.).0, 1);
    // Four in a 16:9 space: 2×2.
    assert_eq!(grid(4, 1600., 900., 0.).0, 2);
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Images of tiles that are gone: off the GPU too.
        let shown: Vec<String> = self.tiles.iter().map(|t| t.key.clone()).collect();
        for (_, (_, old)) in (self.images).extract_if(|key, _| !shown.contains(key)) {
            let _ = window.drop_image(old);
        }
        if self.focus.as_ref().is_some_and(|f| !shown.contains(f)) {
            self.focus = None;
        }
        let tiles = std::mem::take(&mut self.tiles);
        let images: Vec<Option<Arc<RenderImage>>> = (tiles.iter())
            .map(|t| Some(self.image(&t.key, t.picture.as_ref()?, window)))
            .collect();
        // The stage's room: the window but the sidebar and the chat while they show, the call's
        // buttons and the margins.
        let size = window.viewport_size();
        let w = f32::from(size.width) - self.beside - 2. * STAGE_PAD;
        let h = f32::from(size.height) - CONTROLS_H - 2. * STAGE_PAD;
        let gap = 10.;
        let tile = |i: usize, tw: f32, th: f32, cx: &mut Context<Self>| {
            let t = &tiles[i];
            let key = t.key.clone();
            let talking = t.person.as_ref().is_some_and(|p| p.talking);
            let body = match (&images[i], &t.picture, &t.person) {
                (Some(image), Some(p), _) => {
                    // The picture whole, centered: sized here, GPUI's own fitting keeps the
                    // picture's proportions over the tile's height (a portrait camera came out cropped).
                    let (pw, ph) = (p.width as f32, p.height as f32);
                    let scale = (tw / pw).min(th / ph);
                    img(ImageSource::Render(image.clone()))
                        .w(px(pw * scale))
                        .h(px(ph * scale))
                        .object_fit(ObjectFit::Fill)
                        .into_any_element()
                }
                (_, _, Some(p)) => {
                    let name = if p.name.is_empty() { "…" } else { &p.name };
                    avatar(name, talking, (tw.min(th) * 0.34).clamp(28., 120.)).into_any_element()
                }
                _ if t.paused => div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(icon("eye-off", 28., MUTED))
                    .child("Pas reçu")
                    .into_any_element(),
                _ => div().into_any_element(),
            };
            // Another's video: a button to stop receiving it (on hover), or to take it again.
            let toggle = t.stream.clone().map(|(name, kind)| {
                let (paused, feed) = (t.paused, self.feed.clone());
                let what = match kind {
                    Kind::Camera => "la caméra",
                    Kind::Screen => "l'écran",
                };
                let tip = SharedString::from(match paused {
                    true => format!("Recevoir à nouveau {what}"),
                    false => format!("Ne plus recevoir {what} (ménage ta connexion, sans le dire)"),
                });
                div()
                    .id(SharedString::from(format!("pause-{i}")))
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .h(px(28.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(RADIUS - 2.))
                    .bg(rgba(BG << 8 | 0xCC))
                    .text_xs()
                    .cursor_pointer()
                    .when(!paused, |d| d.opacity(0.).group_hover(key.clone(), |s| s.opacity(1.)))
                    .hover(|s| s.bg(rgb(LINE)))
                    .child(icon(if paused { "eye" } else { "eye-off" }, 14., TEXT))
                    .when(paused, |d| d.child("Reprendre"))
                    .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone())).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        feed.set_reception(&name, kind, if paused { Reception::Full } else { Reception::Off });
                        cx.stop_propagation(); // not a click on the tile (no enlarging)
                        this.refresh(cx);
                    }))
            });
            // Another's screen, received: its light version (less to download) or as sent.
            let quality = (t.stream.clone()).filter(|(_, k)| *k == Kind::Screen && !t.paused).map(|(name, kind)| {
                let (light, feed) = (t.light, self.feed.clone());
                let tip = SharedString::from(match light {
                    true => "Version légère reçue (5 images/s). Clique pour la qualité normale.",
                    false => "Recevoir une version légère : bien moins de débit, le texte reste lisible.",
                });
                div()
                    .id(SharedString::from(format!("light-{i}")))
                    .absolute()
                    .top(px(8.))
                    .right(px(44.))
                    .h(px(28.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS - 2.))
                    .bg(rgba(BG << 8 | 0xCC))
                    .border_1()
                    .border_color(rgb(if light { VOICE } else { LINE }))
                    .text_xs()
                    .text_color(rgb(if light { VOICE } else { TEXT }))
                    .cursor_pointer()
                    .when(!light, |d| d.opacity(0.).group_hover(key.clone(), |s| s.opacity(1.)))
                    .hover(|s| s.bg(rgb(LINE)))
                    .child("Économe")
                    .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone())).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let r = if light { Reception::Full } else { Reception::Light };
                        feed.set_reception(&name, kind, r);
                        cx.stop_propagation();
                        this.refresh(cx);
                    }))
            });
            let muted = t.person.as_ref().is_some_and(|p| p.muted);
            let deaf = t.person.as_ref().is_some_and(|p| p.deafened);
            div()
                .id(SharedString::from(format!("tile-{i}")))
                .w(px(tw))
                .h(px(th))
                .flex_none()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(TILE_RADIUS))
                .overflow_hidden()
                .bg(rgb(SURFACE))
                .cursor_pointer()
                .group(key.clone())
                .hover(|s| s.bg(rgb(LINE))) // seen around a picture, and behind an initial
                .child(body)
                // The ring of who talks: drawn over the picture, it never moves it.
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(TILE_RADIUS))
                        .border_2()
                        .border_color(if talking {
                            rgb(VOICE).into()
                        } else {
                            gpui::transparent_black()
                        }),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .bottom(px(8.))
                        .max_w(px((tw - 16.).max(0.)))
                        .h(px(24.))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .rounded(px(RADIUS - 2.))
                        .bg(rgba(BG << 8 | 0xCC))
                        .text_xs()
                        .child(div().truncate().child(t.label.clone()))
                        .when_some(t.person.as_ref().filter(|p| !p.me), |d, p| {
                            d.child(super::signal(("tile-signal", i), p))
                        })
                        .when(muted, |d| d.child(icon("mic-off", 12., HANGUP)))
                        .when(deaf, |d| d.child(icon("headphones-off", 12., HANGUP)))
                        .when(t.paused && t.person.is_some(), |d| d.child(icon("eye-off", 12., MUTED))),
                )
                .children(toggle)
                .children(quality)
                .on_click(cx.listener(move |this, _, _, cx| {
                    // A click enlarges the tile; on the big one, back to the grid.
                    this.focus = (this.focus.as_ref() != Some(&key)).then(|| key.clone());
                    cx.notify();
                }))
        };
        let body = match self.focus.clone() {
            Some(focus) if tiles.len() > 1 => {
                // The chosen tile big, the others in a strip below.
                let strip = 96.;
                let big = tiles.iter().position(|t| t.key == focus).unwrap_or(0);
                let (_, bw, bh) = grid(1, w, h - strip - gap, 0.);
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(gap))
                    // Fades in, once per tile enlarged (its id names it).
                    .child(tile(big, bw, bh, cx).with_animation(
                        SharedString::from(format!("enlarged-{focus}")),
                        Animation::new(DUR_BASE).with_easing(ease_out_quint()),
                        |d, t| d.opacity(t),
                    ))
                    .child({
                        // As wide as the stage at most: narrower tiles when there are many.
                        let n = (tiles.len() - 1) as f32;
                        let sw = ((w - gap * (n - 1.)) / n).min(strip * 16. / 9.);
                        div().flex().gap(px(gap)).children(
                            (0..tiles.len()).filter(|i| *i != big).map(|i| tile(i, sw, sw * 9. / 16., cx)),
                        )
                    })
                    .into_any_element()
            }
            _ => {
                let (cols, tw, th) = grid(tiles.len(), w, h, gap);
                div()
                    .w(px(cols as f32 * tw + (cols - 1) as f32 * gap))
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(gap))
                    .children((0..tiles.len()).map(|i| tile(i, tw, th, cx)))
                    .into_any_element()
            }
        };
        self.tiles = tiles;
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(body)
    }
}

/// "de Léa", "d'Alice": elided before a vowel or a mute h.
fn of(name: &str) -> String {
    let first = (name.chars().next()).and_then(|c| c.to_lowercase().next());
    match first {
        Some(
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h' | 'à' | 'â' | 'é' | 'è' | 'ê' | 'î' | 'ô' | 'û',
        ) => {
            format!("d'{name}")
        }
        _ => format!("de {name}"),
    }
}

#[test]
fn names_are_elided() {
    assert_eq!(of("Alice"), "d'Alice");
    assert_eq!(of("Émile"), "d'Émile");
    assert_eq!(of("Bob"), "de Bob");
}

/// A small option button: the picked one stands out (screen, size, frame rate).
pub fn choice(id: SharedString, text: String, picked: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(30.))
        .px_3()
        .flex()
        .items_center()
        .rounded(px(RADIUS - 2.))
        .border_1()
        .border_color(rgb(if picked { VOICE } else { LINE }))
        .bg(rgb(if picked { LINE } else { SURFACE }))
        .text_sm()
        .text_color(rgb(if picked { TEXT } else { MUTED }))
        .cursor_pointer()
        .when(!picked, |d| d.hover(|s| s.bg(rgb(LINE)).text_color(rgb(TEXT))))
        .child(text)
}
