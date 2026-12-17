//! psboot's boot menu in a BURG theme: the theme loaded once, its tree with psboot's entries and corner tools as
//! items, drawn with psboot's own extras (warning badges, notes, a bar, a title), and the countdown drawn again
//! alone between the seconds.
use super::draw::{Draw, Pics, pf2_size, px, scale, shown};
use super::keys::{Action, KeyName, bindings};
use super::layout::Env;
use super::menu::{Entry, Menu, choose_class};
use super::pf2::{self, Faces};
use super::theme_files;
use super::tree::{self, Node};
use super::value::{Bitmap, Sheet, color, font, pick};
use crate::bind;
use crate::gfx::{Area, Canvas, Fonts, Rect};
use crate::look::{self, BarPlace, Cache, Layout};
use crate::menu::{BarAt, Item};
use crate::theme::Theme;
use psboot_core::log;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A logged theme string is cut to this many characters.
const LOGGED: usize = 200;
/// The most warnings of a theme logged.
const WARNINGS: usize = 20;
/// The size, in theme pixels, of psboot's icon in an item whose template has no picture of its own for it.
const ICON: &str = "64/1";

/// A theme tree loaded, with what psboot takes from it.
pub struct Loaded {
    pub name: String,
    pub themes_root: PathBuf,
    pub root: Node,
    /// The keys the theme binds to fixed actions.
    pub keys: Vec<(KeyName, Action)>,
    /// Its text colour and its background's colour, for psboot's other screens.
    pub text: Option<u32>,
    pub back: u32,
    /// The PF2 fonts it may name.
    pub faces: Faces,
}

