//! Sizes that a tree's layout and its drawing both go by: the theme's scale, how a native text is set and wrapped,
//! a pad's button; and the places on psboot's own screens that styled.rs and render/widgets.rs share.
use super::node::Node;
use super::value::{Sheet, int, number};
use crate::gfx::{self, Canvas};
use crate::osk;

/// The most characters of one text drawn or measured.
pub const TEXT_MAX: usize = 2048;
/// The most rows a native text wraps into, and the most space it puts between its letters, in theme pixels.
pub const WRAP_MAX: usize = 8;
pub const TRACKING_MAX: f32 = 100.0;

/// A BURG theme's scale on a screen `w` by `h` pixels: psboot's own, at least 1.
pub fn scale(w: usize, h: usize) -> f32 {
    gfx::scale(w as f32, h as f32).max(1.0)
}

/// The first [`TEXT_MAX`] characters of `t`.
pub fn shown(t: &str) -> &str {
    t.char_indices().nth(TEXT_MAX).map_or(t, |(i, _)| &t[..i])
}

/// Where a native text's rows go across its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

/// How a native text is set: `align` (left, center, right), `wrap` (rows at most), `ellipsis` (`end`, or `none`),
/// `tracking` (theme pixels between letters), `transform` (`upper`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub align: Align,
    pub wrap: usize,
    pub ellipsis: bool,
    pub tracking: f32,
    pub upper: bool,
}

impl TextStyle {
    pub fn of(sheet: &Sheet, n: &Node) -> TextStyle {
        let get = |k: &str| sheet.get_state(n, k);
        TextStyle {
            align: match get("align") {
                Some("center") => Align::Centre,
                Some("right") => Align::Right,
                _ => Align::Left,
            },
            wrap: get("wrap").map_or(1, |v| int(v).clamp(1, WRAP_MAX as i64) as usize),
            ellipsis: get("ellipsis") != Some("none"),
            tracking: get("tracking").and_then(number).map_or(0.0, |t| t.clamp(-TRACKING_MAX, TRACKING_MAX)),
            upper: get("transform") == Some("upper"),
        }
    }

    /// `t` as it is drawn.
    pub fn shown<'t>(&self, t: &'t str) -> std::borrow::Cow<'t, str> {
        if self.upper {
            std::borrow::Cow::Owned(shown(&t.to_uppercase()).to_string())
        } else {
            std::borrow::Cow::Borrowed(t)
        }
    }
}

/// `text`'s lines broken into rows no wider than `max` by `width`, between words where it can, inside a word
/// wider than a row; at most `most` rows, the last ending in `…` when there is more.
pub fn wrap<W: PartialOrd>(text: &str, max: W, most: usize, width: &dyn Fn(&str) -> W) -> Vec<String> {
    let mut rows: Vec<String> = vec![];
    'all: for line in text.lines() {
        let mut row = String::new();
        for word in line.split_whitespace() {
            let with = if row.is_empty() { word.to_string() } else { format!("{row} {word}") };
            if width(&with) <= max {
                row = with;
                continue;
            }
            if !row.is_empty() {
                rows.push(std::mem::take(&mut row));
            }
            for c in word.chars() {
                row.push(c);
                if row.chars().count() > 1 && width(&row) > max {
                    row.pop();
                    rows.push(std::mem::replace(&mut row, c.to_string()));
                }
                if rows.len() > most {
                    break 'all;
                }
            }
        }
        rows.push(row);
        if rows.len() > most {
            break;
        }
    }
    if rows.len() > most {
        rows.truncate(most);
        if let Some(last) = rows.last_mut() {
            while !last.is_empty() && width(&format!("{last}…")) > max {
                last.pop();
            }
            last.truncate(last.trim_end().len());
            last.push('…');
        }
    }
    rows
}

