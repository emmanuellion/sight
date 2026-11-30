//! Typed text in the fields (chat, name, emoji search): it comes from the system's input
//! (WM_CHAR, IME, the text-input protocol), not from key presses: AltGr+à is "@" on a French
//! keyboard, ^ then e is "ê", the emoji panel types too. Key presses keep the keys that are not
//! text (Enter, Backspace, Escape, Tab, Ctrl+V).

use super::*;
use gpui::{ElementInputHandler, EntityInputHandler, Pixels, Point, UTF16Selection, canvas};
use std::ops::Range;

/// Which field has the keyboard.
#[derive(Clone, Copy)]
enum Field {
    Draft,
    Name,
    Emoji,
}

/// Inside a field: Sight takes its typed text while `focus` has the keyboard.
pub(super) fn text_input(focus: &FocusHandle, cx: &Context<Sight>) -> impl IntoElement {
    let (focus, sight) = (focus.clone(), cx.entity());
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, sight.clone()), cx),
    )
    .absolute()
    .size_full()
}

impl Sight {
    fn field(&self, window: &Window) -> Option<Field> {
        if self.draft_focus.is_focused(window) {
            Some(Field::Draft)
        } else if self.name_focus.is_focused(window) {
            Some(Field::Name)
        } else {
            self.picker.as_ref().filter(|p| p.focus.is_focused(window)).map(|_| Field::Emoji)
        }
    }

    fn field_text(&self, f: Field) -> &str {
        match f {
            Field::Draft => &self.draft,
            Field::Name => &self.name,
            Field::Emoji => self.picker.as_ref().map_or("", |p| p.query.as_str()),
        }
    }

    fn field_mut(&mut self, f: Field) -> Option<&mut String> {
        match f {
            Field::Draft => Some(&mut self.draft),
            Field::Name => Some(&mut self.name),
            Field::Emoji => self.picker.as_mut().map(|p| &mut p.query),
        }
    }

    /// Takes back the text being composed (a dead key's ^ before its letter).
    fn drop_marked(&mut self, f: Field) {
        let Some(m) = self.marked.take() else { return };
        if let Some(s) = self.field_mut(f)
            && m.end <= s.len()
            && s.is_char_boundary(m.start)
            && s.is_char_boundary(m.end)
        {
            s.replace_range(m, "");
        }
    }

    /// `text` at the end of field `f`, within its limits.
    fn insert(&mut self, f: Field, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        if text.is_empty() {
            return;
        }
        match f {
            Field::Draft => {
                self.push_draft(&text);
                if let Some(s) = &self.session {
                    s.typing();
                }
            }
            Field::Name => {
                let room = NAME_MAX.saturating_sub(self.name.chars().count());
                self.name.extend(text.chars().take(room));
                self.save();
            }
            Field::Emoji => {
                if let Some(p) = &mut self.picker {
                    let room = 40usize.saturating_sub(p.query.chars().count());
                    p.query.extend(text.chars().take(room));
                }
            }
        }
    }
}

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// A UTF-16 offset (the system's) as a byte offset in `s`.
fn byte_at(s: &str, utf16: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= utf16 {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

impl EntityInputHandler for Sight {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let s = self.field_text(self.field(window)?);
        let (a, b) = (byte_at(s, range.start), byte_at(s, range.end));
        *adjusted = Some(utf16_len(&s[..a])..utf16_len(&s[..b]));
        Some(s[a..b].to_string())
    }

    /// The caret is always at the end: the fields are typed at their end.
    fn selected_text_range(&mut self, _: bool, window: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = utf16_len(self.field_text(self.field(window)?));
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, window: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let m = self.marked.clone()?;
        let s = self.field_text(self.field(window)?);
        (m.end <= s.len() && s.is_char_boundary(m.start) && s.is_char_boundary(m.end))
            .then(|| utf16_len(&s[..m.start])..utf16_len(&s[..m.end]))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.field(window) else { return };
        self.drop_marked(f);
        self.insert(f, text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.field(window) else { return };
        self.drop_marked(f);
        let start = self.field_text(f).len();
        // Shown while composed, not sent as typing: only the letter it ends with is.
        if let Some(s) = self.field_mut(f) {
            s.extend(text.chars().filter(|c| !c.is_control()));
        }
        let end = self.field_text(f).len();
        self.marked = (end > start).then_some(start..end);
        cx.notify();
    }

    fn bounds_for_range(&mut self, _: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(bounds) // the IME's window by the field
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

#[test]
fn utf16_offsets_fall_between_characters() {
    let s = "a€😀b";
    assert_eq!(utf16_len(s), 5);
    assert_eq!(byte_at(s, 0), 0);
    assert_eq!(byte_at(s, 2), 4); // after €
    assert_eq!(byte_at(s, 4), 8); // after the emoji (2 UTF-16 units)
    assert_eq!(byte_at(s, 9), s.len());
}
