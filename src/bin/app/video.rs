//! La vidéo dans l'appli de bureau : ce qu'on envoie (caméra, écran) et la fenêtre « Vidéo »,
//! une grille de tous les flux où un clic en agrandit un.

use super::*;
use gpui::{ImageSource, ObjectFit, RenderImage, img};
use std::{collections::HashMap, sync::Arc};
use voix::{
    VideoFeed,
    capture::{Capture, Screen},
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

/// The screen sharing panel, open: the screens to pick from and the one picked.
pub struct SharePanel {
    pub screens: Vec<Screen>,
    pub screen: usize,
}

/// The quality the sharer picked.
pub fn share_quality(size: usize, fps: u32) -> Quality {
    let (_, width, height) = SIZES[size.min(SIZES.len() - 1)];
    Quality { width, height, fps }
}

/// One tile of the video window.
struct Tile {
    label: String,
    picture: Arc<Picture>,
}

/// The video window: every video of the call, ours included. It reads the call itself on its
/// own timer (30 times a second), so the main window never has to push images to it.
pub struct VideoWall {
    feed: VideoFeed,
    /// Our own videos as we send them: kind and picture.
    pub mine: Vec<(Kind, Preview)>,
    tiles: Vec<Tile>,
    /// The tile shown big, by label.
    focus: Option<String>,
    /// Pictures already turned into GPUI images, by label: redone only for a new picture.
    images: HashMap<String, (Arc<Picture>, Arc<RenderImage>)>,
    _tick: Task<()>,
}

impl VideoWall {
    fn new(feed: VideoFeed, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        VideoWall {
            feed,
            mine: vec![],
            tiles: vec![],
            focus: None,
            images: HashMap::new(),
            _tick: tick,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let mut tiles: Vec<Tile> = (self.mine.iter())
            .filter_map(|(kind, preview)| {
                let picture = preview.lock().unwrap().clone()?;
                let label = match kind {
                    Kind::Camera => "Ta caméra".to_string(),
                    Kind::Screen => "Ton écran".to_string(),
                };
                Some(Tile { label, picture })
            })
            .collect();
        tiles.extend(self.feed.videos().into_iter().map(|v| {
            let name = if v.name.is_empty() { "…" } else { &v.name };
            let label = match v.kind {
                Kind::Camera => format!("Caméra {}", of(name)),
                Kind::Screen => format!("Écran {}", of(name)),
            };
            Tile {
                label,
                picture: v.picture,
            }
        }));
        let changed = tiles.len() != self.tiles.len()
            || (tiles.iter().zip(&self.tiles))
                .any(|(a, b)| a.label != b.label || !Arc::ptr_eq(&a.picture, &b.picture));
        if changed {
            self.tiles = tiles;
            cx.notify();
        }
    }

    /// The GPUI image of a tile: made once per new picture (BGRA, as GPUI wants), the previous one
    /// freed from the GPU, or the window would fill it at 30 images a second.
    fn image(&mut self, tile: &Tile, window: &mut Window) -> Arc<RenderImage> {
        if let Some((pic, image)) = self.images.get(&tile.label)
            && Arc::ptr_eq(pic, &tile.picture)
        {
            return image.clone();
        }
        let p = &tile.picture;
        let mut bgra = p.rgba.clone();
        bgra.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|px| px.swap(0, 2));
        let frame = image::RgbaImage::from_raw(p.width, p.height, bgra)
            .map(image::Frame::new)
            .expect("picture size matches its data");
        let image = Arc::new(RenderImage::new(vec![frame]));
        if let Some((_, old)) = (self.images).insert(tile.label.clone(), (p.clone(), image.clone()))
        {
            let _ = window.drop_image(old);
        }
        image
    }
}

impl Render for VideoWall {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Images of tiles that are gone: off the GPU too.
        let shown: Vec<String> = self.tiles.iter().map(|t| t.label.clone()).collect();
        for (_, (_, old)) in (self.images).extract_if(|label, _| !shown.contains(label)) {
            let _ = window.drop_image(old);
        }
        if self.focus.as_ref().is_some_and(|f| !shown.contains(f)) {
            self.focus = None;
        }
        let tiles = std::mem::take(&mut self.tiles);
        let images: Vec<Arc<RenderImage>> = tiles.iter().map(|t| self.image(t, window)).collect();
        let size = window.viewport_size();
        let (pad, gap) = (12., 8.);
        let (w, h) = (
            f32::from(size.width) - 2. * pad,
            f32::from(size.height) - 2. * pad,
        );
        let tile = |i: usize, t: &Tile, tw: f32, th: f32, cx: &mut Context<Self>| {
            let label = t.label.clone();
            // The picture whole, centered: sized here, GPUI's own fitting keeps the picture's
            // proportions over the tile's height (a portrait camera came out cropped).
            let (pw, ph) = (t.picture.width as f32, t.picture.height as f32);
            let scale = (tw / pw).min(th / ph);
            div()
                .id(SharedString::from(format!("tile-{i}")))
                .w(px(tw))
                .h(px(th))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS))
                .overflow_hidden()
                .bg(rgb(SURFACE))
                .cursor_pointer()
                .child(
                    img(ImageSource::Render(images[i].clone()))
                        .w(px(pw * scale))
                        .h(px(ph * scale))
                        .object_fit(ObjectFit::Fill),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .bottom(px(8.))
                        .px_2()
                        .py_1()
                        .rounded(px(RADIUS - 2.))
                        .bg(rgba(0x0F1316CC))
                        .text_xs()
                        .child(t.label.clone()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    // A click enlarges the tile; on the big one, back to the grid.
                    this.focus = (this.focus.as_ref() != Some(&label)).then(|| label.clone());
                    cx.notify();
                }))
        };
        let body = match self.focus.clone() {
            Some(focus) => {
                // The chosen video big, the others in a strip below.
                let strip = if tiles.len() > 1 { 96. } else { 0. };
                let big = tiles.iter().position(|t| t.label == focus).unwrap_or(0);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(gap))
                    .child(tile(
                        big,
                        &tiles[big],
                        w,
                        h - strip - gap * (strip > 0.) as u8 as f32,
                        cx,
                    ))
                    .when(strip > 0., |d| {
                        d.child(
                            div().flex().gap(px(gap)).children(
                                (tiles.iter().enumerate())
                                    .filter(|(i, _)| *i != big)
                                    .map(|(i, t)| tile(i, t, strip * 16. / 9., strip, cx)),
                            ),
                        )
                    })
                    .into_any_element()
            }
            None if tiles.is_empty() => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(MUTED))
                .child("Personne ne montre de vidéo pour l'instant.")
                .into_any_element(),
            None => {
                // A grid as square as possible, every tile the same size.
                let n = tiles.len();
                let cols = (n as f32).sqrt().ceil() as usize;
                let rows = n.div_ceil(cols);
                let tw = (w - gap * (cols - 1) as f32) / cols as f32;
                let th = (h - gap * (rows - 1) as f32) / rows as f32;
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(gap))
                    .children(
                        tiles
                            .iter()
                            .enumerate()
                            .map(|(i, t)| tile(i, t, tw, th, cx)),
                    )
                    .into_any_element()
            }
        };
        self.tiles = tiles;
        div()
            .size_full()
            .p(px(pad))
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(".SystemUIFont")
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

/// Opens the video window next to the main one: resizable, can go to another screen.
pub fn open_wall(feed: VideoFeed, cx: &mut App) -> Option<WindowHandle<VideoWall>> {
    let bounds = Bounds::centered(None, size(px(960.), px(600.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("voix : vidéo".into()),
                ..Default::default()
            }),
            focus: false,
            ..Default::default()
        },
        |_, cx| cx.new(|cx| VideoWall::new(feed, cx)),
    )
    .ok()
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
        .child(text)
}
