//! Pictures made for a native tree and kept between frames: the paint's gradients and shadows, and psboot's own
//! pictures that a tree's sources name ([`super::source`]), found and drawn as psboot's own look does, at their
//! boxes' size.
use super::draw::px;
use super::node::Node;
use super::source::{Source, of};
use super::value::{Dialect, Kind, Sheet};
use crate::frame::Cache;
use crate::gfx::{Canvas, Fonts, cover};
use crate::icons::{self, Sprite};
use crate::menu::Item;
use crate::render::widgets;
use crate::theme::Theme;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

/// The most pixels of kept pictures, and how many are kept.
const KEPT_MAX: usize = 24 << 20;
const KEPT_COUNT: usize = 256;
/// The widest or highest picture a source makes, in screen pixels.
pub const SPRITE_SIDE_MAX: i64 = 2048;

/// A letter tile's font size, margin and corner radius, as parts of its side; its baseline below the middle, as a
/// part of the font size.
const LETTER_FONT: f32 = 0.46;
const LETTER_MARGIN: f32 = 0.08;
const LETTER_RADIUS: f32 = 0.24;
const LETTER_BASELINE: f32 = 0.36;

/// Pictures made for paint, by what they are, kept between frames.
#[derive(Default)]
pub struct Kept {
    pub(super) made: HashMap<u64, Made>,
    px: usize,
    /// How often a picture was asked for.
    asked: u64,
}

/// A picture kept, `None` when it could not be made, and when it was asked for last.
pub(super) struct Made {
    sprite: Option<Rc<Sprite>>,
    asked: u64,
    /// The file it is of, whose address is in its key: held so that no other file gets that address.
    _file: Option<Arc<[u8]>>,
}

impl Kept {
    pub fn get(&mut self, key: u64, make: impl FnOnce() -> Option<Sprite>) -> Option<Rc<Sprite>> {
        match self.kept(key) {
            Some(s) => s,
            None => self.keep(key, make(), None),
        }
    }

    /// What is kept for `key`: `None` when nothing is, `Some(None)` when nothing could be made.
    pub fn kept(&mut self, key: u64) -> Option<Option<Rc<Sprite>>> {
        self.asked += 1;
        let m = self.made.get_mut(&key)?;
        m.asked = self.asked;
        Some(m.sprite.clone())
    }

    /// Keeps `s`, made of `file` where `key` has that file's address; the ones asked for longest ago make room.
    pub fn keep(&mut self, key: u64, s: Option<Sprite>, file: Option<Arc<[u8]>>) -> Option<Rc<Sprite>> {
        let sprite = s.map(Rc::new);
        let size = |s: &Option<Rc<Sprite>>| s.as_ref().map_or(0, |s| s.px.len());
        let n = size(&sprite);
        while self.made.len() >= KEPT_COUNT || self.px.saturating_add(n) > KEPT_MAX {
            let Some(old) = self.made.iter().min_by_key(|m| m.1.asked).map(|m| *m.0) else { break };
            self.px -= self.made.remove(&old).map_or(0, |m| size(&m.sprite));
        }
        self.px += n;
        let made = Made { sprite: sprite.clone(), asked: self.asked, _file: file };
        if let Some(was) = self.made.insert(key, made) {
            self.px -= size(&was.sprite);
        }
        sprite
    }
}

pub fn key(what: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    what.hash(&mut h);
    h.finish()
}

/// The letter tile of `it`, `size` across, as psboot's own look draws it.
fn letter(f: &mut Fonts, it: &Item, size: usize) -> Sprite {
    let (ch, color) = widgets::letter_of(it);
    let s = size as f32;
    let mut c = Canvas::new(size, size);
    c.px.fill(color);
    let (t, fs) = (ch.to_string(), s * LETTER_FONT);
    let w = f.width(true, fs, &t);
    f.text(&mut c, true, fs, (s - w) / 2.0, s / 2.0 + fs * LETTER_BASELINE, 0xffffff, &t);
    let m = s * LETTER_MARGIN;
    let r = (s * LETTER_RADIUS).min((s - 2.0 * m) / 2.0);
    let mut px = c.px;
    for (i, p) in px.iter_mut().enumerate() {
        let k = cover(m, m, s - 2.0 * m, s - 2.0 * m, r, None, (i % size) as i64, (i / size) as i64);
        *p = premul(*p, (k * 255.0).round() as u32);
    }
    Sprite { w: size, h: size, px }
}

/// `rgb` at alpha `a` (0 to 255), premultiplied.
fn premul(rgb: u32, a: u32) -> u32 {
    let ch = |sh: u32| (((rgb >> sh) & 0xff) * a + 127) / 255;
    a << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
}

