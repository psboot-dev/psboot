//! psboot's own screens that a theme styles but does not lay out: the command line, text read in pages and the entry
//! editor. In a native theme each is a sheet on the theme's background in the colours, fonts and paint of the tree
//! that draws the boot menu (its `vars`, its `template_hint`); in a BURG theme, and in a theme with no tree, they are
//! on the background alone in psboot's own look ([`Style::plain`]).
use crate::bind::{self, Shown};
use crate::frame::Cache;
use crate::gfx::{Canvas, Fonts, Rect};
use crate::osk::{self, Osk};
use crate::render::common::{CAPS, window, wrap};
use crate::render::widgets;
use crate::theme::Theme;
use crate::tree::draw::Px;
use crate::tree::metrics;
use crate::tree::node::Node;
use crate::tree::paint::{self, Fill, Shadow};
use crate::tree::prompt;
use crate::tree::screen::Loaded;
use crate::tree::sprites;
use crate::tree::value::{Dialect, NativeFont, Rgba, native_color, native_font, number};
use std::sync::{Arc, Mutex};

/// The sheet's top and bottom, at [`crate::gfx::LINES`].
const TOP: f32 = 32.0;
const BOTTOM: f32 = 92.0;
/// Where the title, the line under it and the rule under that are.
const TITLE_AT: f32 = 80.0;
const HEAD_AT: f32 = 120.0;
const RULE_AT: f32 = 146.0;
/// psboot's own look: the size of the line under the title, of a hint's button and its words; a field's text, of
/// its height.
const PLAIN_HEAD: f32 = 26.0;
const PLAIN_GLYPH: f32 = 30.0;
const PLAIN_HINT: f32 = 22.0;
const FIELD_TEXT: f32 = 34.0 / 72.0;
/// A prompt's place at 1080 lines: how wide, its title's baseline with and without the keyboard, the question's
/// size, the rows' step; the field's height, the widest key.
const PROMPT_WIDTH: f32 = 900.0;
const PROMPT_TOP: f32 = 330.0;
const PROMPT_TOP_KEYS: f32 = 200.0;
const PROMPT_LABEL: NativeFont = NativeFont { bold: false, px: 28.0 };
const PROMPT_STEP: f32 = 36.0;
const PROMPT_FIELD: f32 = 72.0;
const PROMPT_KEY: f32 = 80.0;
/// Below the title: the question's first baseline; the note's, the field's top, under a message.
const LABEL_BELOW: f32 = 70.0;
const NOTE_BELOW: f32 = 130.0;
const FIELD_BELOW: f32 = 110.0;
/// Below the field: the note's first baseline, the keyboard's top; the room the keyboard takes past its keys.
const FIELD_NOTE: f32 = 68.0;
const FIELD_KEYS: f32 = 120.0;
const KEYS_ROOM: f32 = 52.0;
/// The most rows of a prompt's question, and of its note under a field.
const LABEL_ROWS: usize = 3;
const NOTE_ROWS: usize = 3;

/// The style of these screens, read once for a theme's tree.
#[derive(Debug)]
pub(crate) struct Style {
    /// The sheet, its rule and its scroll marks are drawn; else the screens are on the background alone.
    sheet: bool,
    text: Rgba,
    dim: Rgba,
    fill: Fill,
    stroke: Rgba,
    stroke_width: f32,
    shadow: Option<Shadow>,
    radius: f32,
    padding: f32,
    title: NativeFont,
    head: NativeFont,
    body: NativeFont,
    line: f32,
    field_font: NativeFont,
    field: Rgba,
    field_stroke: Rgba,
    focus: Rgba,
    caret: Rgba,
    rule: Rgba,
    track: Rgba,
    mark: Rgba,
    hint: Hint,
}

/// The menu's hints as its `template_hint` and `__hints__` have them.
#[derive(Debug)]
struct Hint {
    glyph: f32,
    tint: Rgba,
    key: (NativeFont, Rgba),
    what: (NativeFont, Rgba),
    gap: f32,
    space: f32,
    bottom: f32,
}

fn rgba(rgb: u32, a: u8) -> Rgba {
    Rgba { rgb, a }
}

impl Style {
    /// The style of a native theme's tree, or of the built-in tree with a theme.toml's variables; none for a BURG
    /// theme, whose screens stay as psboot draws them.
    pub(crate) fn of(t: &Theme) -> Option<Arc<Style>> {
        let b = t.menu_tree().filter(|b| b.dialect == Dialect::Native)?;
        static LAST: Mutex<Option<(Arc<Loaded>, Arc<Style>)>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, s)) = last.as_ref().filter(|l| Arc::ptr_eq(&l.0, b)) {
            return Some(s.clone());
        }
        let s = Arc::new(Style::read(&b.root, t));
        *last = Some((b.clone(), s.clone()));
        Some(s)
    }

    /// The style of `t`'s screens: its tree's sheet, else psboot's own look.
    pub(crate) fn own(t: &Theme) -> Arc<Style> {
        Style::of(t).unwrap_or_else(|| Arc::new(Style::plain(t)))
    }

    /// psboot's own look in the flat colours of `t`: no sheet, its own fonts and hints.
    pub(crate) fn plain(t: &Theme) -> Style {
        let (text, dim) = (rgba(t.text, 255), rgba(t.dim, 255));
        let of = |c: u32, a: f32| rgba(c, (a.clamp(0.0, 1.0) * 255.0).round() as u8);
        let none = rgba(0, 0);
        let edge = of(t.selection, t.selection_alpha * 2.5);
        Style {
            sheet: false,
            text,
            dim,
            fill: Fill::Color(none),
            stroke: none,
            stroke_width: 0.0,
            shadow: None,
            radius: 0.0,
            padding: 0.0,
            title: NativeFont { bold: true, px: metrics::TITLE },
            head: NativeFont { bold: false, px: PLAIN_HEAD },
            body: NativeFont { bold: false, px: metrics::TEXT },
            line: metrics::ROW,
            field_font: NativeFont { bold: true, px: FIELD_TEXT * metrics::FIELD },
            field: of(t.selection, t.selection_alpha),
            field_stroke: edge,
            focus: edge,
            caret: of(t.text, 0.8),
            rule: none,
            track: none,
            mark: none,
            hint: Hint::plain(text, dim),
        }
    }

    fn read(root: &Node, t: &Theme) -> Style {
        let vars = root.child("vars").map_or(&[][..], |v| &v.props[..]);
        let var = |k: &str| vars.iter().rev().find(|p| p.0 == k).map(|p| p.1.as_str());
        let color = |k: &str, or: Rgba| var(k).and_then(native_color).unwrap_or(or);
        let size = |k: &str, or: f32, most: f32| var(k).and_then(number).map_or(or, |n| n.clamp(0.0, most));
        let font = |k: &str, or: NativeFont| var(k).map_or(or, native_font);
        let text = color("text", rgba(t.text, 255));
        let dim = color("dim", rgba(t.dim, 255));
        let soft = |a: f32| Rgba { a: (f32::from(text.a) * a) as u8, ..text };
        let accent = color("accent", rgba(t.selection, 255));
        Style {
            sheet: true,
            text,
            dim,
            fill: var("sheet_fill").and_then(paint::fill).unwrap_or(Fill::Color(soft(0.05))),
            stroke: color("sheet_stroke", soft(0.12)),
            stroke_width: size("sheet_stroke_width", 1.5, 16.0),
            shadow: var("sheet_shadow").and_then(paint::shadow),
            radius: size("sheet_radius", 24.0, 256.0),
            padding: size("sheet_padding", 40.0, 256.0),
            title: font("sheet_title_font", NativeFont { bold: true, px: 30.0 }),
            head: font("sheet_head_font", NativeFont { bold: false, px: 22.0 }),
            body: font("sheet_text_font", NativeFont { bold: false, px: 24.0 }),
            line: size("sheet_line", 34.0, 256.0).max(4.0),
            field_font: font("sheet_field_font", NativeFont { bold: false, px: 26.0 }),
            field: color("sheet_field", soft(0.06)),
            field_stroke: color("sheet_field_stroke", soft(0.14)),
            focus: color("sheet_focus", accent),
            caret: color("sheet_caret", accent),
            rule: color("sheet_rule", soft(0.1)),
            track: color("sheet_track", soft(0.06)),
            mark: color("sheet_mark", soft(0.3)),
            hint: Hint::read(root, text, dim),
        }
    }
}

