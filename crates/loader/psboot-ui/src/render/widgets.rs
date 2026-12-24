//! psboot's own parts drawn over any screen in the theme's flat colours: the hints, a pad's buttons, Caps Lock's
//! mark, the on-screen keyboard, an install's bar over a BURG theme, text in rows, an entry's letter.
use crate::Item;
use crate::bind::{self, Shown};
use crate::frame::{BarPlace, Cache};
use crate::gfx::{Area, Canvas, Fonts, Rect};
use crate::menu::BarAt;
use crate::osk::{self, Osk};
use crate::render::common::CAPS;
use crate::theme::Theme;
use crate::tree::metrics::{FOOT, PILL_FACE, PILL_FONT, PILL_PAD, TEXT, shape};
use crate::tree::value::{NativeFont, Rgba, native_font};

/// The letter of an entry without an icon, and the colour it is on: its OS's.
pub(crate) fn letter_of(it: &Item) -> (char, u32) {
    let name = if it.look.name.is_empty() { &it.title } else { &it.look.name };
    let ch = name.chars().find(|c| c.is_alphanumeric()).map_or('?', |c| c.to_ascii_uppercase());
    let color = it.look.color.unwrap_or_else(|| {
        const SOFT: [u32; 6] = [0x3b6fd4, 0x8a4fd1, 0x2f9e8f, 0xc0603a, 0x5a7a2e, 0xb8457a];
        SOFT[name.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize)) % SOFT.len()]
    });
    (ch, color)
}

/// A button at `x`, its middle at `y`; how wide it is. Drawn only with `c`.
pub(crate) fn button_glyph(
    c: Option<&mut Canvas>,
    f: &mut Fonts,
    cache: &mut Cache,
    name: &str,
    x: f32,
    y: f32,
    size: f32,
    color: u32,
) -> f32 {
    if name.is_empty() {
        return 0.0;
    }
    if shape(name).is_some() {
        if let Some((c, sp)) = c.zip(cache.button(name, size as usize, color)) {
            c.sprite(sp, x.round() as i64, (y - size / 2.0).round() as i64);
        }
        return size;
    }
    // Any other name, on a pill.
    let (bold, fs) = (native_font(PILL_FACE).bold, size * PILL_FONT);
    let w = f.width(bold, fs, name) + size * PILL_PAD;
    if let Some(c) = c {
        c.outline(x, y - size * 0.4, w, size * 0.8, size * 0.4, (size * 0.06).max(1.5), color, 0.9);
        f.text(c, bold, fs, x + size * 0.3, y + fs * MIDDLE, color, name);
    }
    w
}

/// How the hints along the bottom are drawn: a pad's button's height and colour, the fonts and colours of the key and
/// of what it does, the room between those and between two hints, and the buttons' distance from the bottom.
#[derive(Debug)]
pub(crate) struct Hint {
    pub(crate) glyph: f32,
    pub(crate) tint: Rgba,
    pub(crate) key: (NativeFont, Rgba),
    pub(crate) what: (NativeFont, Rgba),
    pub(crate) gap: f32,
    pub(crate) space: f32,
    pub(crate) bottom: f32,
}

/// psboot's own hints: the size of a button and of its words.
const PLAIN_GLYPH: f32 = 30.0;
const PLAIN_HINT: f32 = 22.0;

impl Hint {
    /// psboot's own, in the flat colours of `t`.
    pub(crate) fn plain(t: &Theme) -> Hint {
        let (text, dim) = (solid(t.text), solid(t.dim));
        let font = |bold| NativeFont { bold, px: PLAIN_HINT };
        // The glyphs' middle on the text's middle, the text's baseline on the foot.
        let bottom = FOOT + PLAIN_HINT * MIDDLE - PLAIN_GLYPH / 2.0;
        let (key, what) = ((font(true), text), (font(false), dim));
        Hint { glyph: PLAIN_GLYPH, tint: dim, key, what, gap: 10.0, space: 40.0, bottom }
    }
}