/// `s` cut to [`LOGGED`] characters, for the log.
fn cut(s: &str) -> String {
    match s.char_indices().nth(LOGGED) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

impl Loaded {
    /// Theme `name` of the tree at `themes_root`, read once a process; `None`, logged once, when it has no boot
    /// menu.
    pub fn get(themes_root: &Path, name: &str) -> Option<Arc<Loaded>> {
        type Kept = (PathBuf, String, Option<Arc<Loaded>>);
        static LAST: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = last.iter().find(|k| k.0 == themes_root && k.1 == name) {
            return k.2.clone();
        }
        let l = Loaded::read(themes_root, name).map(Arc::new);
        if last.len() >= 4 {
            last.remove(0);
        }
        last.push((themes_root.to_path_buf(), name.to_string(), l.clone()));
        l
    }

    fn read(themes_root: &Path, name: &str) -> Option<Loaded> {
        let (root, warnings) = tree::load(themes_root, &theme_files(themes_root, name));
        let named = cut(name);
        for w in warnings.iter().take(WARNINGS) {
            log!("theme {named}: {}", cut(w));
        }
        if warnings.len() > WARNINGS {
            log!("theme {named}: {} more warnings", warnings.len() - WARNINGS);
        }
        if let Err(e) = Menu::build(&root, &[]) {
            log!("theme {named}: {e}; psboot's own look instead");
            return None;
        }
        let sheet = Sheet::new(&root);
        let text = text_color(&root, sheet);
        let screen = root.child("screen");
        let back = screen
            .and_then(|s| sheet.get(s, "background"))
            .map(|v| Bitmap::parse(pick(v, false), Some(0), themes_root));
        let back = back.and_then(|b| b.color).unwrap_or(0);
        Some(Loaded {
            name: name.to_string(),
            themes_root: themes_root.to_path_buf(),
            keys: bindings(&root),
            text,
            back,
            root,
            faces: Faces::load(themes_root, name),
        })
    }

    /// The fixed action the theme binds to `key`.
    pub fn key(&self, key: KeyName) -> Option<&Action> {
        self.keys.iter().find(|k| k.0 == key).map(|k| &k.1)
    }

    /// The screen's background at `w`×`h`.
    pub fn background(&self, w: usize, h: usize) -> Canvas {
        match self.root.child("screen") {
            Some(s) => {
                let face = self.faces.find(pf2::DEFAULT);
                super::draw::background(s, Sheet::new(&self.root), &self.themes_root, face, w, h)
            }
            None => Canvas::new(w, h),
        }
    }
}

/// The `text` class's colour, else the colour of the text an item's title goes to.
fn text_color(root: &Node, sheet: Sheet) -> Option<u32> {
    let own = sheet.classes.and_then(|c| c.child("text")).and_then(|t| t.prop("color"));
    if let Some(c) = own.and_then(|v| color(pick(v, false))) {
        return Some(c);
    }
    let mut item = root.child("template_menuitem")?.children.first()?.clone();
    super::value::set_parm(&mut item, "title", "\u{1}");
    let mut stack = vec![&item];
    while let Some(n) = stack.pop() {
        if n.prop("text") == Some("\u{1}") {
            return sheet.get(n, "color").and_then(|v| color(pick(v, false)));
        }
        stack.extend(n.children.iter().rev());
    }
    None
}

/// The countdown's part of the picture: where it is, the pixels under it, and the tree to draw it from.
pub struct Countdown {
    menu: Box<Menu>,
    path: Vec<usize>,
    area: Area,
    under: Vec<u32>,
    s: f32,
}

/// Where the first `image` node below `n` is, from `n`.
fn first_image(n: &Node) -> Option<Vec<usize>> {
    for (i, c) in n.children.iter().enumerate() {
        if c.name == "image" {
            return Some(vec![i]);
        }
        if let Some(mut p) = first_image(c) {
            p.insert(0, i);
            return Some(p);
        }
    }
    None
}

/// The boot menu in the theme `b`; `None` when the theme cannot make one. Like [`look::frame`]: `left` is how much
/// of the countdown is left (none once a key was pressed), `keys` [`bind::MENU`]'s state.
pub(crate) fn frame(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    b: &Loaded,
    title: &str,
    items: &[Item],
    sel: usize,
    left: Option<f32>,
    notes: &[String],
    bar: Option<&BarAt>,
    keys: u8,
) -> Option<Layout> {
    let entries: Vec<Entry> = items
        .iter()
        .map(|it| Entry { title: it.title.clone(), classes: it.look.ids.clone(), command: Action::Choose })
        .collect();
    let mut menu = Menu::build(&b.root, &entries).ok()?;
    let sheet = Sheet::new(&b.root);
    let root = b.themes_root.as_path();
    // The images that show psboot's icon: those of items without a class. One that has no picture of its own gets
    // a size.
    let mut own: Vec<(usize, Vec<usize>)> = vec![];
    for (i, it) in menu.items.iter().enumerate() {
        if it.class.is_some() {
            continue;
        }
        let Some(mut path) = menu.screen.at(&it.path).and_then(first_image) else { continue };
        path.splice(0..0, it.path.iter().copied());
        own.push((i, path));
    }
    for (_, path) in &own {
        let Some(n) = menu.screen.at(path) else { continue };
        let pic = sheet.get(n, "image").map(|v| Bitmap::parse(pick(v, false), None, root));
        let sized = pic.as_ref().and_then(|p| p.path()).and_then(|p| cache.burg.size(p)).is_some();
        let sized = sized || pic.is_some_and(|p| p.fill.is_some());
        let set = |n: &mut Node, k: &str| {
            if sheet.get(n, k).is_none() {
                n.set(k, ICON);
            }
        };
        if !sized && let Some(n) = menu.screen.at_mut(path) {
            set(n, "width");
            set(n, "height");
        }
    }
    let s = scale(c.h);
    let (w, h) = ((c.w as f32 / s) as i32, (c.h as f32 / s) as i32);
    let face = b.faces.find(pf2::DEFAULT);
    if let Some(m) = menu.screen.at_mut(&menu.menu)
        && cache.burg_scroll.0 == items.len()
    {
        m.scroll = cache.burg_scroll.1;
    }
    if left.is_none() {
        menu.hide_timeout();
    }
    menu.select(sel);
    let buttons = {
        let fonts = RefCell::new(&mut *f);
        let images = &cache.burg;
        let text_size = |t: &str, name: &str| {
            let mut f = fonts.borrow_mut();
            if let Some(face) = b.faces.find(name) {
                return pf2_size(face, &mut f, shown(t));
            }
            let font = font(name);
            let (bold, px) = (font.bold, font.px);
            let wide = f.width(bold, px as f32, shown(t)).ceil();
            (wide as u32, f.line(bold, px as f32).1.ceil() as u32)
        };
        let env = Env { sheet, themes_root: root, image_size: &|p| images.size(p), text_size: &text_size };
        menu.layout(&env, w, h);
        menu.buttons(&env)
    };
    cache.burg_scroll = (items.len(), menu.screen.at(&menu.menu).map_or(0, |m| m.scroll));

    cache.background(c, t);
    let timeout = menu.timeout.clone().filter(|_| left.is_some());
    // psboot's icons, where they are drawn, by item.
    let mut icons = vec![];
    for (i, path) in &own {
        let (Some(it), Some(n)) = (items.get(*i), menu.screen.at(path)) else { continue };
        let (outer, clip) = (px(n.laid.outer, s), px(n.laid.clip, s));
        let side = outer.w().min(outer.h()).max(1) as usize;
        if n.laid.visible
            && let Some(sp) = cache.icon(*i, it, t, side)
        {
            let at = (outer.x0 + (outer.w() - sp.w as i64) / 2, outer.y0 + (outer.h() - sp.h as i64) / 2);
            icons.push((path.clone(), at, clip, sp.clone()));
        }
    }
    let skip: Vec<Vec<usize>> = timeout.iter().cloned().chain(icons.iter().map(|i| i.0.clone())).collect();
    let mut d = Draw {
        p: Pics { c: &mut *c, images: &mut cache.burg, s, face },
        f: &mut *f,
        faces: &b.faces,
        sheet,
        themes_root: root,
        done: 1.0 - left.unwrap_or(0.0),
    };
    d.tree(&menu.screen, &mut vec![], &skip, true);
    for (_, at, clip, sp) in &icons {
        d.p.sprite(sp, at.0, at.1, *clip);
    }

    // psboot's own: a warning on an item's corner, the title of a menu to go back from, the notes, a bar.
    let rects = menu.item_rects();
    for (it, (outer, shown)) in items.iter().zip(&rects) {
        if !it.warn || shown.is_empty() {
            continue;
        }
        let (o, clip) = (px(*outer, s), px(*shown, s));
        let mark = ((o.w().min(o.h()) as f32 * 0.25).clamp(16.0 * s, 48.0 * s)) as usize;
        let inset = (4.0 * s) as i64;
        if let Some(sp) = cache.warning(t, mark) {
            let sp = sp.clone();
            Pics { c: &mut *c, images: &mut cache.burg, s, face }.sprite(
                &sp,
                o.x1 - inset - sp.w as i64,
                o.y0 + inset,
                clip,
            );
        }
    }
    let gs = c.scale();
    let (cw, mid) = (c.w as f32, c.w as f32 / 2.0);
    if keys & bind::BACK != 0 && bar.is_none() {
        look::centred(c, f, true, look::TITLE * gs, mid, 90.0 * gs, 44.0 * gs, t.text, title, cw * 0.6, 2);
    }
    for (i, n) in notes.iter().enumerate() {
        let n = f.fit(false, 22.0 * gs, n, cw * 0.45);
        let nw = f.width(false, 22.0 * gs, &n);
        f.text(c, false, 22.0 * gs, cw - 48.0 * gs - nw, (52.0 + 32.0 * i as f32) * gs, t.text, &n);
    }
    let bar: Option<BarPlace> = bar.map(|b| look::bar(c, f, t, Some(title), b, 80.0 * gs));

    // The countdown last, over what is under it, kept to draw it again alone.
    let countdown = match (timeout, left) {
        (Some(path), Some(left)) => menu.screen.at(&path).map(|n| {
            let mut d = Draw {
                p: Pics { c: &mut *c, images: &mut cache.burg, s, face },
                f: &mut *f,
                faces: &b.faces,
                sheet,
                themes_root: root,
                done: 1.0 - left,
            };
            let area = d.area(n).area(d.p.c.w, d.p.c.h);
            let under = d.p.c.grab(area);
            d.tree(n, &mut path.clone(), &[], true);
            (path, area, under)
        }),
        _ => None,
    };
    let cells = rects
        .iter()
        .map(|(_, shown)| {
            let p = px(*shown, s);
            (!p.empty()).then(|| Rect { x: p.x0 as f32, y: p.y0 as f32, w: p.w() as f32, h: p.h() as f32 })
        })
        .collect();
    let countdown = countdown.map(|(path, area, under)| Countdown { menu: Box::new(menu), path, area, under, s });
    let buttons = buttons
        .into_iter()
        .map(|(r, a)| {
            let p = px(r, s);
            (Rect { x: p.x0 as f32, y: p.y0 as f32, w: p.w() as f32, h: p.h() as f32 }, a)
        })
        .collect();
    Some(Layout::listed(cells, bar, countdown, buttons))
}

/// The countdown alone again with `left` of it, over what was under it; where that is.
pub(crate) fn tick(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    cd: &Countdown,
    left: f32,
) -> Option<Area> {
    let b = t.burg.as_ref()?;
    let n = cd.menu.screen.at(&cd.path)?;
    c.restore(cd.area, &cd.under);
    let mut d = Draw {
        p: Pics { c, images: &mut cache.burg, s: cd.s, face: b.faces.find(pf2::DEFAULT) },
        f,
        faces: &b.faces,
        sheet: Sheet::new(&b.root),
        themes_root: &b.themes_root,
        done: 1.0 - left,
    };
    d.tree(n, &mut cd.path.clone(), &[], true);
    Some(cd.area)
}

/// The next of `items` after `from`, cyclic, whose class in the theme is `class`, or that of `from`.
pub(crate) fn next_class(b: &Loaded, items: &[Item], from: usize, class: Option<&str>) -> Option<usize> {
    let classes = b.root.child("class");
    let of = |i: usize| items.get(i).and_then(|it| choose_class(classes, &it.look.ids));
    let want = class.map(String::from).or_else(|| of(from))?;
    let n = items.len();
    (1..=n).map(|k| (from + k) % n).find(|&i| of(i).as_deref() == Some(want.as_str()))
}