impl Hint {
    /// psboot's own hints: as large as its look's, from the bottom where its look has them.
    fn plain(text: Rgba, dim: Rgba) -> Hint {
        let glyph = PLAIN_GLYPH;
        let font = |bold| NativeFont { bold, px: PLAIN_HINT };
        // The glyphs' middle on the text's middle, the text's baseline on the foot.
        let bottom = metrics::FOOT + PLAIN_HINT * 0.36 - glyph / 2.0;
        Hint { glyph, tint: dim, key: (font(true), text), what: (font(false), dim), gap: 10.0, space: 40.0, bottom }
    }

    fn read(root: &Node, text: Rgba, dim: Rgba) -> Hint {
        let hint = root.child("template_hint");
        let part = |id: &str| hint.and_then(|h| h.at(&h.find_id(id)?));
        let place = ["screen", "places"].iter().find_map(|n| {
            let n = root.child(n)?;
            n.at(&n.find_id("__hints__")?)
        });
        let num =
            |n: Option<&Node>, k: &str, or: f32| n.and_then(|n| number(n.prop(k)?)).map_or(or, |v| v.clamp(0.0, 256.0));
        let font = |n: Option<&Node>, or: NativeFont| n.and_then(|n| n.prop("font")).map_or(or, native_font);
        let color = |n: Option<&Node>, k: &str, or: Rgba| n.and_then(|n| native_color(n.prop(k)?)).unwrap_or(or);
        let (b, k, w) = (part("b"), part("k"), part("w"));
        Hint {
            glyph: num(b, "height", 28.0).max(1.0),
            tint: color(b, "tint", text),
            key: (font(k, NativeFont { bold: true, px: 19.0 }), color(k, "color", text)),
            what: (font(w, NativeFont { bold: false, px: 19.0 }), color(w, "color", dim)),
            gap: num(hint.and_then(|h| h.children.first()), "space", 9.0),
            space: num(place, "space", 44.0),
            bottom: num(place, "attach_bottom", 36.0),
        }
    }
}

fn alpha(c: Rgba) -> f32 {
    f32::from(c.a) / 255.0
}

fn put(c: &mut Canvas, f: &mut Fonts, font: NativeFont, s: f32, x: f32, y: f32, color: Rgba, t: &str) -> f32 {
    let all = c.all();
    f.text_alpha(c, all, font.bold, font.px * s, x, y, color.rgb, alpha(color), t)
}

fn width(f: &mut Fonts, font: NativeFont, s: f32, t: &str) -> f32 {
    f.width(font.bold, font.px * s, t)
}

/// `t` centred on `cx`, cut with … to `max`.
fn centre(c: &mut Canvas, f: &mut Fonts, font: NativeFont, s: f32, cx: f32, y: f32, color: Rgba, t: &str, max: f32) {
    let t = f.fit(font.bold, font.px * s, t, max);
    let w = width(f, font, s, &t);
    put(c, f, font, s, cx - w / 2.0, y, color, &t);
}

/// `text` in rows no wider than `max`, `most` of them, centred on `cx`, the first row's baseline at `y`, each `step`
/// under the one before; how many rows.
fn centred(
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
    let rows = widgets::words(f, font.bold, font.px * s, text, max, most);
    for (i, r) in rows.iter().enumerate() {
        let w = width(f, font, s, r);
        put(c, f, font, s, cx - w / 2.0, y + step * i as f32, color, r);
    }
    rows.len()
}

fn bar(c: &mut Canvas, b: [f32; 4], r: f32, color: Rgba) {
    let all = Px { x0: 0, y0: 0, x1: c.w as i64, y1: c.h as i64 };
    paint::rounded(c, all, b, r, None, color);
}

/// The sheet's place on a screen and where its text goes.
struct Sheet {
    s: f32,
    mid: f32,
    /// How wide the rows are, and where they start.
    bw: f32,
    x: f32,
    /// The sheet itself.
    at: [f32; 4],
}

impl Sheet {
    fn on(c: &Canvas, st: &Style) -> Sheet {
        let (s, w, h) = (c.scale(), c.w as f32, c.h as f32);
        let (mid, bw) = (w / 2.0, (metrics::READING_WIDTH * s).min(w * 0.9));
        let pad = st.padding * s;
        let (x0, x1) = ((mid - bw / 2.0 - pad).max(0.0), (mid + bw / 2.0 + pad).min(w));
        let (y0, y1) = (TOP * s, (h - BOTTOM * s).max(TOP * s));
        Sheet { s, mid, bw, x: mid - bw / 2.0, at: [x0, y0, x1 - x0, y1 - y0] }
    }

    /// Where the scroll mark runs, right of the rows.
    fn mark_x(&self) -> f32 {
        let right = self.at[0] + self.at[2];
        let text = self.mid + self.bw / 2.0;
        text + (right - text) / 2.0
    }