/// A pad's button `name`, `h` high, in `tint`, as psboot's hints draw it.
fn pad(f: &mut Fonts, cache: &mut Cache, name: &str, h: usize, tint: u32) -> Option<Sprite> {
    let size = h as f32;
    let w = widgets::button_glyph(None, f, cache, name, 0.0, 0.0, size, 0xffffff).ceil() as i64;
    if w <= 0 || w > SPRITE_SIDE_MAX {
        return None;
    }
    // White on black: how bright a pixel is, is how much of the button it is.
    let mut c = Canvas::new(w as usize, h);
    widgets::button_glyph(Some(&mut c), f, cache, name, 0.0, size / 2.0, size, 0xffffff);
    let px = c.px.iter().map(|p| premul(tint, (p >> 16 & 0xff).max(p >> 8 & 0xff).max(p & 0xff))).collect();
    Some(Sprite { w: w as usize, h, px })
}

/// The mark of an entry with versions in `tint`, `side` across: a chevron, down, or `part` of 1 turned right.
pub(super) fn arrow(side: usize, tint: u32, part: f32) -> Sprite {
    let mix = |a: f32, b: f32| a + (b - a) * part;
    // As it points right, from the middle of the box, which is 1 across.
    let (tip, back, half, thick) = (mix(0.11, 0.1), mix(-0.11, -0.08), mix(0.26, 0.18), mix(0.042, 0.036));
    let lines = [(back, -half), (back, half)];
    let (sin, cos) = ((1.0 - part) * std::f32::consts::FRAC_PI_2).sin_cos();
    let k = side as f32;
    let away = |x: f32, y: f32, (ax, ay): (f32, f32)| {
        let (dx, dy) = (ax - tip, ay);
        let at = (((x - tip) * dx + y * dy) / (dx * dx + dy * dy).max(1e-9)).clamp(0.0, 1.0);
        (x - tip - at * dx).hypot(y - at * dy)
    };
    let pixel = |i: usize| {
        let (x, y) = (((i % side) as f32 + 0.5) / k - 0.5, ((i / side) as f32 + 0.5) / k - 0.5);
        let (x, y) = (x * cos + y * sin, y * cos - x * sin);
        let near = lines.iter().map(|&l| away(x, y, l)).fold(f32::MAX, f32::min);
        premul(tint, (((thick - near) * k + 0.5).clamp(0.0, 1.0) * 255.0) as u32)
    };
    Sprite { w: side, h: side, px: (0..side * side).map(pixel).collect() }
}

