//! Which renderer draws psboot's entry editor: the theme's sheet ([`crate::styled`]) where the theme's tree has one,
//! else psboot's own look ([`crate::look`]), which a BURG theme gets. The read page and the command line are
//! styled.rs's in every theme.
use crate::bind::Shown;
use crate::frame::Cache;
use crate::gfx::{Canvas, Fonts, Rect};
use crate::look;
use crate::osk::Osk;
use crate::styled::{self, Style};
use crate::theme::Theme;

/// [`styled::page`] in the theme's style.
pub(crate) fn page(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    head: &str,
    text: &str,
    first: usize,
    keys: &[Shown],
) -> (usize, usize) {
    styled::page(c, f, cache, t, &Style::own(t), title, head, text, first, keys)
}

/// [`styled::console`] in the theme's style.
pub(crate) fn console(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    rows: &[String],
    back: usize,
    typed: Option<(&str, &str, usize)>,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> (usize, Vec<Rect>) {
    styled::console(c, f, cache, t, &Style::own(t), title, rows, back, typed, osk, keys)
}

/// [`look::entry`] or [`styled::entry`].
pub(crate) fn entry(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    head: &str,
    lines: &[String],
    at: (usize, usize),
    note: &str,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> Vec<Rect> {
    match Style::of(t) {
        Some(st) => styled::entry(c, f, cache, t, &st, title, head, lines, at, note, osk, keys),
        None => look::entry(c, f, cache, t, title, head, lines, at, note, osk, keys),
    }
}

/// `text` in rows as wide as the console's, in the theme's text.
pub(crate) fn rows(c: &Canvas, f: &mut Fonts, t: &Theme, text: &str) -> Vec<String> {
    styled::rows(c, f, &Style::own(t), text)
}