    /// The rule under the title and the line under it, across the sheet inside its padding.
    fn rule(&self, c: &mut Canvas, st: &Style) {
        if !st.sheet {
            return;
        }
        let pad = (self.x - self.at[0]).max(0.0);
        let line = self.s.max(1.0).round();
        bar(c, [self.at[0] + pad, (RULE_AT * self.s).round(), self.at[2] - 2.0 * pad, line], 0.0, st.rule);
    }
}

/// The theme's background with the sheet on it, made once for a size and kept: the screens draw again on each key.
fn backdrop(c: &mut Canvas, cache: &mut Cache, t: &Theme, st: &Arc<Style>, sheet: &Sheet) {
    type Kept = (Arc<Canvas>, Arc<Style>, [u32; 4], Arc<Canvas>);
    static LAST: Mutex<Option<Kept>> = Mutex::new(None);
    if cache.bg.as_ref().is_none_or(|b| (b.w, b.h) != (c.w, c.h)) {
        cache.background(c, t);
    }
    let Some(bg) = cache.bg.clone() else { return };
    if !st.sheet {
        return c.px.copy_from_slice(&bg.px);
    }
    let at = sheet.at.map(f32::to_bits);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = last.as_ref().filter(|k| Arc::ptr_eq(&k.0, &bg) && Arc::ptr_eq(&k.1, st) && k.2 == at) {
        c.px.copy_from_slice(&k.3.px);
        return;
    }
    c.px.copy_from_slice(&bg.px);
    let s = sheet.s;
    let [x, y, w, h] = sheet.at;
    let b = Px { x0: x.round() as i64, y0: y.round() as i64, x1: (x + w).round() as i64, y1: (y + h).round() as i64 };
    let all = Px { x0: 0, y0: 0, x1: c.w as i64, y1: c.h as i64 };
    let r = st.radius * s;
    if let Some(sh) = &st.shadow {
        let sh = Shadow { x: sh.x * s, y: sh.y * s, blur: sh.blur * s, spread: sh.spread * s, color: sh.color };
        paint::shadow_box(c, &mut sprites::Kept::default(), all, b, r, &sh);
    }
    paint::fill_direct(c, all, b, r, &st.fill, 0.0);
    let line = st.stroke_width * s;
    if line > 0.0 {
        let b = [b.x0 as f32, b.y0 as f32, b.w() as f32, b.h() as f32];
        paint::rounded(c, all, b, r, Some(line.max(1.0)), st.stroke);
    }
    let mut made = Canvas::new(c.w, c.h);
    made.px.copy_from_slice(&c.px);
    *last = Some((bg, st.clone(), at, Arc::new(made)));
}

/// The hints along the bottom as the menu's are, centred on `mid`. Where each is, for a click on it, is kept in
/// `cache` as [`widgets::hints`] keeps it.
fn hints(c: &mut Canvas, f: &mut Fonts, cache: &mut Cache, st: &Style, mid: f32, hints: &[Shown]) {
    let (s, h) = (c.scale(), &st.hint);
    let y = c.h as f32 - (h.bottom + h.glyph / 2.0) * s;
    let (size, gap) = (h.glyph * s, h.gap * s);
    let pad = cache.pad.clone();
    let line = |(i, x)| Some((i, bind::lines(std::slice::from_ref(x), pad.as_ref()).pop()?));
    let hints: Vec<(usize, (String, &str, &str))> = hints.iter().enumerate().filter_map(line).collect();
    let mut draw = |mut c: Option<&mut Canvas>, f: &mut Fonts, x0: f32| {
        let (mut x, mut at) = (x0, vec![]);
        for (n, (i, (pad, key, what))) in hints.iter().enumerate() {
            if n > 0 {
                x += h.space * s;
            }
            let from = x;
            let g = widgets::button_glyph(c.as_deref_mut(), f, cache, pad, x, y, size, h.tint.rgb);
            x += g + if g > 0.0 { gap } else { 0.0 };
            for (text, (font, color)) in [(*key, h.key), (*what, h.what)].into_iter().filter(|p| !p.0.is_empty()) {
                if let Some(c) = c.as_deref_mut() {
                    put(c, f, font, s, x, y + font.px * s * 0.36, color, text);
                }
                x += width(f, font, s, text) + gap;
            }
            let m = (h.space * s / 2.0 - gap).max(0.0);
            at.push((*i, Rect { x: from - m, y: y - size, w: x - gap - from + 2.0 * m, h: 2.0 * size }));
        }
        (x - gap - x0, at)
    };
    let w = draw(None, f, 0.0).0;
    cache.hints = draw(Some(c), f, mid - w / 2.0).1;
}

/// `text` in rows as wide as the console's, in the theme's text.
pub(crate) fn rows(c: &Canvas, f: &mut Fonts, st: &Arc<Style>, text: &str) -> Vec<String> {
    wrap(f, st.body.bold, st.body.px * c.scale(), text, Sheet::on(c, st).bw)
}

/// Where in `total` rows the `per` shown from `first` are: a thin bar beside them, when there are more.
fn mark(c: &mut Canvas, st: &Style, x: f32, y0: f32, y1: f32, first: usize, per: usize, total: usize) {
    if total <= per || y1 <= y0 || !st.sheet {
        return;
    }
    let s = c.scale();
    let (w, room) = ((4.0 * s).max(2.0), y1 - y0);
    bar(c, [x - w / 2.0, y0, w, room], w / 2.0, st.track);
    let h = (room * per as f32 / total as f32).max((24.0 * s).min(room));
    let top = y0 + (room - h) * first.min(total - per) as f32 / (total - per) as f32;
    bar(c, [x - w / 2.0, top, w, h], w / 2.0, st.mark);
}