/// The hints along the bottom, centred on `mid`. Where each is, for a click on it, is kept in `cache`.
pub(crate) fn hints(c: &mut Canvas, f: &mut Fonts, cache: &mut Cache, h: &Hint, mid: f32, hints: &[Shown]) {
    let s = c.scale();
    let y = c.h as f32 - (h.bottom + h.glyph / 2.0) * s;
    let (size, gap) = (h.glyph * s, h.gap * s);
    let pad = cache.pad.as_ref();
    let line = |(i, h)| Some((i, bind::lines(std::slice::from_ref(h), pad).pop()?));
    let hints: Vec<(usize, (String, &str, &str))> = hints.iter().enumerate().filter_map(line).collect();
    let mut draw = |mut c: Option<&mut Canvas>, f: &mut Fonts, x0: f32| {
        let (mut x, mut at) = (x0, vec![]);
        for (n, (i, (pad, key, what))) in hints.iter().enumerate() {
            if n > 0 {
                x += h.space * s;
            }
            let from = x;
            let g = button_glyph(c.as_deref_mut(), f, cache, pad, x, y, size, h.tint.rgb);
            x += g + if g > 0.0 { gap } else { 0.0 };
            for (text, (font, color)) in [(*key, h.key), (*what, h.what)].into_iter().filter(|p| !p.0.is_empty()) {
                if let Some(c) = c.as_deref_mut() {
                    put(c, f, font, s, x, y + font.px * s * MIDDLE, color, text);
                }
                x += width(f, font, s, text) + gap;
            }
            // A little more than it is drawn on: half the room to the next one, and as high as two rows of it.
            let m = (h.space * s / 2.0 - gap).max(0.0);
            at.push((*i, Rect { x: from - m, y: y - size, w: x - gap - from + 2.0 * m, h: 2.0 * size }));
        }
        (x - gap - x0, at)
    };
    let w = draw(None, f, 0.0).0;
    cache.hints = draw(Some(c), f, mid - w / 2.0).1;
}

/// How far a text's baseline is under its middle, of its size.
pub(crate) const MIDDLE: f32 = 0.36;

pub(crate) fn solid(rgb: u32) -> Rgba {
    Rgba { rgb, a: 255 }
}

pub(crate) fn width(f: &mut Fonts, font: NativeFont, s: f32, t: &str) -> f32 {
    f.width(font.bold, font.px * s, t)
}

/// `t` in `font` at scale `s` from `x`, its baseline at `y`; how wide it is.
pub(crate) fn put(
    c: &mut Canvas,
    f: &mut Fonts,
    font: NativeFont,
    s: f32,
    x: f32,
    y: f32,
    color: Rgba,
    t: &str,
) -> f32 {
    let all = c.all();
    f.text_alpha(c, all, font.bold, font.px * s, x, y, color.rgb, f32::from(color.a) / 255.0, t)
}

/// `t` centred on `cx`, cut with … to `max`.
pub(crate) fn centre(
    c: &mut Canvas,
    f: &mut Fonts,
    font: NativeFont,
    s: f32,
    cx: f32,
    y: f32,
    color: Rgba,
    t: &str,
    max: f32,
) {
    let t = f.fit(font.bold, font.px * s, t, max);
    let w = width(f, font, s, &t);
    put(c, f, font, s, cx - w / 2.0, y, color, &t);
}

/// What the picked entry says of itself, when the row with its name does not hold it too: in rows under the name,
/// over the screen's width.
pub(crate) fn said(f: &mut Fonts, s: f32, w: f32, it: &Item) -> Vec<String> {
    let name = f.width(true, 28.0 * s, &it.title).min(w * 0.6);
    if it.said().is_empty() || name + f.width(false, TEXT * s, &format!("   {}", it.said())) <= w * 0.9 {
        return vec![];
    }
    words(f, false, TEXT * s, it.said(), w * 0.9, 3)
}

/// How wide a bar is, of the screen's width; how much of it one that moves fills; how long it takes across.
const BAR_WIDTH: f32 = 0.5;
const MOVING: f32 = 0.25;
const ACROSS: f32 = 2.0;
/// How high a bar is with its step over it and what it says under it, to that line's baseline.
const BAR_HIGH: f32 = 98.0;

