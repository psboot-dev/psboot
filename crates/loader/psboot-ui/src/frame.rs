//! What a picture screen keeps from frame to frame: where its entries, bar and buttons are ([`Layout`]), and the
//! pictures made for its size ([`Cache`]): the background, icons and a pad's buttons.
use crate::Item;
use crate::gfx::{Area, Canvas, Rect};
use crate::icons::{self, Sprite};
use crate::pad::Profile;
use crate::styled::Style;
use crate::theme::Theme;
use crate::tree::metrics::shape;
use crate::tree::screen::Loaded;
use psboot_core::icon::Look;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

/// Where the entries are: a box for each one on the screen.
#[derive(Default)]
pub(crate) struct Layout {
    pub(crate) cells: Vec<Option<Rect>>,
    /// The bar, to draw again alone ([`crate::render::widgets::bar_again`]).
    pub(crate) bar: Option<BarPlace>,
    /// The entries are a list: Up and Down pick the one before or after.
    list: bool,
    /// A theme tree's countdown, to draw again alone.
    pub(crate) countdown: Option<crate::tree::screen::Countdown>,
    /// A BURG theme's buttons, for a click.
    pub(crate) buttons: Vec<(Rect, crate::tree::keys::Action)>,
    /// A BURG theme's tree as drawn, for the focus to move in.
    pub(crate) drawn: Option<crate::tree::screen::Drawn>,
    /// A native tree's boxes the pointer can be over, and the one it was over when drawn.
    pub(crate) hover: Vec<Rect>,
    pub(crate) hovered: Option<usize>,
    /// A native tree's installer bar, to draw again alone.
    pub(crate) tree_bar: Option<crate::tree::screen::BarDrawn>,
    /// A native tree's arrows on the entries with more to pick from, to turn alone.
    pub(crate) arrows: Vec<crate::tree::screen::Arrow>,
    /// The marks a BURG theme's picture has on such entries.
    pub(crate) marks: Vec<(usize, Rect)>,
}

/// A bar's place: its top, and the picture under it.
pub(crate) struct BarPlace {
    pub(crate) top: f32,
    pub(crate) area: Area,
    pub(crate) under: Vec<u32>,
}

impl Layout {
    /// Entries in a list, in these boxes.
    pub(crate) fn listed(
        cells: Vec<Option<Rect>>,
        bar: Option<BarPlace>,
        countdown: Option<crate::tree::screen::Countdown>,
        buttons: Vec<(Rect, crate::tree::keys::Action)>,
    ) -> Layout {
        Layout { cells, list: true, bar, countdown, buttons, ..Default::default() }
    }

    /// Up and Down go by the boxes' places, as in psboot's own rows.
    pub(crate) fn by_place(&mut self) {
        self.list = false;
    }

    pub(crate) fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.cells.iter().position(|c| c.is_some_and(|c| c.contains(x, y)))
    }

    /// Whether `sel` is in the lowest row, one of several in it.
    pub(crate) fn lowest(&self, sel: usize) -> bool {
        let Some(at) = self.cells.get(sel).copied().flatten() else { return false };
        !self.list && !self.cells.iter().flatten().any(|c| c.y > at.y)
    }

    /// The entry above or below `sel`, by the boxes' places.
    pub(crate) fn step(&self, sel: usize, down: bool) -> usize {
        if self.list {
            return if down { (sel + 1).min(self.cells.len().saturating_sub(1)) } else { sel.saturating_sub(1) };
        }
        let Some(Rect { x, y, .. }) = self.cells.get(sel).copied().flatten() else { return sel };
        let row = |c: &Option<Rect>| c.map(|c| c.y);
        let next = self.cells.iter().filter_map(row).filter(|&cy| if down { cy > y } else { cy < y });
        let Some(ny) = (if down { next.reduce(f32::min) } else { next.reduce(f32::max) }) else {
            return if down { (sel + 1).min(self.cells.len().saturating_sub(1)) } else { sel.saturating_sub(1) };
        };
        (0..self.cells.len())
            .filter(|&i| row(&self.cells[i]) == Some(ny))
            .min_by(|&a, &b| {
                let d = |i: usize| (self.cells[i].unwrap().x - x).abs();
                // Within a pixel is as near: a tree's boxes are rounded to whole pixels.
                match (d(a) - d(b)).abs() <= 1.0 {
                    true => std::cmp::Ordering::Equal,
                    false => d(a).total_cmp(&d(b)),
                }
            })
            .unwrap_or(sel)
    }
}