/// A field with a line being typed: `text` after `label`, a caret at char `at`, at its end a mark while Caps Lock is
/// on (the prompt's on the sheet, psboot's own in its look); edged in the accent when it is one of several lines
/// (`focus`).
fn field(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    st: &Style,
    b: [f32; 4],
    label: &str,
    text: &str,
    at: usize,
    focus: bool,
) {
    let s = c.scale();
    let [x, y, w, h] = b;
    let (u, mid) = (h / 72.0, y + h / 2.0);
    // As large as the field is high, against the command line's.
    let font = NativeFont { px: st.field_font.px * h / (metrics::FIELD * s), ..st.field_font };
    let base = mid + font.px * s * 0.36;
    bar(c, b, h / 2.0, st.field);
    let all = Px { x0: 0, y0: 0, x1: c.w as i64, y1: c.h as i64 };
    let edge = if focus { st.focus } else { st.field_stroke };
    paint::rounded(c, all, b, h / 2.0, Some((1.5 * s).max(1.0)), edge);
    let (mut room, right) = (w - 60.0 * u, x + w - 18.0 * u);
    // The prompt's mark is placed for its dialog's field, which is as high as the sheet's, not psboot's own.
    let tree = t.menu_tree().filter(|_| cache.caps && st.sheet);
    if let Some(left) = tree.and_then(|tb| prompt::caps(c, f, cache, t, tb, b, s)) {
        room = left - x - 48.0 * u;
    } else if cache.caps && !st.sheet {
        room -= widgets::caps_lock(c, f, t, right, mid, u) + 6.0 * u;
    } else if cache.caps {
        let (cf, ph) = (NativeFont { bold: true, px: 18.0 }, 36.0 * u);
        let pw = width(f, cf, s, CAPS) + ph;
        let px = right - pw;
        paint::rounded(c, all, [px, mid - ph / 2.0, pw, ph], ph / 2.0, Some((1.5 * s).max(1.0)), st.dim);
        put(c, f, cf, s, px + ph / 2.0, mid + 18.0 * s * 0.36, st.dim, CAPS);
        room -= pw + 6.0 * u;
    }
    let lw = put(c, f, font, s, x + 32.0 * u, base, st.dim, label);
    let x = x + 32.0 * u + lw;
    let (shown, at) = window(f, font.bold, font.px * s, text, at, room - lw);
    put(c, f, font, s, x, base, st.text, &shown);
    let before: String = shown.chars().take(at).collect();
    let cw = (2.0 * s).max(1.0).round();
    bar(c, [(x + width(f, font, s, &before)).round(), mid - 20.0 * u, cw, 40.0 * u], 0.0, st.caret);
}

/// Where psboot's own keyboard has its keys, row 0 at `y0`, a cell `unit` wide: where a click finds a key, whoever
/// draws it.
fn boxes(c: &Canvas, osk: &Osk, y0: f32, unit: f32) -> Vec<Rect> {
    let (x0, kh, gap) = (c.w as f32 / 2.0 - unit * osk::WIDTH / 2.0, unit * 0.86, unit * 0.12);
    let key =
        |k: &osk::Cap| Rect { x: x0 + k.x * unit + gap / 2.0, y: y0 + k.row as f32 * unit, w: k.w * unit - gap, h: kh };
    osk.caps().iter().map(key).collect()
}

/// The keyboard as the theme's prompt draws it, else as psboot does; where a click finds each key.
fn keyboard(c: &mut Canvas, f: &mut Fonts, cache: &mut Cache, t: &Theme, osk: &Osk, y0: f32, unit: f32) -> Vec<Rect> {
    match t.menu_tree().and_then(|b| prompt::keyboard(c, f, cache, t, b, osk, y0, unit)) {
        Some(_) => boxes(c, osk, y0, unit),
        None => widgets::keyboard(c, f, cache, t, osk, y0, unit),
    }
}

/// `text` under `title` and `head`, from row `first` (past the end: its last page). Returns the first row shown and
/// the rows a page holds.
pub(crate) fn page(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    st: &Arc<Style>,
    title: &str,
    head: &str,
    text: &str,
    first: usize,
    keys: &[Shown],
) -> (usize, usize) {
    let sh = Sheet::on(c, st);
    let (s, mid, bw) = (sh.s, sh.mid, sh.bw);
    backdrop(c, cache, t, st, &sh);
    centre(c, f, st.title, s, mid, TITLE_AT * s, st.text, title, bw);
    centre(c, f, st.head, s, mid, HEAD_AT * s, st.dim, head, bw);
    sh.rule(c, st);
    hints(c, f, cache, st, mid, keys);
    let (line, top) = (st.line * s, metrics::PAGE_TOP * s);
    let rows = wrap(f, st.body.bold, st.body.px * s, text, bw);
    let per = (((metrics::foot(c) - metrics::ABOVE_FOOT * s - top) / line) as usize).max(1);
    let first = first.min(rows.len().saturating_sub(per));
    for (i, r) in rows.iter().skip(first).take(per).enumerate() {
        put(c, f, st.body, s, sh.x, top + line * i as f32, st.text, r);
    }
    let size = st.body.px * s;
    let bottom = top + line * (per - 1) as f32 + size * 0.25;
    mark(c, st, sh.mark_x(), top - size * 0.75, bottom, first, per, rows.len());
    (first, per)
}