/// A pad's buttons that are shapes, by what a profile calls them.
pub(crate) fn shape(name: &str) -> Option<&'static str> {
    Some(match name {
        "cross" => r#"<path d="M11 11l10 10M21 11L11 21" stroke-width="2.6"/>"#,
        "circle" => r#"<circle cx="16" cy="16" r="5.5" stroke-width="2.4"/>"#,
        "square" => r#"<rect x="11" y="11" width="10" height="10" stroke-width="2.4"/>"#,
        "triangle" => r#"<path d="M16 9.5l6.5 11h-13z" stroke-width="2.4" stroke-linejoin="round"/>"#,
        "dpad" => r#"<path d="M13 6h6v7h7v6h-7v7h-6v-7H6v-6h7z" fill="currentColor" stroke="none"/>"#,
        _ => return None,
    })
}

/// A pill's font, its size, and how much wider than its name it is; both as parts of its height.
pub(crate) const PILL_FACE: &str = "Inter 600";
pub(crate) const PILL_FONT: f32 = 0.5;
pub(crate) const PILL_PAD: f32 = 0.6;

/// Sizes at [`crate::gfx::LINES`]: of titles, of text, of a row of it, and how high the hints' baseline is.
pub(crate) const TITLE: f32 = 34.0;
pub(crate) const TEXT: f32 = 24.0;
pub(crate) const ROW: f32 = 34.0;
pub(crate) const FOOT: f32 = 48.0;
/// How wide text to read is at most.
pub(crate) const READING_WIDTH: f32 = 1600.0;
/// The read page's text's top, and the room between text and the hints.
pub(crate) const PAGE_TOP: f32 = 190.0;
pub(crate) const ABOVE_FOOT: f32 = 60.0;
/// The console's and the entry editor's: the keyboard's largest key and its room over the hints; a field's
/// height, and the gap around it.
const KEY: f32 = 64.0;
const OVER_KEYS: f32 = 56.0;
pub(crate) const FIELD: f32 = 56.0;
pub(crate) const FIELD_GAP: f32 = 20.0;
/// The console's top; the entry editor's top, its rows' step, the room under them, and its note's place over the
/// keyboard.
pub(crate) const CONSOLE_TOP: f32 = 130.0;
pub(crate) const ENTRY_TOP: f32 = 170.0;
pub(crate) const ENTRY_STEP: f32 = 66.0;
pub(crate) const ENTRY_ROOM: f32 = 70.0;
pub(crate) const NOTE_OVER_KEYS: f32 = 28.0;

/// The hints' baseline.
pub(crate) fn foot(c: &Canvas) -> f32 {
    c.h as f32 - FOOT * c.scale()
}

/// The console's and the entry editor's keyboard over the hints at `foot`, `bw` wide at most, when `shown`: its
/// keys' size, and its top, else the top of the room over the hints.
pub(crate) fn osk_place(foot: f32, s: f32, bw: f32, shown: bool) -> (f32, f32) {
    let unit = (bw / osk::WIDTH).min(KEY * s);
    (unit, foot - OVER_KEYS * s - if shown { osk::HEIGHT as f32 * unit } else { 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales() {
        assert_eq!((scale(1280, 720), scale(1920, 1080), scale(3840, 2160), scale(1440, 2560)), (1.0, 1.0, 2.0, 1.5));
        assert_eq!(shown(&"é".repeat(2600)).chars().count(), TEXT_MAX);
    }

    #[test]
    fn rows_wrap_between_words_and_inside_long_ones() {
        let w = |s: &str| s.chars().count() as u32 * 10;
        assert_eq!(wrap("one two three", 80, 9, &w), ["one two", "three"]);
        assert_eq!(wrap("a\n\nb", 80, 9, &w), ["a", "", "b"]);
        assert_eq!(wrap(&"x".repeat(20), 80, 9, &w), ["xxxxxxxx", "xxxxxxxx", "xxxx"]);
        assert_eq!(wrap("one two three four", 80, 2, &w), ["one two", "three…"]);
        assert_eq!(wrap(&"x".repeat(99), 30, 2, &w), ["xxx", "xx…"]);
        assert_eq!(wrap("one t more", 50, 1, &w), ["one…"]);
        assert!(wrap("", 80, 9, &w).is_empty());
        // Too narrow for one character: one a row all the same.
        assert_eq!(wrap("ab", 5, 9, &w), ["a", "b"]);
    }
}