/// The background and icon pictures made for one size, kept between frames.
#[derive(Default)]
pub(crate) struct Cache {
    /// The pad there is, for its buttons in the hints.
    pub(crate) pad: Option<Profile>,
    pub(crate) bg: Option<Arc<Canvas>>,
    /// The style of the theme's sheet, for its tree; and [`Cache::bg`] with a sheet of a style on it, by its place.
    pub(crate) style: Option<(Arc<Loaded>, Arc<Style>)>,
    pub(crate) sheet: Option<(Arc<Canvas>, Arc<Style>, [u32; 4], Canvas)>,
    /// Each item's icon, by its look, its size and whether it is grey.
    got: Vec<Option<Got>>,
    /// A pad's buttons that are shapes, by name, size and colour.
    pub(crate) buttons: HashMap<(String, usize, u32), Option<Sprite>>,
    /// Caps Lock is on, for a field to say so.
    pub(crate) caps: bool,
    /// Where the hints drawn last are, each by its place among those asked for.
    pub(crate) hints: Vec<(usize, Rect)>,
    /// The mark on what is not to be trusted, and its size.
    warning: Option<(usize, Option<Sprite>)>,
    /// A theme tree's pictures, and its list's scroll for so many entries.
    pub(crate) images: crate::tree::draw::Images,
    pub(crate) scroll: (usize, i32),
    /// A theme tree's popup's scroll, and the node its focus is on when not on an item.
    pub(crate) popup_scroll: (usize, i32),
    pub(crate) focus: Option<Vec<usize>>,
    /// The countdown's whole seconds left, and where the pointer is, for a native tree.
    pub(crate) seconds: Option<u64>,
    pub(crate) pointer: Option<(f32, f32)>,
    /// How far each item's arrow is turned right, of 1.
    pub(crate) turns: Vec<f32>,
}

/// An item's icon, and what it was made for.
struct Got {
    look: Look,
    size: usize,
    off: bool,
    icon: Option<Sprite>,
}

impl Cache {
    /// An empty one for another theme, with the same pad and Caps Lock.
    pub(crate) fn fresh(&mut self) -> Cache {
        Cache { pad: self.pad.take(), caps: self.caps, ..Default::default() }
    }

    pub(crate) fn icon(&mut self, i: usize, it: &Item, t: &Theme, size: usize) -> Option<&Sprite> {
        if self.got.len() <= i {
            self.got.resize_with(i + 1, || None);
        }
        if self.got[i].as_ref().is_none_or(|g| (&g.look, g.size, g.off) != (&it.look, size, it.off)) {
            let mut icon = t.entry_icon(&it.look, t.text).and_then(|b| icons::decode(&b, size));
            if let Some(sp) = icon.as_mut().filter(|_| it.off) {
                icons::grey(sp);
            }
            self.got[i] = Some(Got { look: it.look.clone(), size, off: it.off, icon });
        }
        self.got[i].as_ref().and_then(|g| g.icon.as_ref())
    }

    pub(crate) fn button(&mut self, name: &str, size: usize, color: u32) -> Option<&Sprite> {
        let made = || icons::decode(button_svg(name, color)?.as_bytes(), size);
        self.buttons.entry((name.to_string(), size, color)).or_insert_with(made).as_ref()
    }

    pub(crate) fn warning(&mut self, t: &Theme, size: usize) -> Option<&Sprite> {
        if self.warning.as_ref().is_none_or(|w| w.0 != size) {
            self.warning = Some((size, t.icon(&["warning".into()]).and_then(|b| icons::decode(&b, size))));
        }
        self.warning.as_ref().and_then(|w| w.1.as_ref())
    }