/// The command line: `rows` up to `back` from the end, the line being typed under them, and the keyboard on the
/// screen with `osk`. Returns the rows a page holds and the keyboard's keys' boxes.
pub(crate) fn console(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    st: &Arc<Style>,
    title: &str,
    rows: &[String],
    back: usize,
    typed: Option<(&str, &str, usize)>,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> (usize, Vec<Rect>) {
    let sh = Sheet::on(c, st);
    let (s, mid, bw, x) = (sh.s, sh.mid, sh.bw, sh.x);
    backdrop(c, cache, t, st, &sh);
    centre(c, f, st.title, s, mid, TITLE_AT * s, st.text, title, bw * 0.6);
    hints(c, f, cache, st, mid, keys);
    // From the bottom: the keyboard, the field over it, the rows in what is left.
    let foot = metrics::foot(c);
    let (unit, keys_top) = metrics::osk_place(foot, s, bw, osk.is_some());
    let (h, line, top) = (metrics::FIELD * s, st.line * s, metrics::CONSOLE_TOP * s);
    let y = keys_top - metrics::FIELD_GAP * s - h;
    let per = (((y - metrics::FIELD_GAP * s - top) / line) as usize + 1).max(1);
    let back = back.min(rows.len().saturating_sub(per));
    let from = rows.len().saturating_sub(back + per);
    for (i, r) in rows[from..rows.len() - back].iter().enumerate() {
        put(c, f, st.body, s, x, top + line * i as f32, st.text, r);
    }
    if back > 0 {
        let more = format!("↓ {back}");
        let mw = width(f, st.head, s, &more);
        put(c, f, st.head, s, x + bw - mw, TITLE_AT * s, st.dim, &more);
    }
    let size = st.body.px * s;
    mark(c, st, sh.mark_x(), top - size * 0.75, y - 20.0 * s, from, per, rows.len());
    if let Some((prompt, text, at)) = typed {
        field(c, f, cache, t, st, [x, y, bw, h], prompt, text, at, false);
    }
    (per, osk.map(|o| keyboard(c, f, cache, t, o, keys_top, unit)).unwrap_or_default())
}

/// An entry's `lines`, the one with the caret (line `at.0`, char `at.1`) in a field, `note` under them and the
/// keyboard on the screen with `osk`. Returns the keyboard's keys' boxes.
pub(crate) fn entry(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    st: &Arc<Style>,
    title: &str,
    head: &str,
    lines: &[String],
    at: (usize, usize),
    note: &str,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> Vec<Rect> {
    let sh = Sheet::on(c, st);
    let (s, mid, bw, x) = (sh.s, sh.mid, sh.bw, sh.x);
    backdrop(c, cache, t, st, &sh);
    centre(c, f, st.title, s, mid, TITLE_AT * s, st.text, title, bw);
    centre(c, f, st.head, s, mid, HEAD_AT * s, st.dim, head, bw);
    sh.rule(c, st);
    hints(c, f, cache, st, mid, keys);
    // From the bottom: the keyboard, the note over it, the lines in what is left.
    let foot = metrics::foot(c);
    let (unit, keys_top) = metrics::osk_place(foot, s, bw, osk.is_some());
    centre(c, f, st.head, s, mid, keys_top - metrics::NOTE_OVER_KEYS * s, st.dim, note, bw);
    let (h, step, top) = (metrics::FIELD * s, metrics::ENTRY_STEP * s, metrics::ENTRY_TOP * s);
    let room = (((keys_top - metrics::ENTRY_ROOM * s - top) / step) as usize).max(1);
    let first = at.0.saturating_sub(room - 1).min(lines.len().saturating_sub(room));
    let (u, font) = (h / 72.0, st.field_font);
    for (i, l) in lines.iter().enumerate().skip(first).take(room) {
        let y = top + step * (i - first) as f32;
        if i == at.0 {
            field(c, f, cache, t, st, [x, y, bw, h], "", l, at.1, true);
        } else {
            let l = f.fit(font.bold, font.px * s, l, bw - 60.0 * u);
            put(c, f, font, s, x + 32.0 * u, y + h / 2.0 + font.px * s * 0.36, st.dim, &l);
        }
    }
    let shown = room.min(lines.len()).max(1);
    mark(c, st, sh.mark_x(), top, top + step * (shown - 1) as f32 + h, first, room, lines.len());
    osk.map(|o| keyboard(c, f, cache, t, o, keys_top, unit)).unwrap_or_default()
}

/// What is being typed (a passphrase as dots) and the keyboard on the screen with `osk`; with `typed` None, a
/// message. Returns the keyboard's keys' boxes.
pub(crate) fn prompt(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    st: &Arc<Style>,
    title: &str,
    label: &str,
    typed: Option<(&str, usize)>,
    note: &str,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> Vec<Rect> {
    let s = c.scale();
    let mid = c.w as f32 / 2.0;
    let bw = (PROMPT_WIDTH * s).min(c.w as f32 * 0.9);
    // Room for the keyboard under it.
    let top = if osk.is_some() { PROMPT_TOP_KEYS } else { PROMPT_TOP } * s;
    backdrop(c, cache, t, st, &Sheet::on(c, st));
    centre(c, f, st.title, s, mid, top, st.text, title, bw);
    // What is under a row that wraps is as much lower.
    let (step, foot) = (PROMPT_STEP * s, metrics::foot(c));
    let more = |rows: usize| step * rows.saturating_sub(1) as f32;
    let asked = centred(c, f, PROMPT_LABEL, s, mid, top + LABEL_BELOW * s, step, st.text, label, bw, LABEL_ROWS);
    let top = top + more(asked);
    hints(c, f, cache, st, mid, keys);
    let Some((typed, at)) = typed else {
        let y = top + NOTE_BELOW * s;
        let room = ((foot - metrics::ABOVE_FOOT * s - y) / step) as usize + 1;
        centred(c, f, st.body, s, mid, y, step, st.dim, note, bw, room);
        return vec![];
    };
    let (y, h) = (top + FIELD_BELOW * s, PROMPT_FIELD * s);
    field(c, f, cache, t, st, [mid - bw / 2.0, y, bw, h], "", typed, at, false);
    // No more rows than leave the keyboard on the screen.
    let unit = (bw / osk::WIDTH).min(PROMPT_KEY * s);
    let under = if osk.is_some() { osk::HEIGHT as f32 * unit + KEYS_ROOM * s } else { 0.0 };
    let room = ((foot - metrics::ABOVE_FOOT * s - under - (y + h + FIELD_NOTE * s)) / step) as usize + 1;
    let rows = centred(c, f, st.body, s, mid, y + h + FIELD_NOTE * s, step, st.dim, note, bw, room.clamp(1, NOTE_ROWS));
    let y = y + more(rows);
    let Some(osk) = osk else { return vec![] };
    widgets::keyboard(c, f, cache, t, osk, y + h + FIELD_KEYS * s, unit)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::out::screens;
    use crate::render::widgets::tests::keep;
    use std::path::Path;

    /// The default theme (`None`) or one of the repository's themes/, as psboot loads it.
    fn shipped(name: Option<&str>) -> Theme {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../themes");
        match name {
            Some(n) => {
                Theme::from_dir(&std::fs::read_to_string(root.join(n).join("theme.toml")).unwrap(), &root.join(n))
            }
            None => {
                let mut t = Theme::default();
                t.builtin = Loaded::builtin(&root, "", &[]);
                t
            }
        }
    }

    /// psboot's own look of the same theme, which the sheet keeps the rows of.
    fn own(name: Option<&str>) -> Theme {
        let mut t = shipped(name);
        (t.own, t.builtin) = (None, None);
        t
    }

    fn said() -> String {
        let mut s = String::from("psboot> ls\n/dev/vda1: ext4 LABEL=kroot UUID=11111111-2222-3333-4444-555555555555\n");
        s += &"a long line of what a command wrote, to wrap; ".repeat(8);
        s += "\n";
        s += &(0..40).map(|i| format!("row {i}\n")).collect::<String>();
        s
    }

    fn help() -> String {
        (1..=90)
            .map(|i| {
                format!("{i:>2}. psboot reads the entries of every disk it finds; this is line {i} of the help.\n")
            })
            .collect::<String>()
            + &"A line much longer than the page is wide, which wraps onto the next row as the console's do. ".repeat(4)
    }

    fn lines() -> Vec<String> {
        vec![
            format!("linux /boot/vmlinuz-6.17.9 root=UUID=1234 rw quiet splash {}", "console=tty0 ".repeat(14)),
            "initrd /boot/initramfs-6.17.9.img".into(),
            "options rhgb".into(),
        ]
    }

    /// Each screen, as the sheet draws it and as psboot's own look does: the console's rows wrapped the same, no
    /// fewer rows on a page or the console, the keyboard's keys and the hints where a click finds them.
    fn screens(t: &Theme, theme: Option<&str>, w: usize, h: usize, osk: bool) {
        let (mut c, mut f, mut cache) = (Canvas::new(w, h), Fonts::with(t.fonts.as_ref()), Cache::default());
        let (mut o, mut oc) = (Canvas::new(w, h), Cache::default());
        let (plain, name) = (own(theme), theme.unwrap_or("default"));
        let k = Osk::default();
        let osk = osk.then_some(&k);
        let tag = |screen: &str| format!(".n8-{name}-{screen}{}-{w}x{h}", if osk.is_some() { "-osk" } else { "" });
        // The console with what a command wrote and a line being typed.
        let rows = screens::rows(&c, &mut f, t, &said());
        assert_eq!(rows, screens::rows(&c, &mut f, &plain, &said()), "{name} {w}x{h}");
        let typed = Some(("psboot> ", "linux /boot/vmlinuz-6.17 root=UUID=1234 rw quiet", 18));
        let keys = bind::CONSOLE.screen.hints(0);
        let (per, boxes) = screens::console(&mut c, &mut f, &mut cache, t, "psboot", &rows, 0, typed, osk, &keys);
        keep(&c, &tag("console"));
        let (was, old) = screens::console(&mut o, &mut f, &mut oc, &plain, "psboot", &rows, 0, typed, osk, &keys);
        assert!(per >= was && boxes == old, "{name} {w}x{h}: {per} {was}");
        assert_eq!(
            cache.hints.iter().map(|h| h.0).collect::<Vec<_>>(),
            oc.hints.iter().map(|h| h.0).collect::<Vec<_>>()
        );
        assert!(c.px != o.px);
        if osk.is_none() {
            cache.caps = true;
            screens::console(&mut c, &mut f, &mut cache, t, "psboot", &rows, 9, typed, osk, &keys);
            cache.caps = false;
            keep(&c, &tag("console-back"));
        }
        // A page of help, its first and a later one; a page has no keyboard.
        let keys = bind::READ.hints(0);
        for (at, screen) in [(0, "page"), (40, "page-later")].into_iter().filter(|_| osk.is_none()) {
            let (first, per) = screens::page(&mut c, &mut f, &mut cache, t, "psboot", "Help", &help(), at, &keys);
            keep(&c, &tag(screen));
            let was = screens::page(&mut o, &mut f, &mut oc, &plain, "psboot", "Help", &help(), at, &keys);
            assert!(per >= was.1 && first == at.min(first), "{name} {w}x{h}: {per} {was:?}");
            assert_eq!(cache.hints.iter().map(|h| h.0).collect::<Vec<_>>(), [0, 2]);
        }
        // An entry with a long command line, the caret inside it.
        let keys = bind::ENTRY.screen.hints(bind::SHELL);
        let at = (0, 70);
        let boxes =
            screens::entry(&mut c, &mut f, &mut cache, t, "psboot", "Fedora Linux 43", &lines(), at, "", osk, &keys);
        keep(&c, &tag("entry"));
        let old =
            screens::entry(&mut o, &mut f, &mut oc, &plain, "psboot", "Fedora Linux 43", &lines(), at, "", osk, &keys);
        assert!(boxes == old, "{name} {w}x{h}");
        let many: Vec<String> = lines().into_iter().chain((0..20).map(|i| format!("line {i}"))).collect();
        screens::entry(
            &mut c,
            &mut f,
            &mut cache,
            t,
            "psboot",
            "Fedora Linux 43",
            &many,
            (21, 3),
            "For this boot only",
            osk,
            &keys,
        );
        keep(&c, &tag("entry-many"));
        // Every hint clicked is on the screen.
        assert!(cache.hints.iter().all(|(_, r)| r.x >= 0.0 && r.x + r.w <= w as f32 && r.y + r.h <= h as f32 + 1.0));
    }

    /// The default theme, `light` and `classic` at the sizes the owner looks at, kept as `.n8-<theme>-<screen>-<w>x<h>`.
    #[test]
    fn the_sheet_screens_in_the_shipped_themes() {
        for theme in [None, Some("light"), Some("classic")] {
            let t = shipped(theme);
            assert!(Style::of(&t).is_some());
            for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
                screens(&t, theme, w, h, false);
            }
            screens(&t, theme, 1920, 1080, true);
        }
    }

    /// A theme's colours, background, font and sheet variables change these screens; a BURG theme has none of it.
    #[test]
    fn a_themes_variables_change_the_sheet_screens() {
        let root = crate::tree::node::tests::scratch("n8-vars");
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts");
        let draw = |t: &Theme| {
            let (mut c, mut f, mut cache) = (Canvas::new(960, 540), Fonts::with(t.fonts.as_ref()), Cache::default());
            let rows = screens::rows(&c, &mut f, t, &said());
            let typed = Some(("psboot> ", "ls /boot", 4));
            screens::console(
                &mut c,
                &mut f,
                &mut cache,
                t,
                "psboot",
                &rows,
                0,
                typed,
                None,
                &bind::CONSOLE.screen.hints(0),
            );
            let mut p = Canvas::new(960, 540);
            screens::page(&mut p, &mut f, &mut cache, t, "psboot", "Help", &help(), 0, &bind::READ.hints(0));
            let mut e = Canvas::new(960, 540);
            let keys = bind::ENTRY.screen.hints(0);
            screens::entry(&mut e, &mut f, &mut cache, t, "psboot", "Fedora", &lines(), (0, 9), "", None, &keys);
            [c, p, e]
        };
        let theme = |n: usize, toml: &str| {
            let dir = root.join(format!("t{n}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("r.otf"), std::fs::read(fonts.join("Inter-SemiBold.otf")).unwrap()).unwrap();
            let t = Theme::from_dir(toml, &dir);
            assert!(Style::of(&t).is_some(), "{toml}");
            t
        };
        let base = draw(&theme(0, ""));
        assert!(base.iter().zip(draw(&shipped(None)).iter()).all(|(a, b)| a.px == b.px), "an empty theme.toml");
        let cases = [
            "[background]\ncolor = \"#203040\"",
            "[colors]\ntext = \"#ff8000\"",
            "[colors]\ndim = \"#00ff00\"",
            "[fonts]\nregular = \"r.otf\"",
            "[vars]\nfont = \"Inter 700\"\nsheet_text_font = \"Inter 600 24\"\nsheet_title_font = \"Inter 400 40\"",
            "[vars]\naccent = \"#ff00ff\"",
            "[vars]\nsheet_fill = \"#20304080\"\nsheet_radius = \"4\"",
            "[vars]\nsheet_shadow = \"0 0 0 0 none\"\nsheet_stroke = \"none\"",
            "[vars]\nsheet_padding = \"120\"",
        ];
        for (n, toml) in cases.iter().enumerate() {
            let got = draw(&theme(n + 1, toml));
            keep(&got[0], &format!(".n8-key-{n}"));
            for (i, (a, b)) in got.iter().zip(&base).enumerate() {
                let changed = (0..a.px.len()).filter(|&p| a.px[p] != b.px[p]).count();
                // The accent is the caret's and the picked line's alone, which a page has none of.
                let least = if toml.contains("accent") { [1, 0, 50][i] } else { 50 };
                assert!(changed >= least, "{toml}: screen {i}: {changed} pixels changed");
            }
        }
        // A colour the theme's tree gives in its own vars, and the menu's hint style from its template_hint.
        let st = Style::of(&shipped(Some("classic"))).unwrap();
        assert_eq!((st.text.rgb, st.dim.rgb, st.hint.glyph, st.hint.space), (0xf2f4f7, 0x8a94a3, 30.0, 50.0));
        let st = Style::of(&shipped(Some("light"))).unwrap();
        assert_eq!((st.text.rgb, st.caret.rgb), (0x15171b, 0x2f6fed));
        let burg = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/burg/themes");
        assert!(Style::of(&Theme::burg(&burg, "plain").unwrap()).is_none());
        assert!(Style::of(&Theme::default()).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The console's and the editor's keyboard is the prompt's: a `template_key` on each of psboot's own keys, the
    /// picked one in `key_focus`, a held Shift in `key_held`, also scaled down on a narrow screen; a click finds the
    /// keys where it found them before. Caps Lock's mark is the prompt's `__caps__`.
    #[test]
    fn the_keyboard_and_caps_lock_are_the_prompts() {
        let root = crate::tree::node::tests::scratch("n11-keys");
        std::fs::create_dir_all(root.join("pink")).unwrap();
        let toml = "[vars]\nkey_focus = \"#ff00ff\"\nprompt_caps = \"#00ff00\"\n";
        let mut f = Fonts::new();
        let near = |a: u32, b: u32| (0..3).all(|i| ((a >> (8 * i)) & 255).abs_diff((b >> (8 * i)) & 255) <= 3);
        let at = |c: &Canvas, x: f32, y: f32| c.px[y as usize * c.w + x as usize] & 0xff_ffff;
        let o = Osk { row: 1, col: 3, shift: true };
        let caps = o.caps();
        let picked = caps.iter().position(|k| k.row == 1 && k.x == o.at().x).unwrap();
        let shift = caps.iter().position(|k| k.press == osk::Press::Shift).unwrap();
        for theme in [None, Some("light"), Some("classic"), Some("pink")] {
            let t = match theme {
                Some("pink") => Theme::from_dir(toml, &root.join("pink")),
                _ => shipped(theme),
            };
            let focus = if theme == Some("pink") { 0xff00ff } else { 0x2f6fed };
            for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160), (720, 1080)] {
                let mut c = Canvas::new(w, h);
                let rows = ["row".to_string()];
                let (keys, typed) = (bind::CONSOLE.screen.hints(0), Some(("> ", "ls", 2)));
                let (_, boxes) = screens::console(
                    &mut c,
                    &mut f,
                    &mut Cache::default(),
                    &t,
                    "psboot",
                    &rows,
                    0,
                    typed,
                    Some(&o),
                    &keys,
                );
                let mut plain = match theme {
                    Some("pink") => Theme::from_dir(toml, &root.join("pink")),
                    n => own(n),
                };
                (plain.own, plain.builtin) = (None, None);
                let mut was = Canvas::new(w, h);
                let old = screens::console(
                    &mut was,
                    &mut f,
                    &mut Cache::default(),
                    &plain,
                    "psboot",
                    &rows,
                    0,
                    typed,
                    Some(&o),
                    &keys,
                );
                assert!(boxes == old.1, "{theme:?} {w}x{h}");
                let unit = boxes[1].x - boxes[0].x;
                let mut e = Canvas::new(w, h);
                let lines = ["ls".to_string()];
                let keys = bind::ENTRY.screen.hints(0);
                let in_entry = screens::entry(
                    &mut e,
                    &mut f,
                    &mut Cache::default(),
                    &t,
                    "psboot",
                    "",
                    &lines,
                    (0, 1),
                    "",
                    Some(&o),
                    &keys,
                );
                // Each key the tree draws sits on the box a click finds it in.
                let b = t.menu_tree().unwrap();
                let mut k = Canvas::new(w, h);
                let drawn =
                    prompt::keyboard(&mut k, &mut f, &mut Cache::default(), &t, b, &o, boxes[0].y, unit).unwrap();
                assert_eq!(drawn.len(), boxes.len());
                for (i, (d, b)) in drawn.iter().zip(&boxes).enumerate() {
                    let off = (d.x + d.w / 2.0 - b.x - b.w / 2.0).abs().max((d.y + d.h / 2.0 - b.y - b.h / 2.0).abs());
                    let wider = (d.w - b.w).abs().max((d.h - b.h).abs());
                    assert!(off <= 1.5 && wider <= 2.0 + 0.02 * unit, "{theme:?} {w}x{h} key {i}: {d:?} {b:?}");
                }
                // The picked key in the theme's focus, Shift held unlike a key that is not.
                for (c, boxes) in [(&c, &boxes), (&e, &in_entry)] {
                    let top = |i: usize| at(c, boxes[i].x + boxes[i].w / 2.0, boxes[i].y + 0.1 * unit);
                    assert!(near(top(picked), focus), "{theme:?} {w}x{h}: {:06x}", top(picked));
                    assert!(!near(top(0), focus) && top(shift) != top(caps.len() - 1), "{theme:?} {w}x{h}");
                }
                keep(&c, &format!(".n11-{}-console-shift-{w}x{h}", theme.unwrap_or("default")));
                // Caps Lock's mark, in the prompt's paint.
                let mut cache = Cache::default();
                cache.caps = true;
                screens::console(&mut c, &mut f, &mut cache, &t, "psboot", &rows, 0, typed, None, &keys);
                let green = c.px.iter().filter(|p| near(**p & 0xff_ffff, 0x00ff00)).count();
                assert_eq!(green > 100, theme == Some("pink"), "{theme:?} {w}x{h}: {green}");
                let field = [100.0, 100.0, 900.0, 56.0];
                let left = prompt::caps(&mut c, &mut f, &mut cache, &t, b, field, 1.0).unwrap();
                assert!(left > 500.0 && left < 1000.0, "{theme:?} {w}x{h}: {left}");
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// psboot's own typed line says Caps Lock in its own outlined pill, inside the field: its middle on the field's,
    /// its end 18/72 of the field's height from the field's, in every theme.
    #[test]
    fn psboot_s_own_line_has_its_caps_lock_pill_in_the_field() {
        let burg = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/burg/themes");
        for t in [shipped(None), shipped(Some("classic")), Theme::burg(&burg, "plain").unwrap()] {
            let mut f = Fonts::with(t.fonts.as_ref());
            for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
                let shot = |caps: bool, f: &mut Fonts| {
                    let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
                    cache.caps = caps;
                    let keys = bind::LINE.screen.hints(0);
                    screens::prompt(&mut c, f, &mut cache, &t, "psboot", "Unlock", Some(("••••", 4)), "", None, &keys);
                    c
                };
                let (off, on) = (shot(false, &mut f), shot(true, &mut f));
                let s = on.scale();
                let changed =
                    (0..on.px.len()).filter(|&i| on.px[i] != off.px[i]).map(|i| ((i % w) as f32, (i / w) as f32));
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, 0.0f32, 0.0f32);
                for (x, y) in changed {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1.0), y1.max(y + 1.0));
                }
                let bw = (PROMPT_WIDTH * s).min(w as f32 * 0.9);
                let (fx, fy, fh) = (w as f32 / 2.0 - bw / 2.0, (PROMPT_TOP + FIELD_BELOW) * s, PROMPT_FIELD * s);
                let at = format!("{w}x{h}: {x0} {y0} {x1} {y1} in {fx} {fy} {bw} {fh}");
                assert!(x0 > fx + bw / 2.0 && y0 > fy && y1 < fy + fh, "{at}");
                assert!(((y0 + y1) / 2.0 - (fy + fh / 2.0)).abs() <= 1.0, "{at}");
                assert!((fx + bw - x1 - 18.0 * fh / 72.0).abs() <= 2.0, "{at}");
                // An outline: the pill's middle is the field's own.
                let inside = on.px[((y0 + y1) / 2.0) as usize * w + (x0 + 3.0 * s) as usize];
                assert_eq!(inside, off.px[((y0 + y1) / 2.0) as usize * w + (x0 + 3.0 * s) as usize], "{at}");
            }
        }
    }

    /// The focus moved from key to key on the console's keyboard at 3840x2160, in the built-in tree.
    /// `cargo test --release -p psboot-ui -- --ignored the_console_keys_timed --nocapture`
    #[test]
    #[ignore]
    fn the_console_keys_timed() {
        let (mut c, mut f, mut cache, t) = (Canvas::new(3840, 2160), Fonts::new(), Cache::default(), shipped(None));
        let rows = screens::rows(&c, &mut f, &t, &said());
        let (keys, typed) = (bind::CONSOLE.screen.hints(0), Some(("psboot> ", "ls /boot", 8)));
        let mut osk = Osk::default();
        screens::console(&mut c, &mut f, &mut cache, &t, "psboot", &rows, 0, typed, Some(&osk), &keys);
        for _ in 0..3 {
            let (moves, started) = (60, std::time::Instant::now());
            for _ in 0..moves {
                osk.step(&crate::input::Key::Right);
                screens::console(&mut c, &mut f, &mut cache, &t, "psboot", &rows, 0, typed, Some(&osk), &keys);
            }
            eprintln!("the console's keyboard: {:?} a move", started.elapsed() / moves);
        }
    }

    /// Each `vars` block of the built-in theme.ui sits at its root and merges into its one `vars`, and theme.toml's
    /// `[vars]` overrides every variable of the menu, the questions, the prompt and these screens.
    #[test]
    fn every_built_in_variable_is_a_themes_to_set() {
        let text = crate::tree::native::builtin("theme.ui").unwrap();
        let (mut names, mut blocks, mut inside) = (vec![], 0, false);
        for l in text.lines() {
            match l {
                "vars {" => (inside, blocks) = (true, blocks + 1),
                "}" => inside = false,
                l if inside => names.extend(l.split_once(" = ").map(|p| p.0.trim())),
                _ => {}
            }
        }
        assert!(blocks == 5 && names.len() > 50, "{blocks} {}", names.len());
        let over: Vec<(String, String)> =
            names.iter().enumerate().map(|(i, n)| (n.to_string(), format!("#{:06x}", i + 1))).collect();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../themes");
        for (b, theme) in [(Loaded::builtin(&root, "", &over).unwrap(), "built-in"), {
            let t = Theme::from_dir(
                &std::iter::once("[vars]".to_string())
                    .chain(over.iter().map(|(k, v)| format!("{k} = \"{v}\"")))
                    .collect::<Vec<_>>()
                    .join("\n"),
                &root.join("classic"),
            );
            (t.own.unwrap(), "classic")
        }] {
            let vars: Vec<&Node> = b.root.children.iter().filter(|c| c.name == "vars").collect();
            assert_eq!(vars.len(), 1, "{theme}");
            for (k, v) in &over {
                assert_eq!(vars[0].prop(k), Some(v.as_str()), "{theme}: {k}");
            }
            fn nested(n: &Node) -> bool {
                n.children.iter().any(|c| c.name == "vars" || nested(c))
            }
            assert!(!b.root.children.iter().any(nested), "{theme}: a vars inside a node");
        }
    }

    /// The built-in tree with `over` for its variables: its style read and the three screens drawn at a few sizes,
    /// for the no-panic test.
    pub(crate) fn exercise(themes: &Path, over: &[(String, String)], pick: usize) {
        let mut t = Theme::default();
        t.builtin = Loaded::builtin(themes, "", over);
        let Some(st) = Style::of(&t) else { return };
        draw_all(&t, &st, pick);
    }

    /// Any tree's style, read and drawn with.
    pub(crate) fn exercise_tree(root: &Node, pick: usize) {
        let t = Theme::default();
        draw_all(&t, &Arc::new(Style::read(root, &t)), pick);
    }

    fn draw_all(t: &Theme, st: &Arc<Style>, pick: usize) {
        assert!(st.radius.is_finite() && st.padding.is_finite() && st.line >= 4.0 && st.hint.glyph >= 1.0);
        let (w, h) = [(1, 1), (64, 48), (320, 240), (200, 900)][pick % 4];
        let (mut c, mut f, mut cache) = (Canvas::new(w, h), Fonts::new(), Cache::default());
        let k = Osk::default();
        let osk = pick.is_multiple_of(2).then_some(&k);
        let words = ["", "é\n\tx", &"a long word".repeat(60)];
        let text = words[pick % 3];
        let rows = wrap(&mut f, st.body.bold, st.body.px * c.scale(), text, Sheet::on(&c, st).bw);
        let typed = Some(("> ", text, pick % 7));
        let back = [0, 3, usize::MAX][pick % 3];
        let keys = bind::CONSOLE.screen.hints(0);
        super::console(&mut c, &mut f, &mut cache, t, st, text, &rows, back, typed, osk, &keys);
        let first = usize::MAX * (pick % 2);
        super::page(&mut c, &mut f, &mut cache, t, st, text, text, text, first, &bind::READ.hints(0));
        let lines: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        let at = [(0, 0), (2, 99), (99, usize::MAX)][pick % 3];
        let keys = bind::ENTRY.screen.hints(1);
        super::entry(&mut c, &mut f, &mut cache, t, st, text, text, &lines, at, text, osk, &keys);
        super::entry(&mut c, &mut f, &mut cache, t, st, text, text, &[], at, text, osk, &keys);
    }
}
