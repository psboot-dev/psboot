//! psboot's read page, command line and entry editor in the theme's style ([`Style::own`]): its sheet where its
//! tree has one, else psboot's own look; its prompts in its own look.
use crate::bind::Shown;
use crate::frame::Cache;
use crate::gfx::{Canvas, Fonts, Rect};
use crate::osk::Osk;
use crate::styled::{self, Style};
use crate::theme::Theme;
use std::sync::Arc;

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

/// [`styled::entry`] in the theme's style.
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
    styled::entry(c, f, cache, t, &Style::own(t), title, head, lines, at, note, osk, keys)
}

/// [`styled::prompt`] in psboot's own look, in every theme: a message, a question, a typed line where the theme draws
/// none.
pub(crate) fn prompt(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    label: &str,
    typed: Option<(&str, usize)>,
    note: &str,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> Vec<Rect> {
    styled::prompt(c, f, cache, t, &Arc::new(Style::plain(t)), title, label, typed, note, osk, keys)
}

/// `text` in rows as wide as the console's, in the theme's text.
pub(crate) fn rows(c: &Canvas, f: &mut Fonts, t: &Theme, text: &str) -> Vec<String> {
    styled::rows(c, f, &Style::own(t), text)
}