/// Pictures for the native image nodes of `screen` (laid out, its paths from it) that name a source, by where they
/// are; inside an item's subtree `items` gives the entry (its path, its item). `s` is the scale; pictures are kept
/// in the cache between frames.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve(
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    screen: &Node,
    sheet: Sheet,
    s: f32,
    items: &[(&[usize], &Item)],
    out: &mut Vec<(Vec<usize>, Rc<Sprite>)>,
) {
    if sheet.dialect != Dialect::Native {
        return;
    }
    let mut stack: Vec<(Vec<usize>, &Node)> = vec![(vec![], screen)];
    while let Some((path, n)) = stack.pop() {
        if !n.laid.visible {
            continue;
        }
        for (i, c) in n.children.iter().enumerate().rev() {
            let mut p = path.clone();
            p.push(i);
            stack.push((p, c));
        }
        let Some(src) = of(&sheet, n).filter(|_| n.laid.kind == Some(Kind::Image)) else { continue };
        let b = px(n.laid.outer, s);
        if n.laid.outer.intersect(n.laid.clip).is_empty()
            || b.empty()
            || b.w() > SPRITE_SIDE_MAX
            || b.h() > SPRITE_SIDE_MAX
        {
            continue;
        }
        // Only an entry's own picture depends on the item it is in.
        let own = matches!(src, Source::Entry | Source::Glyph | Source::Letter);
        let item = items.iter().find(|(p, _)| own && path.starts_with(p)).map(|i| i.1);
        let tint = sheet.get_state(n, "tint").and_then(|v| sheet.color(v)).unwrap_or(t.text);
        let grey = sheet.get_state(n, "filter") == Some("grey");
        let side = b.w().min(b.h()) as usize;
        let file = item.and_then(|it| it.look.icon.clone());
        let who = item.map(|it| (&it.look.ids, it.look.own, widgets::letter_of(it)));
        let k = key((src, who, file.as_ref().map(|f| f.as_ptr()), b.w(), b.h(), tint, grey));
        let made = match cache.images.pictures.kept(k) {
            Some(m) => m,
            None => {
                let mut sp = match (src, item) {
                    (Source::Entry, Some(it)) => {
                        let icon = t.entry_icon(&it.look, tint).and_then(|b| icons::decode(&b, side));
                        Some(icon.unwrap_or_else(|| letter(f, it, side)))
                    }
                    (Source::Glyph, Some(it)) => {
                        let icon = t.entry_mark(&it.look, tint).and_then(|b| icons::decode(&b, side));
                        Some(icon.unwrap_or_else(|| letter(f, it, side)))
                    }
                    (Source::Letter, Some(it)) => Some(letter(f, it, side)),
                    (Source::Entry | Source::Glyph | Source::Letter, None) => None,
                    (Source::Warning, _) => t.icon(&["warning".into()]).and_then(|b| icons::decode(&b, side)),
                    (Source::Icon(id), _) => t.icon_in(&[id.into()], tint).and_then(|b| icons::decode(&b, side)),
                    (Source::Mark(id), _) => t.mark_in(&[id.into()], tint).and_then(|b| icons::decode(&b, side)),
                    (Source::Pad(name), _) => pad(f, cache, name, b.h() as usize, tint),
                };
                if let Some(sp) = sp.as_mut().filter(|_| grey) {
                    icons::grey(sp);
                }
                cache.images.pictures.keep(k, sp, file)
            }
        };
        if let Some(sp) = made {
            out.push((path, sp));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_core::icon::Look;

    #[test]
    fn the_pictures_asked_for_longest_ago_make_room() {
        let dot = || Some(Sprite { w: 1, h: 1, px: vec![0] });
        let mut k = Kept::default();
        for i in 0..KEPT_COUNT as u64 {
            k.get(i, dot);
        }
        k.get(0, || panic!("kept"));
        k.get(1000, dot);
        assert_eq!((k.made.len(), k.px), (KEPT_COUNT, KEPT_COUNT));
        assert!(k.kept(0).is_some() && k.kept(1).is_none() && k.kept(2).is_some());
        // One that takes all the room there is.
        k.get(1001, || Some(Sprite { w: KEPT_MAX, h: 1, px: vec![0; KEPT_MAX] }));
        assert_eq!((k.made.len(), k.px), (1, KEPT_MAX));
    }

    /// Entries that look alike share a picture and those that differ do not, wherever they are; a mark is the same
    /// picture in every row; a row out of sight gets none.
    #[test]
    fn a_picture_goes_by_the_look() {
        let sheet_root = Node::named("root");
        let sheet = Sheet::of(&sheet_root, Dialect::Native);
        let all = crate::tree::layout::Rect { x: 0, y: 0, w: 100, h: 100 };
        let pictured = |src: &str, y: i32| {
            let mut n = Node::named("image");
            n.set("image", src);
            (n.laid.kind, n.laid.visible, n.laid.clip) = (Some(Kind::Image), true, all);
            n.laid.outer = crate::tree::layout::Rect { x: 0, y, w: 20, h: 20 };
            n
        };
        let mut screen = Node::named("screen");
        screen.laid.visible = true;
        for y in [0, 20, 200] {
            let mut row = Node::named("panel");
            row.laid.visible = true;
            row.children = vec![pictured("@entry", y), pictured("@pad/Menu", y)];
            screen.children.push(row);
        }
        let look = |color| Look { name: "Arch Linux".into(), color: Some(color), ..Default::default() };
        let item = |color| Item { title: "Arch Linux".into(), look: look(color), ..Default::default() };
        let (mut f, mut cache, t) = (Fonts::new(), Cache::default(), Theme::default());
        let mut shown = |colors: [u32; 3]| {
            let items = colors.map(item);
            let paths = [[0], [1], [2]];
            let at: Vec<(&[usize], &Item)> = paths.iter().map(|p| &p[..]).zip(&items).collect();
            let mut out = vec![];
            resolve(&mut f, &mut cache, &t, &screen, sheet, 1.0, &at, &mut out);
            out
        };
        let one = shown([0xff0000, 0xff0000, 0xff0000]);
        assert_eq!(one.iter().map(|o| o.0.clone()).collect::<Vec<_>>(), [[0, 0], [0, 1], [1, 0], [1, 1]]);
        assert!(Rc::ptr_eq(&one[0].1, &one[2].1) && Rc::ptr_eq(&one[1].1, &one[3].1));
        let two = shown([0x00ff00, 0xff0000, 0xff0000]);
        assert!(two[0].1.px != one[0].1.px && Rc::ptr_eq(&two[2].1, &one[2].1));
    }

    #[test]
    fn a_letter_tile_and_a_button() {
        let mut f = Fonts::new();
        let it = Item {
            title: "Arch Linux".into(),
            look: Look { name: "Arch Linux".into(), color: Some(0x1793d1), ..Default::default() },
            ..Default::default()
        };
        let l = letter(&mut f, &it, 64);
        // Its corners are clear, its middle the letter's white, its edge the OS's colour.
        assert_eq!((l.px[0], l.px[32 * 64 + 8] & 0xffffff, l.px[32 * 64 + 8] >> 24), (0, 0x1793d1, 255));
        assert!(l.px.contains(&0xffffffff));
        let mut cache = Cache::default();
        let cross = pad(&mut f, &mut cache, "cross", 30, 0x00ff00).unwrap();
        assert_eq!((cross.w, cross.h), (30, 30));
        assert!(cross.px.iter().all(|&p| p & 0xff00ff == 0));
        // Shapes are drawn from SVG, as in psboot's own hints.
        assert_eq!(cross.px.iter().any(|&p| p >> 24 > 200), cfg!(feature = "svg"));
        let menu = pad(&mut f, &mut cache, "Menu", 30, 0xffffff).unwrap();
        assert!(menu.w > 40 && menu.h == 30);
    }
}
