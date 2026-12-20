//! What the two painters of a laid tree, pixels (draw.rs) and character cells (text.rs), work out alike: the walk over
//! the tree, a panel's border and nine pieces, and where a ring's ticks go. Each painter only puts things down in its
//! own units.
use super::layout::{Laid, Rect};
use super::node::Node;
use super::value::{Kind, Sheet, int};

/// A painter of a laid tree.
pub(crate) trait Painter {
    /// A box to stay inside: whole pixels, or cells.
    type Clip: Copy;
    /// What a subtree puts back once its children are drawn.
    type Under;

    /// Before `n`'s children: draws `n` itself unless `own` is false; `None` leaves the subtree out.
    fn open(&mut self, n: &Node, path: &[usize], own: bool) -> Option<Self::Under>;

    /// After `n`'s children.
    fn close(&mut self, _under: Self::Under) {}

    /// `n`'s border, the four `strips` outside its frame, in its border colour where it has one.
    fn border(&mut self, n: &Node, strips: [Rect; 4], clip: Self::Clip);

    /// `n`'s picture `key` over `to`.
    fn piece(&mut self, n: &Node, key: &str, to: Rect, clip: Self::Clip);

    /// A panel: its border where there is room for one, then its frame's nine pieces.
    fn panel(&mut self, n: &Node, l: &Laid, clip: Self::Clip) {
        if l.border_rect() != l.frame_rect() {
            self.border(n, border(l), clip);
        }
        for (key, to) in pieces(l) {
            self.piece(n, key, to, clip);
        }
    }
}

/// The tree from `n` (at `path`) in pre-order, each node that is shown inside its ancestors' areas, but the subtrees
/// at `skip`; with `bare`, the screen's own background is left out.
pub(crate) fn walk<P: Painter>(p: &mut P, n: &Node, path: &mut Vec<usize>, skip: &[Vec<usize>], bare: bool) {
    if !n.laid.visible || skip.iter().any(|s| s == path) {
        return;
    }
    let Some(under) = p.open(n, path, !(bare && n.laid.kind == Some(Kind::Screen))) else { return };
    for (i, c) in n.children.iter().enumerate() {
        path.push(i);
        walk(p, c, path, skip, bare);
        path.pop();
    }
    p.close(under);
}

/// The four strips of a panel's border outside its frame: top, bottom, left, right.
pub(crate) fn border(l: &Laid) -> [Rect; 4] {
    let (b, f) = (l.border_rect(), l.frame_rect());
    let strip = |x: i32, y: i32, r: i32, bt: i32| Rect { x, y, w: r.saturating_sub(x), h: bt.saturating_sub(y) };
    [
        strip(b.x, b.y, b.right(), f.y),
        strip(b.x, f.bottom(), b.right(), b.bottom()),
        strip(b.x, f.y, f.x, f.bottom()),
        strip(f.right(), f.y, b.right(), f.bottom()),
    ]
}

/// The nine pieces of a panel's frame, each by the key of its picture, the middle first.
pub(crate) fn pieces(l: &Laid) -> [(&'static str, Rect); 9] {
    let (f, d) = (l.frame_rect(), l.frame);
    let r = |x: i32, y: i32, w: i32, h: i32| Rect { x, y, w: w.max(0), h: h.max(0) };
    let (x0, y0, xr, yb) = (f.x, f.y, f.right().saturating_sub(d.r), f.bottom().saturating_sub(d.b));
    let (xl, yt) = (f.x.saturating_add(d.l), f.y.saturating_add(d.t));
    let (mw, mh) = (xr.saturating_sub(xl), yb.saturating_sub(yt));
    [
        ("background", r(xl, yt, mw, mh)),
        ("top_left", r(x0, y0, d.l, d.t)),
        ("top", r(xl, y0, mw, d.t)),
        ("top_right", r(xr, y0, d.r, d.t)),
        ("left", r(x0, yt, d.l, mh)),
        ("right", r(xr, yt, d.r, mh)),
        ("bottom_left", r(x0, yb, d.l, d.b)),
        ("bottom", r(xl, yb, mw, d.b)),
        ("bottom_right", r(xr, yb, d.r, d.b)),
    ]
}

/// The ticks of a BURG circular progress: how many, from which angle, which way round, and how many show.
pub(crate) struct Ticks {
    count: i64,
    start: f64,
    dir: f64,
    pub shown: i64,
}

impl Ticks {
    /// `n`'s ticks with `part` (0 to 1) of them shown.
    pub(crate) fn of(sheet: &Sheet, n: &Node, part: f32) -> Ticks {
        let count = sheet.get(n, "num_ticks").map_or(24, int).clamp(1, 100);
        let start = sheet.get(n, "start_angle").map_or(0, int).clamp(-3600, 3600) as f64;
        let dir = if sheet.get(n, "clockwise").is_some() { -1.0 } else { 1.0 };
        let shown = (f64::from(part.clamp(0.0, 1.0)) * count as f64).floor() as i64;
        Ticks { count, start, dir, shown }
    }

    /// The middles of the ticks that show, on a circle of radius `r` round (`cx`, `cy`).
    pub(crate) fn spots(&self, cx: f64, cy: f64, r: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
        (0..self.shown).map(move |i| {
            let a = (self.start + self.dir * i as f64 * 360.0 / self.count as f64).to_radians();
            (cx + r * a.cos(), cy - r * a.sin())
        })
    }
}
