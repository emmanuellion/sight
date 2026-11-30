//! The call's chat beside it: bubbles with their answers, reactions and files, and the field to
//! write one. Files go in with the paperclip, dropped on the chat or pasted (an image copied);
//! images show in it. Any emoji can react: the last used are offered first, the others in a picker.

use super::*;
use gpui::{
    AnyElement, ClipboardEntry, ExternalPaths, HighlightStyle, ImageFormat, ObjectFit, PathPromptOptions,
    ScrollStrategy, StyledText, UniformListScrollHandle, img, uniform_list,
};
use sight::{EMOJIS, SharedFile, Transfer, used_emoji};
use std::{fs::File, ops::Range, sync::LazyLock};

/// Others' images up to this size are fetched as they come, to show in the chat.
const PREVIEW_MAX: u64 = 25 << 20;
/// How many of the others' latest images are fetched by themselves.
const PREVIEWS: usize = 10;
/// Emojis per row of the picker.
const EMOJI_COLUMNS: usize = 8;

/// Every emoji, in order: (its group, the emoji, its search words without accents); and the
/// groups: (name, first emoji's place).
struct EmojiList {
    all: Vec<(usize, &'static str, String)>,
    groups: Vec<(&'static str, usize)>,
}

static EMOJI_LIST: LazyLock<EmojiList> = LazyLock::new(|| {
    let (mut all, mut groups) = (vec![], vec![]);
    for line in EMOJIS.lines() {
        match line.strip_prefix('#') {
            Some(group) => groups.push((group, all.len())),
            None => {
                let (emoji, words) = line.split_once('\t').unwrap_or((line, ""));
                all.push((groups.len().saturating_sub(1), emoji, plain(words)));
            }
        }
    }
    EmojiList { all, groups }
});

/// Lowercase, French accents removed: "Cœur" and "coeur" find the same.
fn plain(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect::<String>()
        .replace('œ', "oe")
}

/// The emojis matching every word of `query` (all of them for none).
fn find_emojis(query: &str) -> Vec<&'static str> {
    let words: Vec<String> = plain(query).split_whitespace().map(String::from).collect();
    (EMOJI_LIST.all.iter())
        .filter(|(_, _, w)| words.iter().all(|q| w.split(' ').any(|word| word.starts_with(q.as_str()))))
        .map(|(_, e, _)| *e)
        .collect()
}

fn is_image(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase());
    matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"))
}

/// "2,3 Mo".
fn size_text(n: u64) -> String {
    let f = |d: u64, unit: &str| format!("{:.1} {unit}", n as f64 / d as f64).replace('.', ",");
    match n {
        n if n < 1 << 10 => format!("{n} o"),
        n if n < 1 << 20 => format!("{} Ko", n >> 10),
        n if n < 1 << 30 => f(1 << 20, "Mo"),
        _ => f(1 << 30, "Go"),
    }
}

/// The @names of a message, as places in its text (an @ that starts a word, then letters).
fn mention_runs(text: &str) -> Vec<Range<usize>> {
    let mut runs = vec![];
    for (i, _) in text.match_indices('@') {
        if text[..i].ends_with(char::is_alphanumeric) {
            continue;
        }
        let len: usize = (text[i + 1..].chars())
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
            .map(char::len_utf8)
            .sum();
        if len > 0 {
            runs.push(i..i + 1 + len);
        }
    }
    runs
}

/// Where others' images are fetched to show them, and pasted images kept to send them: emptied
/// at each start and hang-up. Beside the settings, not in the system's temporary folder: on
/// Linux that one is every account's, and another could plant links there for us to write through.
pub(super) fn preview_dir() -> PathBuf {
    match super::config_path().as_deref().and_then(std::path::Path::parent) {
        Some(settings) => settings.join("apercus"),
        None => std::env::temp_dir().join("sight-apercus"),
    }
}

/// The user's Downloads folder, where files are offered to be saved.
fn downloads() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    home.map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_else(std::env::temp_dir)
}