/// `b` from `top` down, under `title` when the theme draws none: its step, the bar, what it says under it, the same
/// height whatever it says.
pub(crate) fn bar(c: &mut Canvas, f: &mut Fonts, t: &Theme, title: Option<&str>, b: &BarAt, top: f32) -> BarPlace {
    let (s, w) = (c.scale(), c.w as f32);
    let top = match title {
        Some(title) => {
            let font = NativeFont { bold: true, px: 28.0 };
            centre(c, f, font, s, w / 2.0, top + 30.0 * s, solid(t.text), title, w * 0.8);
            top + 50.0 * s
        }
        None => top,
    };
    // As wide as its step may be, down to under what it says.
    let (x0, y0) = ((w * 0.1) as usize, top as usize);
    let area =
        Area { x: x0, y: y0, w: c.w - 2 * x0, h: (((BAR_HIGH + 12.0) * s) as usize).min(c.h.saturating_sub(y0)) };
    let place = BarPlace { top, area, under: c.grab(area) };
    bar_parts(c, f, t, b, top);
    place
}

/// The bar alone again, over what was under it ([`Layout::bar`]); where that is.
pub fn bar_again(c: &mut Canvas, f: &mut Fonts, t: &Theme, place: &BarPlace, b: &BarAt) -> Area {
    c.restore(place.area, &place.under);
    bar_parts(c, f, t, b, place.top);
    place.area
}

fn bar_parts(c: &mut Canvas, f: &mut Fonts, t: &Theme, b: &BarAt, top: f32) {
    let s = c.scale();
    let (w, mid) = (c.w as f32 * BAR_WIDTH, c.w as f32 / 2.0);
    let (x, y, h) = (mid - w / 2.0, top + 54.0 * s, 14.0 * s);
    let (font, dim) = (|px| NativeFont { bold: false, px }, solid(t.dim));
    centre(c, f, font(TEXT), s, mid, top + 30.0 * s, dim, &b.bar.step, c.w as f32 * 0.8);
    c.rounded(x, y, w, h, h / 2.0, t.dim, 0.3);
    let (from, to) = match b.bar.part {
        Some(_) => (0.0, b.at.clamp(0.0, 1.0)),
        None => moving(b.at),
    };
    if to > from {
        c.rounded(x + from * w, y, ((to - from) * w).max(h), h, h / 2.0, t.text, 0.85);
    }
    centre(c, f, font(20.0), s, mid, top + BAR_HIGH * s, dim, &b.bar.says(), w);
}

/// The part of a bar that moves, `at` seconds after it began: across and back again.
pub(crate) fn moving(at: f32) -> (f32, f32) {
    let n = (at / ACROSS) % 2.0;
    let at = if n < 1.0 { n } else { 2.0 - n } * (1.0 - MOVING);
    (at, at + MOVING)
}

/// `text` in rows no wider than `max`, `most` of them, broken between words (inside one wider than a row); … at
/// the end of the last when there is more.
pub(crate) fn words(f: &mut Fonts, bold: bool, size: f32, text: &str, max: f32, most: usize) -> Vec<String> {
    let mut rows = vec![];
    for l in text.lines() {
        let mut row = String::new();
        for word in l.split_whitespace() {
            let with = if row.is_empty() { word.to_string() } else { format!("{row} {word}") };
            if f.width(bold, size, &with) <= max {
                row = with;
                continue;
            }
            if !row.is_empty() {
                rows.push(std::mem::take(&mut row));
            }
            for c in word.chars() {
                if !row.is_empty() && f.width(bold, size, &row) + f.width(bold, size, c.encode_utf8(&mut [0; 4])) > max
                {
                    rows.push(std::mem::take(&mut row));
                }
                row.push(c);
            }
        }
        rows.push(row);
    }
    if rows.len() > most {
        rows.truncate(most);
        if let Some(last) = rows.last_mut() {
            *last = f.fit(bold, size, &format!("{last}…"), max);
        }
    }
    rows
}