    /// The theme's background on `c`.
    pub(crate) fn background(&mut self, c: &mut Canvas, t: &Theme) {
        if self.bg.as_ref().is_none_or(|b| (b.w, b.h) != (c.w, c.h)) {
            self.bg = Some(background(c.w, c.h, t));
        }
        c.px.copy_from_slice(&self.bg.as_ref().unwrap().px);
    }
}

/// The theme's background at a size. The last one made is kept from screen to screen: at 4K it is most of
/// what a new screen takes to draw.
fn background(w: usize, h: usize, t: &Theme) -> Arc<Canvas> {
    type Of = (usize, usize, u32, u32, u32, Option<u64>);
    static LAST: Mutex<Option<(Of, Arc<Canvas>)>> = Mutex::new(None);
    let image = t.image.as_ref().map(|i| {
        let mut h = DefaultHasher::new();
        i.hash(&mut h);
        h.finish()
    });
    let tree = t.own.as_ref().or(t.builtin.as_ref()).map(|b| {
        let mut h = DefaultHasher::new();
        (&b.themes_root, &b.name, b.root.child("vars").map(|v| &v.props)).hash(&mut h);
        h.finish()
    });
    let image = (image.is_some() || tree.is_some()).then(|| {
        let mut h = DefaultHasher::new();
        (image, tree).hash(&mut h);
        h.finish()
    });
    let of = (w, h, t.top, t.bottom, t.vignette.to_bits(), image);
    let mut last = LAST.lock().unwrap();
    if let Some((_, b)) = last.as_ref().filter(|l| l.0 == of) {
        return b.clone();
    }
    // A theme's own tree paints the background; the built-in tree does unless theme.toml gives a picture.
    let cover = t.own.is_none().then(|| t.image.as_deref().and_then(|i| icons::cover(i, w, h))).flatten();
    let b = match (&t.own, cover, &t.builtin) {
        (Some(l), _, _) | (None, None, Some(l)) => l.background(w, h),
        (None, Some(s), _) => {
            let mut b = Canvas::new(w, h);
            b.sprite(&s, 0, 0);
            b
        }
        (None, None, None) => {
            let mut b = Canvas::new(w, h);
            b.gradient(t.top, t.bottom, t.vignette);
            b
        }
    };
    let b = Arc::new(b);
    *last = Some((of, b.clone()));
    b
}

/// A pad's button that is a shape ([`shape`]) as a picture in `color`.
fn button_svg(name: &str, color: u32) -> Option<String> {
    let shape = shape(name)?;
    let ring = if name == "dpad" { "" } else { r#"<circle cx="16" cy="16" r="14" stroke-width="1.8"/>"# };
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" color="#{color:06x}"><g fill="none" stroke="#{color:06x}">{ring}{shape}</g></svg>"##
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lowest_row_of_tiles() {
        let at = |x: f32, y: f32| Some(Rect { x, y, w: 10.0, h: 10.0 });
        let mut l = Layout { cells: vec![at(0.0, 50.0), at(20.0, 50.0), at(0.0, 80.0), None], ..Default::default() };
        assert_eq!((0..4).map(|i| l.lowest(i)).collect::<Vec<_>>(), [false, false, true, false]);
        l.list = true;
        assert!(!l.lowest(2));
    }

    /// Two systems of one name, each with its own icon, in the same place one after the other.
    #[test]
    fn an_icon_is_kept_for_its_look() {
        let item = |rgb| {
            let png = crate::icons::tests::png_file(8, 8, rgb);
            let look = Look { name: "Fedora Linux".into(), own: true, icon: Some(png.into()), ..Default::default() };
            Item { look, ..Default::default() }
        };
        let (mut cache, t) = (Cache::default(), Theme::default());
        let mut middle = |it: &Item| cache.icon(0, it, &t, 8).map(|s| s.px[4 * 8 + 6]);
        assert_eq!(middle(&item([255, 0, 0])), Some(0xffff0000));
        assert_eq!(middle(&item([0, 0, 255])), Some(0xff0000ff));
    }
}