/// The emoji picker, open on one message.
pub(super) struct Picker {
    /// The message it reacts to.
    to: u32,
    pub(super) query: String,
    pub(super) focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl Sight {
    /// The chat field, typed like the name field. Enter sends (as an answer if one is picked),
    /// Escape drops the answer, Tab completes an @name, Ctrl/Cmd+V pastes text or an image.
    pub(super) fn type_chat(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let text = match k.key.as_str() {
            "backspace" if k.modifiers.control || k.modifiers.alt => {
                pop_word(&mut self.draft);
                return;
            }
            "backspace" => {
                self.draft.pop();
                return;
            }
            "escape" => {
                if self.editing_msg.take().is_some() {
                    self.draft.clear();
                }
                (self.replying, self.picking, self.deleting) = (None, None, None);
                return;
            }
            "tab" => {
                self.complete_mention();
                return;
            }
            "enter" => {
                if let Some(s) = &self.session {
                    match (self.editing_msg.take(), self.replying.take()) {
                        (Some(to), _) => s.edit(to, &self.draft),
                        (None, Some((to, ..))) => s.send_reply(to, &self.draft),
                        (None, None) => s.send_chat(&self.draft),
                    }
                }
                self.draft.clear();
                return;
            }
            "v" if k.modifiers.control || k.modifiers.platform => {
                let Some(item) = cx.read_from_clipboard() else { return };
                for entry in item.entries() {
                    if let ClipboardEntry::Image(image) = entry {
                        self.send_pasted(image.format, &image.bytes);
                    }
                }
                item.text().unwrap_or_default()
            }
            // Typed text comes through the input handler (see input).
            _ => return,
        };
        self.push_draft(&text);
        if let Some(s) = self.session.as_ref().filter(|_| !text.is_empty()) {
            s.typing();
        }
    }

    pub(super) fn push_draft(&mut self, text: &str) {
        // A pasted line break or tab: a space, not two words glued together.
        let text = text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ");
        for c in text.chars().filter(|c| !c.is_control()) {
            if self.draft.len() + c.len_utf8() > CHAT_TEXT {
                break;
            }
            self.draft.push(c);
        }
    }

    /// An image pasted: saved as a file, then shared like one.
    fn send_pasted(&mut self, format: ImageFormat, bytes: &[u8]) {
        let ext = match format {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
            ImageFormat::Gif => "gif",
            ImageFormat::Svg => "svg",
            ImageFormat::Bmp => "bmp",
            ImageFormat::Tiff => "tiff",
            #[allow(unreachable_patterns)]
            _ => "img",
        };
        self.pasted += 1;
        let name = format!("image-collee-{}.{ext}", self.pasted);
        let dir = preview_dir();
        let path = dir.join(&name);
        let saved = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, bytes));
        match saved {
            Ok(()) => self.send_paths(&[path]),
            Err(e) => self.status = (format!("Image collée non envoyée : {e}"), HANGUP),
        }
    }

    /// "@Lé" then Tab: "@Léa ", the first player whose name starts so (or @tous).
    fn complete_mention(&mut self) {
        let Some(s) = &self.session else { return };
        let Some(at) = self.draft.rfind('@') else { return };
        let typed = self.draft[at + 1..].to_lowercase();
        let others = s.people().into_iter().filter(|p| !p.me && !p.name.is_empty());
        let found = (others.map(|p| p.name).chain(["tous".to_string()]))
            .find(|n| n.to_lowercase().starts_with(&typed) && n.to_lowercase() != typed);
        if let Some(name) = found {
            self.draft.truncate(at + 1);
            self.push_draft(&format!("{name} "));
        }
    }

    /// The chat changed (`chat_version`): taken again whole, reactions included.
    pub(super) fn chat_changed(&mut self, s: &Session) {
        let all = s.chat(0);
        if all.len() > self.chat.len() {
            self.chat_scroll.scroll_to_bottom();
        }
        self.chat = all;
        // The history, which comes in right after joining, is no news (nor its @).
        let synced = s.chat_synced();
        if self.chat_panel.open || !synced {
            self.chat_seen = self.chat.len();
        }
        if !synced {
            return; // its last images once it is all in, not each batch's
        }
        // Others' last images and videos, fetched to show them (not all of a long chat's at once:
        // the older ones load on a click).
        let shown = |name: &str| is_image(name) || player::is_video(name);
        let images = (self.chat.iter().rev())
            .filter_map(|l| l.file.as_ref().filter(|f| !l.me && shown(&f.name) && f.size <= PREVIEW_MAX))
            .take(PREVIEWS);
        // And link previews' images, ours included (back from the server like the others').
        let link_images = (self.chat.iter().rev())
            .filter_map(|l| l.link.as_ref()?.image.as_ref())
            .filter(|f| f.size <= PREVIEW_MAX)
            .take(PREVIEWS);
        let wanted: Vec<SharedFile> = images.chain(link_images).cloned().collect();
        for f in wanted {
            if self.previews.contains_key(&f.id) {
                continue;
            }
            let dir = preview_dir();
            let _ = std::fs::create_dir_all(&dir);
            // Named by its id: a long name in another script can pass the 255 bytes a file name may have.
            let ext = f.name.rsplit_once('.').map_or("", |(_, e)| e);
            let path = dir.join(format!("{:x}.{ext}", u64::from_be_bytes(f.id)));
            if let Ok(file) = File::options().read(true).write(true).create(true).truncate(true).open(&path) {
                s.fetch(&f, file, Some(path.clone()));
                self.previews.insert(f.id, path);
            }
        }
    }

    /// Our messages with a link, once each: their page read in the background, then its preview
    /// (and image) attached to the message, for everyone. Only the author's app reads the page.
    pub(super) fn preview_links(&mut self, cx: &mut Context<Self>) {
        let jobs: Vec<(u32, String)> = (self.chat.iter())
            .filter(|l| l.me && l.link.is_none() && !l.deleted && l.file.is_none())
            .filter_map(|l| Some((l.index?, sight::links::first_link(&l.text)?.to_string())))
            .collect();
        for (index, url) in jobs {
            // With its link: after a server restart, a new message of ours may take an old number.
            if !self.previewed.insert((index, url.clone())) {
                continue;
            }
            cx.spawn(async move |this, cx| {
                let dir = preview_dir();
                let link = url.clone();
                let found = cx.background_executor().spawn(async move { read_link(&link, &dir, index) }).await;
                let _ = this.update(cx, |this, _| {
                    // Still that message of ours: not another call's message with the same number.
                    let same = (this.chat.iter())
                        .any(|l| l.me && l.index == Some(index) && sight::links::first_link(&l.text) == Some(url.as_str()));
                    if let (Some(s), Some((page, image)), true) = (&this.session, found, same) {
                        s.attach_preview(index, &page.title, &page.description, &page.site, image);
                    }
                });
            })
            .detach();
        }
    }

    /// Reacts to message `to` with `emoji` (or takes it back), and keeps it among the recent.
    fn react(&mut self, to: u32, emoji: &str) {
        if let Some(s) = &self.session {
            s.react(to, emoji);
        }
        self.recent_emojis = used_emoji(&self.recent_emojis, emoji);
        (self.picking, self.picker) = (None, None);
        self.save();
    }

    /// Asks which files to share.
    fn attach(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: true, directories: false, multiple: true, prompt: None };
        let picked = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    this.send_paths(&paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Shares these files in the chat (folders are skipped).
    fn send_paths(&mut self, paths: &[PathBuf]) {
        let Some(s) = &self.session else { return };
        for p in paths.iter().filter(|p| p.is_file()) {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let sent = File::open(p).map_err(|e| e.to_string());
            if let Err(e) = sent.and_then(|f| s.send_file(f, &name, Some(p.clone()))) {
                self.status = (format!("{name} : {e}"), HANGUP);
            }
        }
    }

    /// Asks where to save a file, then fetches it there.
    fn download(&mut self, f: SharedFile, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_new_path(&downloads(), Some(&f.name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            let _ = this.update(cx, |this, cx| {
                let Some(s) = &this.session else { return };
                match File::options().read(true).write(true).create(true).truncate(true).open(&path) {
                    Ok(file) => s.fetch(&f, file, Some(path)),
                    Err(e) => this.status = (format!("Enregistrement impossible : {e}"), HANGUP),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves a copy of an image fetched to show it.
    fn save_copy(&mut self, from: PathBuf, name: String, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_new_path(&downloads(), Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            if let Err(e) = std::fs::copy(&from, &path) {
                let _ = this.update(cx, |this, cx| {
                    this.status = (format!("Enregistrement impossible : {e}"), HANGUP);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Beside the call: the messages, oldest first, and the field to write one.
    pub(super) fn chat_view(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.draft_focus.is_focused(window);
        let transfers = self.session.as_ref().map(Session::transfers).unwrap_or_default();
        // shortcut: the last 200 lines only (the server keeps up to 2000, all rebuilt at every
        // frame otherwise); a virtual list (gpui::list) if older ones must be scrolled back to.
        let first = self.chat.len().saturating_sub(200);
        let lines = (self.chat[first..].iter().enumerate())
            .map(|(i, l)| {
                // The author's name once per run of their messages.
                let run = first + i > 0 && {
                    let prev = &self.chat[first + i - 1];
                    prev.name == l.name && prev.me == l.me
                };
                self.message(first + i, l, !run, &transfers, cx)
            })
            .collect::<Vec<_>>();
        // Ours on their way, and those that failed until dismissed.
        let sending: Vec<_> = (transfers.iter())
            .filter(|t| t.up && t.end != Some(Ok(())) && !self.dismissed.contains(&t.id))
            .map(|t| self.sending_row(t, cx))
            .collect();
        div()
            .id("chat-panel")
            .w(px(CHAT_W))
            .flex_none()
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(SIDEBAR))
            .border_l_1()
            .border_color(rgb(LINE))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(rgb(SURFACE)).border_color(rgb(VOICE)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.send_paths(paths.paths());
                cx.notify();
            }))
            .child(
                div()
                    .px_4()
                    .pt_4()
                    .pb_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Chat de l'appel"),
            )
            .children(self.pinned_strip(first, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .relative()
                    .child(
                        div()
                            .id("chat")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.chat_scroll)
                            .px_3()
                            .pb_2()
                            .flex()
                            .flex_col()
                            .when(self.chat.is_empty(), |d| {
                                d.child(div().px_1().text_sm().text_color(rgb(IDLE)).child(
                                    "Les messages et les fichiers restent tant que quelqu'un est dans l'appel. Glisse ou colle un fichier ici pour le partager (1 Go au plus).",
                                ))
                            })
                            .children(lines),
                    )
                    .children(scrollbar(&self.chat_scroll)),
            )
            .children(sending)
            .children(typing_line(self.session.as_ref().map(Session::typers).unwrap_or_default()))
            .when(self.editing_msg.is_some(), |d| {
                d.child(
                    div()
                        .mx_3()
                        .mt_2()
                        .pl_3()
                        .pr_1()
                        .py_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(RADIUS))
                        .bg(rgb(SURFACE))
                        .text_xs()
                        .child(icon("pencil", 12., VOICE))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_color(rgb(MUTED))
                                .child("Modification · Entrée pour enregistrer"),
                        )
                        .child(icon_button("edit-off", "x", "Annuler").on_click(cx.listener(|this, _, _, cx| {
                            this.editing_msg = None;
                            this.draft.clear();
                            cx.notify();
                        }))),
                )
            })
            .when_some(self.replying.as_ref(), |d, (_, name, excerpt)| {
                d.child(
                    div()
                        .mx_3()
                        .mt_2()
                        .pl_3()
                        .pr_1()
                        .py_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(RADIUS))
                        .bg(rgb(SURFACE))
                        .text_xs()
                        .child(icon("reply", 12., VOICE))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .text_color(rgb(MUTED))
                                .child(format!("Réponse à {name} · {excerpt}")),
                        )
                        .child(icon_button("reply-off", "x", "Ne plus répondre").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.replying = None;
                                cx.notify();
                            },
                        ))),
                )
            })
            .child(
                // The whole width: the paperclip at its left end, inside the field.
                div()
                    .id("draft")
                    .track_focus(&self.draft_focus)
                    .m_3()
                    .min_h(px(40.))
                    .pl_1()
                    .pr_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(20.))
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(if editing { VOICE } else { SURFACE }))
                    .cursor_text()
                    .on_click(cx.listener(|this, _, window, _| window.focus(&this.draft_focus)))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        this.type_chat(ev, cx);
                        cx.notify();
                    }))
                    .relative()
                    .child(input::text_input(&self.draft_focus, cx))
                    .child(
                        icon_button("attach", "paperclip", "Partager un fichier (1 Go au plus)")
                            .size(px(32.))
                            .rounded_full()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.attach(cx)
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_sm()
                            .text_color(rgb(if self.draft.is_empty() && !editing { IDLE } else { TEXT }))
                            .child(match (self.draft.as_str(), editing) {
                                (d, true) => format!("{d}|"),
                                ("", false) => "Écrire un message…".to_string(),
                                (d, false) => d.to_string(),
                            }),
                    ),
            )
            .children(self.picker.as_ref().map(|p| self.emoji_picker(p, window, cx)))
    }

    /// One message, as a bubble: ours on the right in green, the others' on the left with their
    /// name above the first of a run (a click names them in the field). What it answers inside
    /// it, its reactions below; on hover, buttons to react and to answer beside it. Its @names
    /// stand out.
    fn message(&self, i: usize, l: &ChatLine, first: bool, transfers: &[Transfer], cx: &mut Context<Self>) -> AnyElement {
        if l.name.is_empty() {
            // A note from sight: a message that could not go.
            let note = div().my_1().text_xs().text_color(rgb(HANGUP)).child(l.text.clone());
            return note.into_any_element();
        }
        let group = SharedString::from(format!("msg-{i}"));
        let index = l.index;
        let (fill, ink) = if l.me { (VOICE, BG) } else { (SURFACE, TEXT) };
        let name = l.name.clone();
        let who = (first && !l.me).then(|| {
            div()
                .id(("who", i))
                .mb_1()
                .ml_3()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(TEXT)))
                .child(name.clone())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.push_draft(&format!("@{name} "));
                    window.focus(&this.draft_focus);
                    cx.notify();
                }))
        });
        let excerpt: String = l.text.chars().take(80).collect();
        let author = l.name.clone();
        // Over the message's top corner, away from the bubble: beside it, five buttons would
        // push a wide bubble out of the panel. Hidden, they take no clicks.
        let actions = div()
            .absolute()
            .top_0()
            .when(l.me, |d| d.left_0())
            .when(!l.me, |d| d.right_0())
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(RADIUS))
            .bg(rgb(SIDEBAR))
            .border_1()
            .border_color(rgb(LINE))
            .shadow_md()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            // Over the bubble or the name: a click here must not open the image, play the
            // video or name its author too.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(index, |d, index| {
                d.child(icon_button(("react", i), "smile-plus", "Réagir").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.picking = (this.picking != Some(index)).then_some(index);
                        cx.notify();
                    },
                )))
                .child(icon_button(("answer", i), "reply", "Répondre").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.replying = Some((index, author.clone(), excerpt.clone()));
                        this.editing_msg = None;
                        window.focus(&this.draft_focus);
                        cx.notify();
                    },
                )))
            })
            .when_some(index.filter(|_| !l.deleted), |d, index| {
                let tip = if l.pinned { "Désépingler" } else { "Épingler en haut du chat" };
                d.child(icon_button(("pin", i), "pin", tip).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = &this.session {
                        s.pin(index);
                    }
                    cx.notify();
                })))
            })
            // Ours: change its text, or take it back (a second click, so a slip deletes nothing).
            .when_some(index.filter(|_| l.me && l.file.is_none()), |d, index| {
                let text = l.text.clone();
                d.child(icon_button(("edit", i), "pencil", "Modifier").on_click(cx.listener(
                    move |this, _, window, cx| {
                        (this.editing_msg, this.replying) = (Some(index), None);
                        this.draft.clear();
                        this.push_draft(&text);
                        window.focus(&this.draft_focus);
                        cx.notify();
                    },
                )))
            })
            .when_some(index.filter(|_| l.me), |d, index| {
                let sure = self.deleting == Some(index);
                let tip = if sure { "Clique encore pour supprimer" } else { "Supprimer" };
                d.child(
                    icon_button(("delete", i), "trash", tip)
                        .when(sure, |b| b.bg(rgb(HANGUP)).hover(|s| s.bg(rgb(HANGUP))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match this.deleting.take() {
                                Some(x) if x == index => {
                                    if let Some(s) = &this.session {
                                        s.delete(index);
                                    }
                                    if this.editing_msg == Some(index) {
                                        this.editing_msg = None;
                                        this.draft.clear();
                                    }
                                }
                                _ => this.deleting = Some(index),
                            }
                            cx.notify();
                        })),
                )
            });
        let quote = l.reply.as_ref().map(|(_, name, excerpt)| {
            div()
                .mb_1()
                .px_2()
                .py_1()
                .rounded(px(8.))
                .bg(rgba(BG << 8 | 0x33))
                .text_xs()
                .text_color(rgb(ink))
                .opacity(0.8)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
                .child(div().truncate().child(excerpt.clone()))
        });
        let text = {
            let mention = HighlightStyle {
                font_weight: Some(FontWeight::BOLD),
                color: Some(rgb(if l.me { BG } else { VOICE }).into()),
                ..Default::default()
            };
            let runs = mention_runs(&l.text).into_iter().map(|r| (r, mention));
            StyledText::new(l.text.clone()).with_highlights(runs)
        };
        // Rounder away from the author's side, tighter where a run goes on.
        let corner = px(if first { 4. } else { 16. });
        let bubble = match &l.file {
            _ if l.deleted => div()
                .px_3()
                .py_2()
                .rounded(px(16.))
                .border_1()
                .border_color(rgb(LINE))
                .text_sm()
                .italic()
                .text_color(rgb(MUTED))
                .child("Message supprimé"),
            Some(f) => self.file_card(i, l.me, f, transfers.iter().find(|t| t.id == f.id), cx),
            None => div()
                .max_w(px(CHAT_W - 88.))
                .px_3()
                .py_2()
                .rounded(px(16.))
                .when(l.me, |d| d.rounded_tr(corner))
                .when(!l.me, |d| d.rounded_tl(corner))
                .bg(rgb(fill))
                .text_sm()
                .text_color(rgb(ink))
                .children(quote)
                .child(text)
                .children(l.link.as_ref().map(|link| self.link_card(i, l, link, transfers)))
                .when(l.edited, |d| d.child(div().text_xs().opacity(0.7).child("(modifié)"))),
        };
        let picker = (index.filter(|&x| self.picking == Some(x))).map(|index| self.quick_reactions(i, index, cx));
        let reactions: Vec<_> = (l.reactions.iter().enumerate())
            .map(|(j, r)| {
                let (emoji, names) = (r.emoji.clone(), SharedString::from(r.names.join(", ")));
                div()
                    .id(("reaction", i * 64 + j))
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_full()
                    .bg(rgb(if r.mine { LINE } else { SURFACE }))
                    .border_1()
                    .border_color(rgb(if r.mine { VOICE } else { SURFACE }))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(r.emoji.clone())
                    .child(div().text_color(rgb(MUTED)).child(r.names.len().to_string()))
                    .tooltip(move |_, cx| cx.new(|_| Tip(names.clone())).into())
                    .when_some(index, |d, index| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.react(index, &emoji);
                            cx.notify();
                        }))
                    })
            })
            .collect();
        div()
            .group(group)
            .flex()
            .flex_col()
            .when(l.me, |d| d.items_end())
            .when(!l.me, |d| d.items_start())
            .mt(px(if first { 10. } else { 2. }))
            .relative()
            // A click anywhere but on this message closes its quick reactions, and disarms its
            // Supprimer (a click on it later would delete at once).
            .when(index.is_some() && (self.picking == index || self.deleting == index), |d| {
                d.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    (this.picking, this.deleting) = (None, None);
                    cx.notify();
                }))
            })
            .children(who)
            .child(bubble)
            .when(!l.deleted, |d| d.child(actions))
            .children(picker)
            .when(!reactions.is_empty(), |d| {
                d.child(div().mt_1().flex().flex_wrap().gap_1().when(l.me, |d| d.justify_end()).children(reactions))
            })
            .into_any_element()
    }

    /// Pinned messages, over the chat: a click goes to one (if among those shown), ✕ unpins it.
    fn pinned_strip(&self, first: usize, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let pinned: Vec<(usize, &ChatLine)> = (self.chat.iter().enumerate()).filter(|(_, l)| l.pinned && !l.deleted).collect();
        if pinned.is_empty() {
            return None;
        }
        Some(
            div().mx_3().mb_2().flex().flex_col().gap_1().children(pinned.into_iter().rev().take(3).map(|(at, l)| {
                let index = l.index;
                let what = match &l.file {
                    Some(f) => format!("📎 {}", f.name),
                    None => l.text.clone(),
                };
                div()
                    .id(("pinned", at))
                    .px_2()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(RADIUS))
                    .bg(rgb(SURFACE))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(LINE)))
                    .child(icon("pin", 12., VOICE))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(format!("{} : {what}", l.name)))
                    .child(icon_button(("unpin", at), "x", "Désépingler").on_click(cx.listener(move |this, _, _, cx| {
                        if let (Some(s), Some(index)) = (&this.session, index) {
                            s.pin(index);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // The list shows the last 200 lines (see chat_view).
                        if let Some(shown) = at.checked_sub(first) {
                            this.chat_scroll.scroll_to_item(shown);
                        }
                        cx.notify();
                    }))
            })),
        )
    }

    /// What a message's link leads to: its image (once here), title, description and site. A
    /// click opens the link.
    fn link_card(&self, i: usize, l: &ChatLine, link: &sight::LinkPreview, transfers: &[Transfer]) -> gpui::Stateful<gpui::Div> {
        let url = sight::links::first_link(&l.text).map(str::to_string);
        let image = (link.image.as_ref())
            .filter(|f| transfers.iter().any(|t| t.id == f.id && t.end == Some(Ok(()))))
            .and_then(|f| self.previews.get(&f.id).cloned());
        let ink = if l.me { BG } else { TEXT };
        div()
            .id(("link", i))
            .mt_2()
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .rounded(px(10.))
            .bg(rgba(BG << 8 | 0x33))
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .when_some(image, |d, path| {
                d.child(img(path).max_w(px(CHAT_W - 120.)).max_h(px(160.)).rounded(px(8.)).object_fit(ObjectFit::Contain))
            })
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(rgb(ink)).child(link.title.clone()))
            .when(!link.description.is_empty(), |d| {
                let text: String = link.description.chars().take(140).collect();
                d.child(div().text_xs().text_color(rgb(ink)).opacity(0.8).child(text))
            })
            .child(div().text_xs().text_color(rgb(ink)).opacity(0.6).child(link.site.clone()))
            .when_some(url, |d, url| d.on_click(move |_, _, cx| cx.open_url(&url)))
    }

    /// Under a message: the last emojis used, and + for all of them.
    fn quick_reactions(&self, i: usize, index: u32, cx: &mut Context<Self>) -> gpui::Div {
        let emojis = self.recent_emojis.iter().enumerate().map(|(j, e)| {
            let e = e.clone();
            div()
                .id(("emoji", i * 8 + j))
                .size(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(LINE)))
                .child(e.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.react(index, &e);
                    cx.notify();
                }))
        });
        div()
            .mt_1()
            .p_1()
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded_full()
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(LINE))
            .children(emojis)
            .child(
                div()
                    .id(("more-emojis", i))
                    .size(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(rgb(MUTED))
                    .hover(|s| s.bg(rgb(LINE)).text_color(rgb(TEXT)))
                    .child("+")
                    .tooltip(|_, cx| cx.new(|_| Tip("Tous les émojis".into())).into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let picker = Picker {
                            to: index,
                            query: String::new(),
                            focus: cx.focus_handle(),
                            scroll: UniformListScrollHandle::new(),
                        };
                        window.focus(&picker.focus);
                        (this.picker, this.picking) = (Some(picker), None);
                        cx.notify();
                    })),
            )
    }

    /// Every emoji, over the bottom of the chat: a search field (typed into right away), the
    /// groups to jump to, the grid. Escape or a click outside closes it.
    fn emoji_picker(&self, p: &Picker, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let found = find_emojis(&p.query);
        let (count, rows) = (found.len(), found.len().div_ceil(EMOJI_COLUMNS));
        let to = p.to;
        let grid = uniform_list(
            "emoji-grid",
            rows,
            cx.processor(move |_, range: Range<usize>, _, cx| {
                (range.map(|row| {
                    let cells = found[row * EMOJI_COLUMNS..].iter().take(EMOJI_COLUMNS).enumerate();
                    div().flex().children(cells.map(|(c, &e)| {
                        div()
                            .id(row * EMOJI_COLUMNS + c)
                            .size(px(34.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS - 2.))
                            .text_lg()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(LINE)))
                            .child(e)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.react(to, e);
                                window.focus(&this.draft_focus); // its search field goes with it
                                cx.notify();
                            }))
                    }))
                }))
                .collect()
            }),
        )
        .track_scroll(p.scroll.clone())
        .flex_1();
        let searching = !p.query.is_empty();
        let tabs = EMOJI_LIST.groups.iter().map(|&(name, start)| {
            let first = EMOJI_LIST.all.get(start).map_or("", |e| e.1);
            div()
                .id(SharedString::from(format!("group-{name}")))
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS - 2.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(LINE)))
                .child(first)
                .tooltip(move |_, cx| cx.new(|_| Tip(name.into())).into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = &this.picker {
                        p.scroll.scroll_to_item(start / EMOJI_COLUMNS, ScrollStrategy::Top);
                    }
                    cx.notify();
                }))
        });
        let typing = p.focus.is_focused(window);
        div()
            .id("emoji-picker")
            .track_focus(&p.focus)
            .absolute()
            .left_2()
            .right_2()
            .bottom(px(64.))
            .h(px(340.))
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(TILE_RADIUS))
            .bg(rgb(SIDEBAR))
            .border_1()
            .border_color(rgb(LINE))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.picker = None;
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let Some(p) = &mut this.picker else { return };
                let k = &ev.keystroke;
                match k.key.as_str() {
                    "escape" => {
                        this.picker = None;
                        window.focus(&this.draft_focus);
                    }
                    "backspace" => {
                        p.query.pop();
                    }
                    _ => return, // typed text: see input
                }
                cx.notify();
            }))
            .child(
                div()
                    .h(px(32.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS))
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(if typing { VOICE } else { SURFACE }))
                    .text_sm()
                    .text_color(rgb(if searching { TEXT } else { IDLE }))
                    .child(match searching {
                        true => format!("{}{}", p.query, if typing { "|" } else { "" }),
                        false => "Chercher : cœur, rire, chat…".to_string(),
                    }),
            )
            .when(!searching, |d| d.child(div().flex().justify_between().children(tabs)))
            .child(match count {
                0 => div().flex_1().text_sm().text_color(rgb(IDLE)).child("Aucun émoji").into_any_element(),
                _ => grid.into_any_element(),
            })
    }

    /// A shared file: its image if it is one (ours, or fetched to show it), its name and size,
    /// and what can be done: fetch it, follow it coming, open it.
    fn file_card(&self, i: usize, mine: bool, f: &SharedFile, t: Option<&Transfer>, cx: &mut Context<Self>) -> gpui::Div {
        let done = t.filter(|t| t.end == Some(Ok(()))).and_then(|t| t.path.clone());
        let auto = self.previews.get(&f.id).is_some_and(|p| done.as_ref() == Some(p));
        let image = done.clone().filter(|_| is_image(&f.name));
        // A video plays in its bubble once here; one not read here keeps the card, to open it elsewhere.
        let video = (done.as_ref().filter(|_| player::is_video(&f.name)))
            .map(|p| (self.videos.look(&f.name, p, cx), p.clone()));
        let unreadable = matches!(video, Some((player::Look::Unreadable, _)));
        let going = t.filter(|t| t.end.is_none());
        let failed = t.and_then(|t| t.end.clone()?.err()).filter(|_| !mine);
        let action = match (going, &done) {
            (Some(t), _) => {
                let id = t.id;
                icon_button(("cancel", i), "x", "Annuler").on_click(cx.listener(move |this, _, _, _| {
                    if let Some(s) = &this.session {
                        s.cancel(id);
                    }
                }))
            }
            (None, Some(path)) if auto && !unreadable => {
                let (path, name) = (path.clone(), f.name.clone());
                icon_button(("save", i), "download", "Enregistrer").on_click(cx.listener(move |this, _, _, cx| {
                    this.save_copy(path.clone(), name.clone(), cx)
                }))
            }
            (None, Some(path)) => {
                let path = path.clone();
                icon_button(("open", i), "file", "Ouvrir").on_click(move |_, _, cx| cx.open_with_system(&path))
            }
            (None, None) => {
                let f = f.clone();
                icon_button(("fetch", i), "download", "Télécharger").on_click(cx.listener(move |this, _, _, cx| {
                    this.download(f.clone(), cx)
                }))
            }
        };
        let detail = match (going, &failed) {
            (Some(t), _) => format!("{} % de {}", t.done * 100 / t.size.max(1), size_text(f.size)),
            (None, Some(e)) => e.clone(),
            (None, None) if unreadable => format!("{} · Format non lu ici", size_text(f.size)),
            (None, None) => size_text(f.size),
        };
        div()
            .w(px(CHAT_W - 88.))
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(16.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(if mine { VOICE } else { LINE }))
            .when_some(image, |d, path| {
                let open = path.clone();
                d.child(
                    div()
                        .id(("image", i))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| cx.open_with_system(&open))
                        .child(
                            img(path)
                                .max_w(px(CHAT_W - 106.))
                                .max_h(px(220.))
                                .rounded(px(10.))
                                .object_fit(ObjectFit::Contain),
                        ),
                )
            })
            .when_some(video, |d, (look, path)| match look {
                player::Look::Ready(p) => d.child(self.video_view(i, f.id, &path, &p, cx)),
                _ => d,
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("file", 16., MUTED))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(div().truncate().text_sm().child(f.name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(if failed.is_some() { HANGUP } else { MUTED }))
                                    .child(detail),
                            ),
                    )
                    .child(action),
            )
            .when_some(going, |d, t| d.child(progress(t)))
    }

    /// One of ours on its way, or failed: its name, how far, and a button to stop or dismiss it.
    fn sending_row(&self, t: &Transfer, cx: &mut Context<Self>) -> gpui::Div {
        let (id, failed) = (t.id, t.end.clone().and_then(Result::err));
        let what = match &failed {
            Some(e) => e.clone(),
            None => format!("Envoi · {} %", t.done * 100 / t.size.max(1)),
        };
        div()
            .mx_3()
            .mt_2()
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_1()
            .rounded(px(RADIUS))
            .bg(rgb(SURFACE))
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("file", 14., MUTED))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(t.name.clone()))
                    .child(div().text_color(rgb(if failed.is_some() { HANGUP } else { MUTED })).child(what))
                    .child(icon_button(("sending", u64::from_be_bytes(id) as usize), "x", "Annuler").on_click(
                        cx.listener(move |this, _, _, cx| {
                            match &this.session {
                                Some(s) if failed.is_none() => s.cancel(id),
                                _ => {
                                    this.dismissed.insert(id);
                                }
                            }
                            cx.notify();
                        }),
                    )),
            )
            .when(t.end.is_none(), |d| d.child(progress(t)))
    }
}