/// [`words`] centred on `cx`, the first row's baseline at `y`, each `step` under the one before; how many rows.
pub(crate) fn centred(
    c: &mut Canvas,
    f: &mut Fonts,
    font: NativeFont,
    s: f32,
    cx: f32,
    y: f32,
    step: f32,
    color: Rgba,
    text: &str,
    max: f32,
    most: usize,
) -> usize {
    let rows = words(f, font.bold, font.px * s, text, max, most);
    for (i, r) in rows.iter().enumerate() {
        let w = width(f, font, s, r);
        put(c, f, font, s, cx - w / 2.0, y + step * i as f32, color, r);
    }
    rows.len()
}

/// "Caps Lock", its text `fs` high, in a pill `ph` high that ends at `right`, its middle at `mid`; how wide it is.
pub(crate) fn caps_lock(c: &mut Canvas, f: &mut Fonts, color: Rgba, right: f32, mid: f32, (fs, ph): (f32, f32)) -> f32 {
    let line = (1.5 * c.scale()).max(1.5);
    let font = NativeFont { bold: true, px: fs };
    let pw = width(f, font, 1.0, CAPS) + ph;
    let px = right - pw;
    c.outline(px, mid - ph / 2.0, pw, ph, ph / 2.0, line, color.rgb, 0.9);
    put(c, f, font, 1.0, px + ph / 2.0, mid + fs * MIDDLE, color, CAPS);
    pw
}

/// Where psboot's own keyboard has its keys, row 0 at `y0`, a cell `unit` wide: where a click finds a key, whoever
/// draws it.
pub(crate) fn boxes(c: &Canvas, osk: &Osk, y0: f32, unit: f32) -> Vec<Rect> {
    let (x0, kh, gap) = (c.w as f32 / 2.0 - unit * osk::WIDTH / 2.0, unit * 0.86, unit * 0.12);
    let key =
        |k: &osk::Cap| Rect { x: x0 + k.x * unit + gap / 2.0, y: y0 + k.row as f32 * unit, w: k.w * unit - gap, h: kh };
    osk.caps().iter().map(key).collect()
}