/// A thin bar, filled as far as the transfer went.
fn progress(t: &Transfer) -> gpui::Div {
    let share = t.done as f32 / t.size.max(1) as f32;
    div()
        .h(px(3.))
        .rounded_full()
        .bg(rgb(LINE))
        .child(div().h_full().w(relative(share)).rounded_full().bg(rgb(VOICE)))
}

/// "Léa écrit…": who is writing now, over the chat's field.
fn typing_line(names: Vec<String>) -> Option<gpui::Div> {
    let text = match names.as_slice() {
        [] => return None,
        [a] => format!("{a} écrit…"),
        [a, b] => format!("{a} et {b} écrivent…"),
        _ => "Plusieurs personnes écrivent…".to_string(),
    };
    Some(div().mx_4().mt_1().text_xs().italic().text_color(rgb(MUTED)).child(text))
}

/// The updates' curl, for http(s) only, redirects too.
fn curl() -> std::process::Command {
    let mut c = super::update::curl();
    c.args(["--proto", "=http,https", "--proto-redir", "=http,https", "-A", "Mozilla/5.0 (sight)"]);
    c
}

/// Reads the page at `url` (its first 512 KB, its head is there), and fetches its image (2 MB at
/// most) into `dir`: what a preview of message `index` shows. None when the page says nothing.
fn read_link(url: &str, dir: &std::path::Path, index: u32) -> Option<(sight::links::Page, Option<(File, String)>)> {
    let out = curl().args(["--max-time", "6", "--max-filesize", "5000000", "--"]).arg(url).output().ok()?;
    let head = &out.stdout[..out.stdout.len().min(512 << 10)];
    let page = sight::links::read_page(&String::from_utf8_lossy(head), url)?;
    let image = page.image.as_ref().and_then(|src| {
        let ext = (src.rsplit('/').next()?.split(['?', '#']).next()?.rsplit_once('.'))
            .map(|(_, e)| e.to_lowercase())
            .filter(|e| ["png", "jpg", "jpeg", "gif", "webp"].contains(&e.as_str()))
            .unwrap_or_else(|| "jpg".into());
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join(format!("lien-{index}.{ext}"));
        let ok = (curl().args(["--max-time", "8", "--max-filesize", "2000000", "-o"]).arg(&path).arg("--").arg(src))
            .status()
            .is_ok_and(|s| s.success());
        Some((File::open(&path).ok().filter(|_| ok)?, format!("apercu.{ext}")))
    });
    Some((page, image))
}

/// A small icon that is a button: its name on hover.
fn icon_button(id: impl Into<gpui::ElementId>, name: &'static str, tip: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS - 2.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(LINE)))
        .active(|s| s.opacity(0.8))
        .child(icon(name, 14., MUTED))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip.into())).into())
}

#[test]
fn sizes_read_well() {
    assert_eq!(size_text(512), "512 o");
    assert_eq!(size_text(2 << 10), "2 Ko");
    assert_eq!(size_text(2_400_000), "2,3 Mo");
    assert_eq!(size_text(1 << 30), "1,0 Go");
    assert!(is_image("Photo.JPG") && !is_image("film.mp4"));
}

#[test]
fn emojis_are_found_by_their_french_words() {
    assert!(EMOJI_LIST.groups.len() >= 9);
    assert!(EMOJI_LIST.all.len() > 1500);
    assert!(find_emojis("coeur").contains(&"❤️"));
    assert!(find_emojis("Cœur rouge").contains(&"❤️"));
    assert!(find_emojis("rire").contains(&"😂"));
    assert!(find_emojis("xyzxyz").is_empty());
    assert_eq!(find_emojis("").len(), EMOJI_LIST.all.len());
}

#[test]
fn mentions_stand_out() {
    let t = "salut @Léa et @tous, mail a@b.fr";
    let runs: Vec<&str> = mention_runs(t).into_iter().map(|r| &t[r]).collect();
    assert_eq!(runs, ["@Léa", "@tous"]);
}