/// The keyboard on the screen, its top at `y0`, a key `unit` wide. Returns its keys' boxes.
pub(crate) fn keyboard(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    osk: &Osk,
    y0: f32,
    unit: f32,
) -> Vec<Rect> {
    let s = c.scale();
    let here = osk.at();
    let boxes = boxes(c, osk, y0, unit);
    for (k, &Rect { x: kx, y: ky, w: kw, h: kh }) in osk.caps().iter().zip(&boxes) {
        let on = k.row == here.row && k.x == here.x;
        let lit = k.label == "Shift" && osk.shift;
        let alpha =
            if on { (t.selection_alpha * 3.0).min(1.0) } else { t.selection_alpha * if lit { 2.0 } else { 0.8 } };
        c.rounded(kx, ky, kw, kh, 10.0 * s, t.selection, alpha);
        if on {
            c.outline(kx, ky, kw, kh, 10.0 * s, 2.5 * s, t.text, 0.9);
        }
        let size = if k.label.chars().count() > 1 { 22.0 } else { 30.0 } * s;
        // The wide keys show their pad button too.
        let pad = &bind::name(cache.pad.as_ref(), bind::wide(k.press)).to_string();
        let (lw, gw) = (f.width(on, size, &k.label), button_glyph(None, f, cache, pad, 0.0, 0.0, kh * 0.45, t.dim));
        let lx = kx + (kw - lw - if gw > 0.0 { gw + 10.0 * s } else { 0.0 }) / 2.0;
        f.text(c, on, size, lx, ky + kh / 2.0 + size * MIDDLE, t.text, &k.label);
        button_glyph(Some(c), f, cache, pad, lx + lw + 10.0 * s, ky + kh / 2.0, kh * 0.45, t.dim);
    }
    boxes
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn buttons() {
        let (mut c, mut f, mut cache) = (Canvas::new(200, 60), Fonts::new(), Cache::default());
        // Measured and drawn frame after frame, a shape is made once.
        for _ in 0..3 {
            assert_eq!(button_glyph(None, &mut f, &mut cache, "cross", 0.0, 0.0, 30.0, 0xffffff), 30.0);
            assert_eq!(button_glyph(Some(&mut c), &mut f, &mut cache, "cross", 4.0, 30.0, 30.0, 0xffffff), 30.0);
        }
        assert_eq!(cache.buttons.len(), 1);
        assert_eq!(c.px.iter().any(|&p| p != 0), cfg!(feature = "svg"));
        // Another size or colour is another picture; a name on a pill is none.
        button_glyph(Some(&mut c), &mut f, &mut cache, "cross", 50.0, 30.0, 20.0, 0xffffff);
        button_glyph(Some(&mut c), &mut f, &mut cache, "cross", 90.0, 30.0, 20.0, 0xa3a9b3);
        assert!(button_glyph(Some(&mut c), &mut f, &mut cache, "L1", 130.0, 30.0, 30.0, 0xffffff) > 30.0);
        assert_eq!(cache.buttons.len(), 3);
    }

    #[test]
    fn rows_of_words() {
        let mut f = Fonts::new();
        let text = "Nothing checks what comes from tftp://192.168.7.1: anyone on this network can have put it there.";
        let rows = words(&mut f, false, 24.0, text, 400.0, 9);
        assert!(rows.len() > 2 && rows.iter().all(|r| f.width(false, 24.0, r) <= 400.0), "{rows:?}");
        assert_eq!(rows.join(" "), text);
        // Its own line breaks stay; a word wider than a row is broken inside; … for what is left out.
        assert_eq!(words(&mut f, false, 24.0, "one\n\ntwo  words", 400.0, 9), ["one", "", "two words"]);
        let long = words(&mut f, false, 24.0, &"x".repeat(100), 400.0, 9);
        assert!(long.len() > 1 && long.concat() == "x".repeat(100));
        let cut = words(&mut f, false, 24.0, text, 400.0, 2);
        assert!(cut.len() == 2 && cut[1].ends_with('…') && f.width(false, 24.0, &cut[1]) <= 400.0, "{cut:?}");
        assert!(words(&mut f, false, 24.0, "", 400.0, 9).is_empty());
    }

    /// PSBOOT_UI_PPM=<file> keeps the menu's picture, to look at, and the others' beside it (<file>.console);
    /// PSBOOT_UI_THEME=<dir> draws them in that theme.
    pub(crate) fn keep(c: &Canvas, name: &str) {
        if let Some(mut p) = std::env::var_os("PSBOOT_UI_PPM") {
            p.push(name);
            let mut out = std::fs::File::create(p).unwrap();
            writeln!(out, "P6 {} {} 255", c.w, c.h).unwrap();
            let rgb: Vec<u8> = c.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            out.write_all(&rgb).unwrap();
        }
    }

    pub(crate) fn theme() -> Theme {
        match std::env::var_os("PSBOOT_UI_THEME").filter(|d| !d.is_empty()) {
            // psboot's own screens in the theme's colours, as a theme without a native tree has them.
            Some(d) => {
                let d = std::path::Path::new(&d);
                let mut t = Theme::from_dir(&std::fs::read_to_string(d.join("theme.toml")).unwrap(), d);
                (t.own, t.builtin) = (None, None);
                t
            }
            None => Theme::default(),
        }
    }

    /// What an answer says of itself is whole, in rows under its name, when its row does not hold it.
    #[test]
    fn a_question_and_its_answers() {
        let mut f = Fonts::new();
        let gone =
            "Fedora Linux 43 on it and everything else it holds are gone, and nothing brings them back. ".repeat(3);
        let items: Vec<Item> = [("Back", ""), ("Delete it", gone.trim_end())]
            .map(|(title, root)| Item { title: title.into(), root: root.into(), ..Default::default() })
            .into();
        let rows = said(&mut f, 1.0, 1920.0, &items[1]);
        assert!(rows.len() > 1 && rows.join(" ") == items[1].root, "{rows:?}");
        assert!(said(&mut f, 1.0, 1920.0, &items[0]).is_empty());
    }
}
