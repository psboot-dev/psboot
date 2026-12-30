//! psboot's boot menu and dialogs in a theme's tree, BURG's or native: the theme loaded once, its tree with psboot's
//! entries and corner tools as items, drawn with psboot's own extras over a BURG theme's (warning badges, notes, a
//! bar, a title), and the countdown drawn again alone between the seconds.
use super::dialog::{Ask, Dialog, LINES_DEFAULT, LINES_MAX, ROWS_MAX, build};
use super::draw::Typed;
use super::draw::{Draw, Images, Pics, Px, on_screen, pf2_size, px};
use super::keys::{Action, KeyName, bindings};
use super::layout::layout_over;
use super::layout::{self, Env};
use super::menu::{Entry, Menu, choose_class, select_path, set_position};
use super::metrics::{self, shown, wrap};
use super::node::{self, Node};
use super::pf2::{self, Faces};
use super::places;
use super::source;
use super::sprites;
use super::theme_files;
use super::value::{Bitmap, Dialect, Kind, NativeFont, Sheet, font, int, native_font, pick};
use crate::bind;
use crate::frame::{BarPlace, Cache, Layout};
use crate::gfx::{Area, Canvas, Fonts, Rect};
use crate::menu::{BarAt, Item, whole};
use crate::osk::Osk;
use crate::render::widgets;
use crate::theme::Theme;
use psboot_rt::log;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// A logged theme string is cut to this many characters.
const LOGGED: usize = 200;
/// The most lines [`said`] logs a process, and the most characters of one.
const SAID_MAX: usize = 32;
const SAID_CHARS: usize = 240;
/// Themes read kept, of each of BURG's, native and the built-in tree alone.
const LOADED_KEPT: usize = 4;
/// The most warnings of a theme logged.
const WARNINGS: usize = 20;
/// The size, in theme pixels, of psboot's icon in an item whose template has no picture of its own for it.
const ICON: &str = "64/1";

// psboot's own extras over a BURG theme, near where psboot's own look has them; sizes in screen pixels at a 1080-line
// screen. The title: its baseline with no strip across the top, its line, and its width of the screen's.
const TITLE_BASE: f32 = 90.0;
const TITLE_LINE: f32 = 44.0;
const TITLE_SHARE: f32 = 0.6;
/// The notes: their size, line, width of the screen's, room on the right, and first baseline.
const NOTE_SIZE: f32 = 22.0;
const NOTE_STEP: f32 = 32.0;
const NOTE_SHARE: f32 = 0.45;
const NOTE_RIGHT: f32 = 48.0;
const NOTE_BASE: f32 = 52.0;
/// The most rows of what a menu is about, with the notes.
const ABOUT_ROWS: usize = 12;
/// The room kept round what the theme draws, and the step a title or the notes move by to find room.
const ROOM: f32 = 8.0;
/// The bar's top.
const BAR_TOP: f32 = 80.0;
/// A warning mark: its share of its item's side, between a least and a most, and its inset from the corner.
const MARK_SHARE: f32 = 0.25;
const MARK_MIN: f32 = 16.0;
const MARK_MAX: f32 = 48.0;
const MARK_INSET: f32 = 4.0;
/// A dialog's text outside its box: size, line, gap to the box, and its width of the screen's, least and most.
const ASIDE_SIZE: f32 = 28.0;
const ASIDE_STEP: f32 = 40.0;
const ASIDE_GAP: f32 = 16.0;
const ASIDE_MIN: f32 = 0.4;
const ASIDE_MAX: f32 = 0.9;
/// Caps Lock's mark: the most of a line it takes, and its room from the field's right.
const CAPS_LINE: f32 = 44.0;
const CAPS_RIGHT: f32 = 8.0;
/// The keyboard: its width, at most this share of the screen's, a key's most, and the room above the foot.
const KEYBOARD_WIDTH: f32 = 900.0;
const KEYBOARD_SHARE: f32 = 0.9;
const KEY_MOST: f32 = 64.0;
const KEYBOARD_GAP: f32 = 56.0;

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
    /// BURG's format, or psboot's native one.
    pub dialect: Dialect,
}

/// `s` cut to [`LOGGED`] characters for the log, a control character (a line's end, an escape) a space.
pub(super) fn cut(s: &str) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    match s.char_indices().nth(LOGGED) {
        Some((i, _)) => format!("{}…", clean(&s[..i])),
        None => clean(s),
    }
}

/// What [`said`] said.
pub(super) static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Says `what` of theme `theme` once a process, cleaned as [`cut`] cleans; at most [`SAID_MAX`] such lines.
pub(super) fn said(theme: &str, what: &str) {
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let line: String = format!("theme {}: {}", cut(theme), cut(what)).chars().take(SAID_CHARS).collect();
    if said.len() < SAID_MAX && !said.contains(&line) {
        log!("{line}");
        said.push(line);
    }
}

/// What `make` gives for `key`, read once a process: the last [`LOADED_KEPT`] keys' answers are kept in `last`.
fn kept<K: PartialEq>(
    last: &Mutex<Vec<(K, Option<Arc<Loaded>>)>>,
    key: K,
    make: impl FnOnce() -> Option<Loaded>,
) -> Option<Arc<Loaded>> {
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = last.iter().find(|k| k.0 == key) {
        return k.1.clone();
    }
    let l = make().map(Arc::new);
    if last.len() >= LOADED_KEPT {
        last.remove(0);
    }
    last.push((key, l.clone()));
    l
}

impl Loaded {
    /// Whether the corner's `n` tools have their own place.
    pub fn holds(&self, n: usize) -> bool {
        self.dialect == Dialect::Native && places::holds(&self.root, n)
    }

    /// Theme `name` of the tree at `themes_root`, read once a process; `None`, logged once, when it has no boot
    /// menu.
    pub fn get(themes_root: &Path, name: &str) -> Option<Arc<Loaded>> {
        type Key = (PathBuf, String);
        static LAST: Mutex<Vec<(Key, Option<Arc<Loaded>>)>> = Mutex::new(Vec::new());
        kept(&LAST, (themes_root.to_path_buf(), name.to_string()), || Loaded::read(themes_root, name))
    }

    /// Native theme `name` of the tree at `themes_root`: the built-in files, then its tree file `tree` (relative
    /// to `themes_root`), with theme.toml's variables `vars`; read once a process, `None`, logged once, when it
    /// has no boot menu.
    pub fn native(themes_root: &Path, name: &str, tree: &Path, vars: &[(String, String)]) -> Option<Arc<Loaded>> {
        type Key = (PathBuf, String, PathBuf, Vec<(String, String)>);
        static LAST: Mutex<Vec<(Key, Option<Arc<Loaded>>)>> = Mutex::new(Vec::new());
        let key = (themes_root.to_path_buf(), name.to_string(), tree.to_path_buf(), vars.to_vec());
        kept(&LAST, key, || {
            let (mut root, mut warnings) = super::native::load(themes_root, Some(tree), vars);
            // What its screen has no place for comes from the built-in tree.
            let (base, _) = super::native::load(themes_root, None, vars);
            warnings.extend(places::graft(&mut root, &base));
            Loaded::made(themes_root, name, root, &warnings, Dialect::Native)
        })
    }

    /// The built-in tree alone with theme.toml's variables `vars`, for theme `name` of the tree at `themes_root`
    /// (empty: psboot's own look); read once a process.
    pub fn builtin(themes_root: &Path, name: &str, vars: &[(String, String)]) -> Option<Arc<Loaded>> {
        type Key = (PathBuf, String, Vec<(String, String)>);
        static LAST: Mutex<Vec<(Key, Option<Arc<Loaded>>)>> = Mutex::new(Vec::new());
        kept(&LAST, (themes_root.to_path_buf(), name.to_string(), vars.to_vec()), || {
            let (root, warnings) = super::native::load(themes_root, None, vars);
            Loaded::made(themes_root, name, root, &warnings, Dialect::Native)
        })
    }

    /// The style sheet of its tree, in its dialect.
    pub fn sheet(&self) -> Sheet<'_> {
        Sheet::of(&self.root, self.dialect)
    }

    fn read(themes_root: &Path, name: &str) -> Option<Loaded> {
        let (root, warnings) = node::load(themes_root, &theme_files(themes_root, name));
        Loaded::made(themes_root, name, root, &warnings, Dialect::Burg)
    }

    fn made(themes_root: &Path, name: &str, root: Node, warnings: &[String], dialect: Dialect) -> Option<Loaded> {
        let named = cut(name);
        for w in warnings.iter().take(WARNINGS) {
            log!("theme {named}: {}", cut(w));
        }
        if warnings.len() > WARNINGS {
            log!("theme {named}: {} more warnings", warnings.len() - WARNINGS);
        }
        let one = Entry { title: String::new(), classes: vec![] };
        let shows = |m: Menu| if m.items.is_empty() { Err("its template_menuitem is empty".into()) } else { Ok(()) };
        if let Err(e) = Menu::build(&root, &[one]).and_then(shows) {
            match dialect {
                Dialect::Burg => log!("theme {named}: {e}; psboot's own look instead"),
                Dialect::Native => log!("theme {named}: {e}; its theme.toml alone instead"),
            }
            return None;
        }
        let sheet = Sheet::of(&root, dialect);
        let text = text_color(&root, sheet);
        let screen = root.child("screen");
        let back = screen.and_then(|s| sheet.get(s, "background")).map(|v| sheet.bitmap(pick(v, false), Some(0)));
        let back = back.and_then(|b| b.color).map_or(0, |c| c.rgb);
        Some(Loaded {
            name: name.to_string(),
            themes_root: themes_root.to_path_buf(),
            keys: bindings(&root),
            text,
            back,
            root,
            faces: Faces::load(themes_root, name),
            dialect,
        })
    }

    /// The fixed action the theme binds to `key`.
    pub fn key(&self, key: KeyName) -> Option<&Action> {
        self.keys.iter().find(|k| k.0 == key).map(|k| &k.1)
    }

    /// The screen's background at `w`×`h`.
    pub fn background(&self, w: usize, h: usize) -> Canvas {
        match self.root.child("screen") {
            Some(s) => super::draw::background(s, self.sheet(), &self.themes_root, Some(&self.faces), w, h),
            None => Canvas::new(w, h),
        }
    }

    /// What draws its tree on `c` at scale `s`, `done` of the countdown gone.
    pub(super) fn draw<'a>(
        &'a self,
        c: &'a mut Canvas,
        f: &'a mut Fonts,
        images: &'a mut Images,
        s: f32,
        done: f32,
    ) -> Draw<'a> {
        images.theme(&self.themes_root, self.dialect == Dialect::Native);
        let p = Pics { c, images, s, faces: Some(&self.faces) };
        Draw { p, f, faces: &self.faces, sheet: self.sheet(), done }
    }
}

/// The pictures of the sources in the tree from `n`, its items `entries`, put where [`Draw`] takes them.
fn resolve_own(
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    b: &Loaded,
    n: &Node,
    s: f32,
    entries: &[(&[usize], &Item)],
) {
    let mut own = std::mem::take(&mut cache.images.own);
    own.clear();
    sprites::resolve(f, cache, t, n, b.sheet(), s, entries, &mut own);
    cache.images.own = own;
}

/// A laid screen of one of psboot's questions in `b`, from `n`, drawn alone over what `c` has, its own background
/// left out: its sources' pictures made, then its tree.
pub(super) fn show(c: &mut Canvas, f: &mut Fonts, cache: &mut Cache, t: &Theme, b: &Loaded, n: &Node, s: f32) {
    resolve_own(f, cache, t, b, n, s, &[]);
    b.draw(c, f, &mut cache.images, s, 0.0).tree(n, &mut vec![], &[], true);
}

/// The `text` class's colour, else the colour of the text an item's title goes to.
fn text_color(root: &Node, sheet: Sheet) -> Option<u32> {
    let own = sheet.classes.and_then(|c| c.child("text")).and_then(|t| t.prop("color"));
    if let Some(c) = own.and_then(|v| sheet.color(pick(v, false))) {
        return Some(c);
    }
    let mut item = root.child("template_menuitem")?.children.first()?.clone();
    super::value::set_parm(&mut item, "title", "\u{1}");
    let mut stack = vec![&item];
    while let Some(n) = stack.pop() {
        if n.prop("text") == Some("\u{1}") {
            return sheet.get(n, "color").and_then(|v| sheet.color(pick(v, false)));
        }
        stack.extend(n.children.iter().rev());
    }
    None
}

/// A part of the picture drawn alone again: where it is, the pixels under it, the tree to draw it from at scale
/// `s`, and the pictures of its sources.
pub struct Patch {
    pub(crate) menu: Rc<Menu>,
    pub(crate) path: Vec<usize>,
    pub(crate) area: Area,
    under: Vec<u32>,
    s: f32,
    own: Vec<(Vec<usize>, Rc<crate::icons::Sprite>)>,
}

/// The countdown's part of the picture.
pub type Countdown = Patch;

/// A native tree's installer bar as drawn, laid out at `size`, and whether it moved.
pub struct BarDrawn {
    patch: Patch,
    size: (i32, i32),
    moving: bool,
}

/// The tree a menu was drawn from, for the focus to move in.
pub struct Drawn {
    pub(crate) menu: Rc<Menu>,
}

/// Where the focus goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// To this item.
    Item(usize),
    /// To this node, from the screen (or the popup).
    Node(Vec<usize>),
}

impl Drawn {
    /// Where `ui_next_anchor` (`forward`) or `ui_prev_anchor` takes the focus from the node at `focus`, else from
    /// the item `sel`; without `anchors`, where `ui_next_node` or `ui_prev_node` does.
    pub(crate) fn step(&self, focus: Option<&[usize]>, sel: usize, forward: bool, anchors: bool) -> Option<Stop> {
        let m = &self.menu;
        let from = match focus {
            Some(p) => p.to_vec(),
            None => m.items.get(sel)?.path.clone(),
        };
        let to = if anchors { m.anchor_step(&from, forward)? } else { m.node_step(&from, forward)? };
        Some(match m.items.iter().position(|it| it.path == to) {
            Some(i) => Stop::Item(i),
            None => Stop::Node(to),
        })
    }

    /// The fixed action of the node at `at`, from its `command`.
    pub(crate) fn action(&self, b: &Loaded, at: &[usize]) -> Option<Action> {
        let n = self.menu.screen.at(at)?;
        b.sheet().get(n, "command").and_then(super::keys::action)
    }
}

/// Where the first `image` node below `n` is, from `n`; in a `native` tree not the warning mark's `__warn__`.
fn first_image(n: &Node, native: bool) -> Option<Vec<usize>> {
    for (i, c) in n.children.iter().enumerate() {
        if c.name == "image" && !(native && c.prop("id") == Some("__warn__")) {
            return Some(vec![i]);
        }
        if let Some(mut p) = first_image(c, native) {
            p.insert(0, i);
            return Some(p);
        }
    }
    None
}

/// A picture of a theme's screen as drawn last, for what comes up over it.
#[derive(Clone)]
struct Under {
    theme: (PathBuf, String),
    size: (usize, usize),
    px: Rc<Vec<u32>>,
    /// The picked item's box in theme pixels, and its parent's own `popup` and `direction`.
    at: Option<(layout::Rect, Option<String>, Option<String>)>,
    /// Where the theme drew something, in screen pixels.
    taken: Rc<Vec<Px>>,
}

/// The pictures `UNDER` keeps: the boot menu as drawn last, for a submenu to pop up over it; the last menu or
/// popup, for a dialog.
struct Unders {
    menu: Option<Under>,
    last: Option<Under>,
}

#[derive(Clone, Copy)]
enum Slot {
    Menu,
    Last,
}

impl Unders {
    fn slot(&mut self, s: Slot) -> &mut Option<Under> {
        match s {
            Slot::Menu => &mut self.menu,
            Slot::Last => &mut self.last,
        }
    }
}

thread_local! {
    /// Kept past a menu's screen and its `Cache`: the entry editor after `e` opens the screen anew.
    static UNDER: RefCell<Unders> = const { RefCell::new(Unders { menu: None, last: None }) };
}

/// What `UNDER` keeps in `slot` for theme `b` at the size of `c`.
fn under(slot: Slot, b: &Loaded, c: &Canvas) -> Option<Under> {
    let u = UNDER.with(|u| u.borrow_mut().slot(slot).clone())?;
    (u.theme.0 == b.themes_root && u.theme.1 == b.name && u.size == (c.w, c.h)).then_some(u)
}

/// `px` copied into the room of the picture `UNDER` keeps last (and of the boot menu's with `both`), when nothing
/// else holds it: at 4K a new one is most of what keeping it takes.
fn kept_px(px: &[u32], both: bool) -> Vec<u32> {
    let old = UNDER.with(|u| {
        let mut u = u.borrow_mut();
        [if both { u.menu.take() } else { None }, u.last.take()]
    });
    let room = old.into_iter().flatten().find_map(|o| Rc::try_unwrap(o.px).ok()).filter(|v| v.len() == px.len());
    match room {
        Some(mut v) => {
            v.copy_from_slice(px);
            v
        }
        None => px.to_vec(),
    }
}

/// The layout's surroundings for theme `b`: its style sheet, its pictures' and texts' sizes.
pub(super) fn with_env<R>(f: &mut Fonts, images: &mut Images, b: &Loaded, go: impl FnOnce(&Env) -> R) -> R {
    images.theme(&b.themes_root, b.dialect == Dialect::Native);
    let images = &*images;
    let fonts = RefCell::new(f);
    let text_size = |t: &str, name: &str| {
        let mut f = fonts.borrow_mut();
        if let Some(face) = b.faces.find(name) {
            return pf2_size(face, &mut f, shown(t));
        }
        if b.dialect == Dialect::Native {
            let font = native_font(name);
            let wide = f.width(font.bold, font.px, shown(t)).ceil();
            return (wide as u32, f.line(font.bold, font.px).1.ceil() as u32);
        }
        let font = font(name);
        let (bold, px) = (font.bold, font.px);
        let wide = f.width(bold, px as f32, shown(t)).ceil();
        (wide as u32, f.line(bold, px as f32).1.ceil() as u32)
    };
    let env = Env { sheet: b.sheet(), image_size: &|n| images.named(n), text_size: &text_size };
    go(&env)
}

/// The screen with no items, laid out at the size of `c`.
fn bare_screen(f: &mut Fonts, cache: &mut Cache, b: &Loaded, c: &Canvas) -> Option<Menu> {
    let mut m = Menu::build(&b.root, &[]).ok()?;
    m.hide_timeout();
    let s = b.sheet().scale(c.w, c.h);
    with_env(f, &mut cache.images, b, |env| m.layout(env, (c.w as f32 / s) as i32, (c.h as f32 / s) as i32));
    Some(m)
}

/// What a popup or a dialog is drawn over: the picture `UNDER` keeps in `slot`, else the theme's screen with no
/// items.
fn draw_under(c: &mut Canvas, f: &mut Fonts, cache: &mut Cache, t: &Theme, b: &Loaded, slot: Slot, screen: &Menu) {
    if let Some(u) = under(slot, b, c) {
        c.px.copy_from_slice(&u.px);
        return;
    }
    cache.background(c, t);
    show(c, f, cache, t, b, &screen.screen, b.sheet().scale(c.w, c.h));
}

/// Adds to `out` the boxes, in screen pixels at scale `s`, where the laid tree from `n` draws something: its texts,
/// pictures, progress bars, and panels with a background, border or frame.
fn taken(n: &Node, sheet: Sheet, s: f32, out: &mut Vec<Px>) {
    let l = &n.laid;
    if !l.visible {
        return;
    }
    let draws = match l.kind {
        Some(Kind::Text) => !sheet.text(n).trim().is_empty(),
        Some(Kind::Image | Kind::Progressbar | Kind::CircularProgress) => true,
        Some(Kind::Panel) => {
            sheet.get(n, "background").is_some() || l.frame != Default::default() || l.border != Default::default()
        }
        _ => false,
    };
    let at = px(l.outer.intersect(l.clip), s);
    if draws && !at.empty() {
        out.push(at);
    }
    for c in &n.children {
        taken(c, sheet, s, out);
    }
}

/// The top nearest to `want` of a box `w`×`h` at `x`, in steps of `step` down and up, that meets none of `taken`
/// and lies between 0 and `bottom`.
fn free_top(taken: &[Px], x: i64, w: i64, h: i64, want: i64, step: i64, bottom: i64) -> Option<i64> {
    let fits = |y: i64| {
        let b = Px { x0: x, y0: y, x1: x + w, y1: y + h };
        y >= 0 && y + h <= bottom && taken.iter().all(|t| t.and(b).empty())
    };
    let step = step.max(1);
    (0..=bottom / step).flat_map(|k| [want + k * step, want - k * step]).find(|&y| fits(y))
}

/// [`free_top`] with [`ROOM`] round what is taken.
fn room(c: &Canvas, busy: &[Px], x: i64, w: i64, h: i64, want: i64) -> Option<i64> {
    let step = (ROOM * c.scale()) as i64;
    let grow = |p: &Px| Px { x0: p.x0 - step, y0: p.y0 - step, x1: p.x1 + step, y1: p.y1 + step };
    free_top(&busy.iter().map(grow).collect::<Vec<_>>(), x, w, h, want, step, c.h as i64)
}

/// The baseline of a title over a theme's laid `screen`: under the lowest of the strips across its top, else where
/// psboot's own look has it.
fn heading(screen: &Node, s: f32, gs: f32) -> f32 {
    let inner = screen.laid.inner;
    let top = |n: &&Node| n.laid.visible && n.laid.outer.y <= inner.y && n.laid.outer.w.saturating_mul(2) >= inner.w;
    let low = screen.children.iter().filter(top).map(|n| n.laid.outer.bottom()).max();
    low.map_or(TITLE_BASE * gs, |b| (b as f32 * s + TITLE_LINE * gs).max(TITLE_BASE * gs))
}

/// The images of `menu` that show psboot's icon, by item: those without a class. One that has no picture
/// of its own gets a size.
fn own_icons(menu: &mut Menu, b: &Loaded, cache: &mut Cache) -> Vec<(usize, Vec<usize>)> {
    let (sheet, native) = (b.sheet(), b.dialect == Dialect::Native);
    let mut own: Vec<(usize, Vec<usize>)> = vec![];
    for (i, it) in menu.items.iter().enumerate() {
        if it.class.is_some() {
            continue;
        }
        let Some(mut path) = menu.screen.at(&it.path).and_then(|n| first_image(n, native)) else { continue };
        path.splice(0..0, it.path.iter().copied());
        own.push((i, path));
    }
    own.retain(|(_, p)| menu.screen.at(p).is_none_or(|n| source::of(&sheet, n).is_none()));
    for (_, path) in &own {
        let Some(n) = menu.screen.at(path) else { continue };
        let pic = sheet.get(n, "image").map(|v| Bitmap::parse(pick(v, false), None));
        let sized = pic.as_ref().and_then(|p| cache.images.named(p.file.as_deref()?)).is_some();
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
    own
}

/// Keeps the picture on `c` for what comes up over it, where `drawn` is what the theme drew: a theme's own tree with
/// a submenu or a dialog only. Kept without psboot's title, which is at `titled` over what is given with it: a
/// dialog has its own there.
#[allow(clippy::too_many_arguments)]
fn keep_under(
    c: &mut Canvas,
    t: &Theme,
    b: &Loaded,
    menu: &Menu,
    sel: usize,
    keys: u8,
    drawn: Vec<Px>,
    titled: Option<(Area, Vec<u32>)>,
) {
    let at = menu.items.get(sel).and_then(|it| {
        let (_, up) = it.path.split_last()?;
        let parent = menu.screen.at(up)?;
        let raw = |k: &str| parent.prop(k).map(String::from);
        Some((menu.screen.at(&it.path)?.laid.outer, raw("popup"), raw("direction")))
    });
    // A native tree's typed line and passphrase are drawn over the background only (tree::prompt).
    let typed = |n: &Node| b.dialect == Dialect::Native && matches!(n.name.as_str(), "dialog_line" | "dialog_password");
    let over = |n: &Node| n.name == "template_submenu" || (n.name.starts_with("dialog_") && !typed(n));
    if t.own.is_some() && b.root.children.iter().any(over) {
        let titled = titled.map(|(area, under)| {
            let with = c.grab(area);
            c.restore(area, &under);
            (area, with)
        });
        let kept = Under {
            theme: (b.themes_root.clone(), b.name.clone()),
            size: (c.w, c.h),
            px: Rc::new(kept_px(&c.px, keys & bind::BACK == 0)),
            at,
            taken: Rc::new(drawn),
        };
        UNDER.with(|u| {
            let mut u = u.borrow_mut();
            if keys & bind::BACK == 0 {
                u.menu = Some(kept.clone());
            }
            u.last = Some(kept);
        });
        if let Some((area, with)) = titled {
            c.restore(area, &with);
        }
    }
}

/// psboot's marks on the corners of a BURG theme's `items`, in the boxes `rects`: of a warning, and of more to pick
/// from, a chevron down with `down`. Where the latter are.
fn corners(
    c: &mut Canvas,
    cache: &mut Cache,
    t: &Theme,
    items: &[Item],
    rects: &[(layout::Rect, layout::Rect)],
    s: f32,
    down: bool,
) -> Vec<(usize, Rect)> {
    let mut more = vec![];
    for (i, (it, (outer, shown))) in items.iter().zip(rects).enumerate() {
        if shown.is_empty() {
            continue;
        }
        let (o, clip) = (px(*outer, s), px(*shown, s));
        let mark = ((o.w().min(o.h()) as f32 * MARK_SHARE).clamp(MARK_MIN * s, MARK_MAX * s)) as usize;
        let inset = (MARK_INSET * s) as i64;
        let mut x = o.x1 - inset;
        let warning = cache.warning(t, mark).filter(|_| it.warn).cloned();
        let versions = it.more.then(|| sprites::versions(mark, t.text, down));
        for (sp, is_more) in [(warning, false), (versions, true)] {
            let Some(sp) = sp else { continue };
            x -= sp.w as i64;
            let y = o.y0 + inset;
            Pics { c: &mut *c, images: &mut cache.images, s, faces: None }.sprite(&sp, x, y, clip);
            let at = Px { x0: x, y0: y, x1: x + sp.w as i64, y1: y + sp.h as i64 }.and(clip);
            if is_more && !at.empty() {
                more.push((i, Rect::from(at)));
            }
        }
    }
    more
}

/// psboot's title (with the baseline it is best at) and notes over a BURG theme's picture, where the theme leaves
/// room, as near as can be to where psboot's own look has them: a title with no room is left out, notes with none stay
/// in their corner. `busy` is where the theme draws; what is drawn is added. Where the title is, and the picture
/// without it there.
fn beside(
    c: &mut Canvas,
    f: &mut Fonts,
    t: &Theme,
    title: Option<(&str, f32)>,
    notes: &[String],
    busy: &mut Vec<Px>,
) -> Option<(Area, Vec<u32>)> {
    let gs = c.scale();
    let (cw, mid) = (c.w as f32, c.w as f32 / 2.0);
    let mut titled = None;
    if let Some((title, y)) = title {
        let (size, line) = (metrics::TITLE * gs, TITLE_LINE * gs);
        let rows = widgets::words(f, true, size, title, cw * TITLE_SHARE, 2);
        let tw = rows.iter().map(|r| f.width(true, size, r)).fold(0.0f32, f32::max).ceil() as i64;
        let (ascent, height) = f.line(true, size);
        let th = (height + line * rows.len().saturating_sub(1) as f32).ceil() as i64;
        let x = (mid - tw as f32 / 2.0) as i64;
        if let Some(top) = room(c, busy, x, tw, th, (y - ascent) as i64) {
            let font = NativeFont { bold: true, px: metrics::TITLE };
            let (y, color) = (top as f32 + ascent, widgets::solid(t.text));
            let (at, pad) = (Px { x0: x, y0: top, x1: x + tw, y1: top + th }, (ROOM * gs) as i64);
            let area = Px { x0: at.x0 - pad, y0: at.y0 - pad, x1: at.x1 + pad, y1: at.y1 + pad }.area(c.w, c.h);
            titled = Some((area, c.grab(area)));
            widgets::centred(c, f, font, gs, mid, y, line, color, title, cw * TITLE_SHARE, 2);
            busy.push(at);
        }
    }
    let size = NOTE_SIZE * gs;
    let (ascent, height) = f.line(false, size);
    if notes.is_empty() {
        return titled;
    }
    let mut fitted = vec![];
    for n in notes {
        let n = f.fit(false, size, n, cw * NOTE_SHARE);
        let nw = f.width(false, size, &n);
        fitted.push((n, nw));
    }
    let widest = fitted.iter().map(|n| n.1).fold(0.0f32, f32::max).ceil() as i64;
    let bh = (height + NOTE_STEP * gs * (notes.len() - 1) as f32).ceil() as i64;
    let right = cw - NOTE_RIGHT * gs;
    let want = (NOTE_BASE * gs - ascent) as i64;
    let x = right as i64 - widest;
    let top = room(c, busy, x, widest, bh, want).unwrap_or(want);
    for (i, (n, nw)) in fitted.iter().enumerate() {
        f.text(c, false, size, right - nw, top as f32 + ascent + NOTE_STEP * gs * i as f32, t.text, n);
    }
    busy.push(Px { x0: x, y0: top, x1: x + widest, y1: top + bh });
    titled
}

/// The line `foot` low on a BURG theme's picture, where `busy` leaves it room.
fn draw_foot(c: &mut Canvas, f: &mut Fonts, t: &Theme, foot: &str, busy: &[Px]) {
    if foot.is_empty() {
        return;
    }
    let size = NOTE_SIZE * c.scale();
    let foot = f.fit(false, size, foot, c.w as f32 * TITLE_SHARE);
    let (ascent, height) = f.line(false, size);
    let (w, h) = (f.width(false, size, &foot).ceil() as i64, height.ceil() as i64);
    let x = (c.w as i64 - w) / 2;
    if let Some(top) = room(c, busy, x, w, h, c.h as i64 - h - (NOTE_BASE * c.scale()) as i64) {
        f.text(c, false, size, x as f32, top as f32 + ascent, t.text, &foot);
    }
}

/// What a BURG theme shows of `it`, whose items have one text: in a list the one in use marked, and its row's end.
pub(super) fn one_text(it: &Item, keys: u8) -> String {
    if keys & bind::LIST == 0 {
        return it.title.clone();
    }
    let end = it.end();
    [if it.on { "* " } else { "" }, &it.title, if end.is_empty() { "" } else { "  " }, &end].concat()
}

/// The line psboot has under a BURG theme's menu for the item `picked`: what its template may cut or has no place
/// for, and the key `more` where there are versions to pick from.
pub(super) fn foot(picked: Option<&Item>, keys: u8, more: &str) -> String {
    let Some(it) = picked else { return String::new() };
    let said = match keys & bind::LIST {
        0 if !it.more => [String::new(), String::new()],
        0 => [it.said().to_string(), String::new()],
        _ => [it.end(), it.root.replace('\n', " ")],
    };
    let versions = if it.more { format!("{more}: versions") } else { String::new() };
    let parts: Vec<String> = said.into_iter().chain([versions]).filter(|s| !s.is_empty()).collect();
    parts.join(" · ")
}

/// The boot menu in the theme `b`; `None` when the theme cannot make one. Like [`crate::out::screens::frame`]:
/// `left` is how much of the countdown is left (none once a key was pressed), `keys` [`bind::MENU`]'s state. A menu
/// to go back from is the theme's popup over the boot menu when it has `template_submenu` and `template_subitem`.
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
    let native = b.dialect == Dialect::Native;
    let mut steps = cache.steps.clone();
    let part = |name: &str| b.root.child(name).filter(|l| native && Menu::build_in(&b.root, l, &[]).is_ok());
    let stepped = steps.as_mut().and_then(|s| {
        let rows = part("steps")?;
        // Without tiles in the theme they are rows.
        let tiles = s.tiles.then(|| places::tiled(rows)).flatten();
        s.tiles = tiles.is_some();
        Some(tiles.unwrap_or_else(|| rows.clone()))
    });
    // Without them the title and the names say what they show.
    let apart = steps.as_ref().filter(|_| stepped.is_none()).map(|s| (s.titled(title), whole(items)));
    let (title, items) = apart.as_ref().map_or((title, items), |(t, i)| (t.as_str(), &i[..]));
    let entries: Vec<Entry> = items
        .iter()
        .map(|it| Entry {
            title: if native { it.title.clone() } else { one_text(it, keys) },
            classes: it.look.ids.clone(),
        })
        .collect();
    // A `list` that cannot hold a menu, which `-list { }` makes it, is none.
    let list = stepped.as_ref().or_else(|| part("list").filter(|_| keys & bind::LIST != 0));
    let back = keys & bind::BACK != 0 && bar.is_none();
    // A native popup has no place for what the menu is about.
    let popup = if back && stepped.is_none() && !(native && !cache.about.is_empty()) {
        Menu::popup(&b.root, &entries).ok()
    } else {
        None
    };
    // In a native tree the corner tools, the last items, may have their own place.
    let tools = items.iter().position(|it| it.tool).filter(|&n| native && items[n..].iter().all(|it| it.tool));
    let (mut menu, base) = match popup {
        Some(p) => (p, Some(bare_screen(f, cache, b, c)?)),
        None => (
            places::build(&b.root, list.unwrap_or(&b.root), &entries, tools).map_err(|e| said(&b.name, &e)).ok()?,
            None,
        ),
    };
    let sheet = b.sheet();
    cache.images.theme(&b.themes_root, native);
    // What the menu is about goes with the notes where the theme has no place for it.
    let about = cache.about.clone();
    let placed = native && places::binds(&menu.screen, sheet, "menu.about");
    let apart = if placed { "" } else { &about };
    let most = if native { places::NOTES_MAX.saturating_sub(notes.len()).max(1) } else { ABOUT_ROWS };
    let apart = widgets::words(f, false, NOTE_SIZE * c.scale(), apart, c.w as f32 * NOTE_SHARE, most);
    // The line of a menu that ends too.
    let leaving = cache.leaving.clone();
    let (line, noted) = match native && places::binds(&menu.screen, sheet, "countdown.text") {
        true => (leaving.as_deref(), None),
        false => (None, leaving.clone()),
    };
    let notes: Vec<String> = notes.iter().cloned().chain(apart).chain(noted).collect();
    let notes = &notes[..];
    let hints = match native {
        true => {
            // No key does anything any more in one that ends.
            let asked = match leaving {
                Some(_) => vec![],
                None => bind::MENU.hints(bind::on_item(keys, items.get(sel))),
            };
            let pad = cache.pad.as_ref();
            let said: Vec<usize> = items.iter().map(|it| widgets::said(f, c.scale(), c.w as f32, it).len()).collect();
            let rows = said.get(sel).is_some_and(|&n| n > 0);
            let now = places::Now {
                title,
                about: &about,
                items,
                sel,
                seconds: cache.seconds,
                counting: left.is_some(),
                leaving: line,
                notes,
                bar,
                back,
                hints: super::ask::lines(&asked, pad),
                pad: pad.is_some(),
                rows,
                rows_most: said.into_iter().max().unwrap_or(0),
                list: list.is_some(),
                steps: steps.as_ref().filter(|_| stepped.is_some()),
            };
            places::fill(&mut menu, &b.root, sheet, &now, &cut(&b.name))
        }
        false => vec![],
    };
    let own = own_icons(&mut menu, b, cache);
    let s = b.sheet().scale(c.w, c.h);
    let (w, h) = ((c.w as f32 / s) as i32, (c.h as f32 / s) as i32);
    let scroll = if base.is_some() { cache.popup_scroll } else { cache.scroll };
    if let Some(m) = menu.screen.at_mut(&menu.menu)
        && scroll.0 == items.len()
    {
        m.scroll = scroll.1;
    }
    // The line of a menu that ends may stand there; a ring does not come back for it.
    let says = line.is_some()
        && (menu.timeout.as_ref().and_then(|p| menu.screen.at(p)))
            .is_some_and(|n| places::binds(n, sheet, "countdown.text"));
    if left.is_none() && !says {
        menu.hide_timeout();
    }
    menu.select(sel);
    let focus = cache.focus.clone().filter(|p| base.is_none() && !p.is_empty() && menu.screen.at(p).is_some());
    if let Some(p) = &focus {
        menu.select_node(p);
        if native {
            places::focus(&mut menu, p);
        }
    }
    let kept_under = base.as_ref().and(under(Slot::Menu, b, c));
    let opened = kept_under.as_ref().and_then(|u| u.at.clone());
    let lay = |menu: &mut Menu, f: &mut Fonts, images: &mut Images| {
        with_env(f, images, b, |env| {
            match &base {
                Some(base) => {
                    let keys = [
                        "attach_left",
                        "attach_right",
                        "attach_top",
                        "attach_bottom",
                        "attach_hcenter",
                        "attach_vcenter",
                    ];
                    match &opened {
                        Some((at, pos, dir)) => {
                            set_position(&mut menu.screen, *at, pos.as_deref(), dir.as_deref(), (w, h));
                        }
                        // No boot menu under it: in the middle, unless the theme places it.
                        None if keys.iter().all(|k| env.sheet.get(&menu.screen, k).is_none()) => {
                            menu.screen.set("attach_hcenter", "0");
                            menu.screen.set("attach_vcenter", "0");
                        }
                        None => {}
                    }
                    menu.layout_over(&base.screen, env);
                }
                None => menu.layout(env, w, h),
            }
            if list.is_some() {
                places::thumb(menu);
            }
            menu.buttons(env)
        })
    };
    let mut buttons = lay(&mut menu, f, &mut cache.images);
    // In a native tree what the pointer is over is in its hover state, laid out again with it.
    let (mut spots, mut hovered) = (vec![], None);
    if native {
        let at = cache.pointer.map(|(x, y)| ((x / s) as i32, (y / s) as i32));
        spots = places::spots(&menu, &sheet, &hints);
        hovered = at.and_then(|(x, y)| spots.iter().position(|(_, r)| r.contains(x, y)));
        if let Some(i) = hovered {
            places::hover(&mut menu, &spots[i].0);
            buttons = lay(&mut menu, f, &mut cache.images);
            spots = places::spots(&menu, &sheet, &hints);
        }
    }
    let scroll = (items.len(), menu.screen.at(&menu.menu).map_or(0, |m| m.scroll));
    match base {
        Some(_) => cache.popup_scroll = scroll,
        None => cache.scroll = scroll,
    }

    match &base {
        Some(base) => draw_under(c, f, cache, t, b, Slot::Menu, base),
        None => cache.background(c, t),
    }
    let timeout = menu.timeout.clone().filter(|_| left.is_some());
    // A native tree's installer bar, drawn last but the countdown and kept to draw it again alone.
    let bar_at = (menu.screen.find_id("__bar__"))
        .filter(|p| native && bar.is_some() && menu.screen.at(p).is_some_and(|n| n.laid.visible));
    let moving = bar.is_some_and(|b| b.bar.part.is_none());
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
    // The mark of an entry with versions: Down opens them only where the entries are one row of tiles.
    let rects = menu.item_rects();
    let tiles: Vec<Rect> =
        rects.iter().take(items.iter().take_while(|i| !i.tool).count()).map(|r| Rect::from(px(r.0, s))).collect();
    let grid = menu.screen.at(&menu.menu).is_some_and(|m| layout::is_grid(&sheet, m));
    let down = grid && crate::frame::one_row(&tiles);
    let mut marks = vec![];
    for (i, placed) in menu.items.iter().enumerate().filter(|_| native) {
        let Some(item) = menu.screen.at(&placed.path) else { continue };
        let Some(below) = item.find_id("__more__") else { continue };
        let Some(n) = item.at(&below).filter(|n| n.laid.visible) else { continue };
        let (outer, clip) = (px(n.laid.outer, s), px(n.laid.clip, s));
        let side = outer.w().min(outer.h()).max(1);
        let tint = sheet.get_state(n, "tint").and_then(|v| sheet.color(v)).unwrap_or(t.text);
        let at = (outer.x0 + (outer.w() - side) / 2, outer.y0 + (outer.h() - side) / 2);
        icons.push(([&placed.path[..], &below].concat(), at, clip, sprites::versions(side as usize, tint, down)));
        marks.push((i, Rect::from(outer.and(clip))));
    }
    // The arrows of an entry with picks.
    let mut turns = vec![];
    for (i, placed) in menu.items.iter().enumerate().filter(|(i, _)| native && !items[*i].picks.is_empty()) {
        let Some(item) = menu.screen.at(&placed.path) else { continue };
        for (id, forward) in [("__less__", false), ("__next__", true)] {
            let Some(r) = item.find_id(id).and_then(|p| on_screen(&item.at(&p)?.laid, s)) else { continue };
            turns.push((i, forward, r));
        }
    }
    let skip: Vec<Vec<usize>> = timeout.iter().chain(&bar_at).chain(icons.iter().map(|i| &i.0)).cloned().collect();
    let entries: Vec<(&[usize], &Item)> = menu.items.iter().zip(items).map(|(m, it)| (&m.path[..], it)).collect();
    resolve_own(f, cache, t, b, &menu.screen, s, &entries);
    let done = 1.0 - left.unwrap_or(0.0);
    let mut d = b.draw(c, f, &mut cache.images, s, done);
    d.tree(&menu.screen, &mut vec![], &skip, true);
    for (_, at, clip, sp) in &icons {
        d.p.sprite(sp, at.0, at.1, *clip);
    }

    // psboot's own over a BURG theme's: marks on its items' corners, the title of a menu to go back from, the notes.
    if !native {
        marks = corners(c, cache, t, items, &rects, s, down);
    }
    // A native tree's hints' boxes, for a click.
    if native {
        cache.hints = hints.iter().filter_map(|(i, p)| Some((*i, on_screen(&menu.screen.at(p)?.laid, s)?))).collect();
    }
    // Where the theme draws: what it drew under a popup, and this tree.
    let mut busy: Vec<Px> = match (&base, &kept_under) {
        (Some(_), Some(u)) => u.taken.to_vec(),
        (Some(base), None) => {
            let mut v = vec![];
            taken(&base.screen, sheet, s, &mut v);
            v
        }
        (None, _) => vec![],
    };
    taken(&menu.screen, sheet, s, &mut busy);
    busy.extend(rects.iter().map(|r| px(r.1, s)).filter(|p| !p.empty()));
    let drawn_by_theme = busy.clone();
    let mut titled = None;
    if !native {
        let title = back.then(|| (title, heading(base.as_ref().map_or(&menu.screen, |m| &m.screen), s, c.scale())));
        titled = beside(c, f, t, title, notes, &mut busy);
    }
    // A part of the tree drawn alone, over what is under it.
    let alone = |c: &mut Canvas, f: &mut Fonts, cache: &mut Cache, path: Vec<usize>| {
        let n = menu.screen.at(&path)?;
        let mut d = b.draw(c, f, &mut cache.images, s, done);
        let area = d.area(n).area(d.p.c.w, d.p.c.h);
        let under = d.p.c.grab(area);
        d.tree(n, &mut path.clone(), &[], true);
        Some((path, area, under, d.p.images.own.clone()))
    };
    let bar_drawn = bar_at.and_then(|path| alone(c, f, cache, path));

    let cells = rects
        .iter()
        .map(|(_, shown)| {
            let p = px(*shown, s);
            (!p.empty()).then(|| Rect::from(p))
        })
        .collect();
    // Before the countdown is drawn, which stops when what comes up over it does.
    keep_under(c, t, b, &menu, sel, keys, drawn_by_theme, titled);
    // After that too: a dialog has its title where psboot's bar has the menu's.
    let bar: Option<BarPlace> =
        bar.filter(|_| !native).map(|b| widgets::bar(c, f, t, Some(title), b, BAR_TOP * c.scale()));

    // What the picked item says goes with it: no part of the picture kept.
    if !native {
        let more = bind::name(cache.pad.as_ref(), bind::MENU.on(crate::input::Key::More));
        let foot = foot(items.get(sel), keys, if more.is_empty() { "M" } else { more });
        draw_foot(c, f, t, &foot, &busy);
    }

    // The countdown last, over what is under it, kept to draw it again alone.
    let countdown = timeout.and_then(|path| alone(c, f, cache, path));
    let menu = Rc::new(menu);
    let patch = |(path, area, under, own)| Patch { menu: menu.clone(), path, area, under, s, own };
    let countdown = countdown.map(patch);
    let bar_drawn = bar_drawn.map(|p| BarDrawn { patch: patch(p), size: (w, h), moving });
    let buttons = buttons.into_iter().map(|(r, a)| (Rect::from(px(r, s)), a)).collect();
    let boxes = rects.iter().map(|(outer, _)| Rect::from(px(*outer, s))).collect();
    let mut l = Layout::listed(cells, boxes, bar, countdown, buttons);
    if grid {
        l.by_place();
    }
    l.drawn = Some(Drawn { menu });
    l.hover = spots.iter().map(|(_, r)| Rect::from(px(*r, s))).collect();
    l.hovered = hovered;
    l.tree_bar = bar_drawn;
    l.marks = marks;
    l.turns = turns;
    Some(l)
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
    let b = t.menu_tree()?;
    let n = cd.menu.screen.at(&cd.path)?;
    c.restore(cd.area, &cd.under);
    cache.images.own.clone_from(&cd.own);
    let mut d = b.draw(c, f, &mut cache.images, cd.s, 1.0 - left);
    d.tree(n, &mut cd.path.clone(), &[], true);
    Some(cd.area)
}

/// A native tree's installer bar alone again for `bar`, over what was under it, laid out again for what it says
/// now; `None` when its place or what is shown of it changed, for a whole frame instead.
pub(crate) fn bar_tick(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    bd: &BarDrawn,
    bar: &BarAt,
) -> Option<Area> {
    let b = t.menu_tree()?;
    if bar.bar.part.is_none() != bd.moving {
        return None;
    }
    let p = &bd.patch;
    let mut menu = (*p.menu).clone();
    places::rebind_bar(menu.screen.at_mut(&p.path)?, b.sheet(), bar);
    with_env(f, &mut cache.images, b, |env| menu.layout(env, bd.size.0, bd.size.1));
    let n = menu.screen.at(&p.path)?;
    cache.images.own.clone_from(&p.own);
    let mut d = b.draw(c, f, &mut cache.images, p.s, 0.0);
    if d.area(n).area(d.p.c.w, d.p.c.h) != p.area {
        return None;
    }
    d.p.c.restore(p.area, &p.under);
    d.tree(n, &mut p.path.clone(), &[], true);
    Some(p.area)
}

/// What a dialog shows of what is typed.
pub(crate) enum Shown<'a> {
    /// A message; with `answer` it waits for a key.
    Message { answer: bool },
    /// A line and its caret, or with `secret` only how many characters a passphrase has (the line is dots).
    Line { text: &'a str, at: usize, secret: bool },
    /// A passphrase as it is, and its caret.
    Seen { text: &'a str, at: usize },
    /// An entry's lines and its caret.
    Lines { lines: &'a [String], at: (usize, usize) },
}

/// psboot's message, question, typed line, passphrase or entry in the theme's `dialog_*` over the screen as it was
/// drawn last: `title` over it, `label` and `note` in it, what is typed in its edit or password widget; psboot's
/// hints, Caps Lock and the keyboard on the screen (with `osk`) over it all. Returns the keyboard's keys' boxes;
/// `None`, logged, when the theme has no such dialog or it cannot hold what psboot shows.
pub(crate) fn dialog(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    b: &Loaded,
    title: &str,
    label: &str,
    note: &str,
    typed: Shown,
    osk: Option<&Osk>,
    keys: &[bind::Shown],
) -> Option<Vec<Rect>> {
    let ask = match typed {
        Shown::Message { answer } => Ask::Message { answer },
        Shown::Line { secret: true, .. } | Shown::Seen { .. } => Ask::Secret,
        Shown::Line { .. } => Ask::Line,
        Shown::Lines { .. } => Ask::Lines,
    };
    let sheet = b.sheet();
    let screen = bare_screen(f, cache, b, c)?;
    let laid = with_env(f, &mut cache.images, b, |env| -> Result<Dialog, &'static str> {
        // Once to see how wide its text may be, again with the text in rows that wide.
        let raw: Vec<String> = label.lines().chain(note.lines()).map(String::from).collect();
        let mut d = build(&b.root, &sheet, ask, &raw)?;
        layout_over(&screen.screen, &mut d.node, env);
        let inner = screen.screen.laid.inner;
        let most = inner.w.saturating_mul(3) / 5;
        let mut rows = vec![];
        if let Some(first) = d.rows.first().and_then(|p| d.node.at(p)) {
            let room = first.laid.clip.intersect(inner).right().saturating_sub(first.laid.outer.x);
            let max = if room > 0 { room.min(most) } else { most };
            let font = sheet.get(first, "font").unwrap_or(pf2::DEFAULT).to_string();
            let width = |t: &str| (env.text_size)(t, &font).0;
            rows = wrap(label, max.max(1) as u32, ROWS_MAX, &width);
            if !note.trim().is_empty() {
                rows.push(String::new());
                let left = ROWS_MAX.saturating_sub(rows.len()).max(1);
                rows.extend(wrap(note, max.max(1) as u32, left, &width));
            }
        }
        let mut d = build(&b.root, &sheet, ask, &rows)?;
        if let Some(p) = d.focus.clone() {
            select_path(&mut d.node, &p);
        }
        layout_over(&screen.screen, &mut d.node, env);
        if !d.node.laid.visible {
            return Err("it is not shown");
        }
        let fits = |p: &Vec<usize>| {
            d.node.at(p).is_some_and(|n| {
                let (o, c) = (n.laid.outer, n.laid.clip.intersect(inner));
                n.laid.visible && o.y >= c.y && o.bottom() <= c.bottom()
            })
        };
        if !d.rows.iter().all(fits) {
            return Err("its text does not fit");
        }
        if let Some(n) = d.input.as_ref().and_then(|p| d.node.at(p)) {
            let o = n.laid.outer.intersect(n.laid.clip);
            if !n.laid.visible || o.w <= 0 || o.h <= 0 {
                return Err("what is typed would not show");
            }
            let most = sheet.get(n, "max_lines").map_or(LINES_DEFAULT, int).clamp(1, LINES_MAX) as usize;
            if let Shown::Lines { lines, .. } = typed
                && lines.len() > most
            {
                return Err("the entry has more lines than it takes");
            }
        }
        Ok(d)
    });
    let d = match laid {
        Ok(d) => d,
        Err(why) => {
            said(&b.name, &format!("{}: {why}; psboot's own screen instead", ask.template()));
            return None;
        }
    };

    draw_under(c, f, cache, t, b, Slot::Last, &screen);
    let s = b.sheet().scale(c.w, c.h);
    resolve_own(f, cache, t, b, &d.node, s, &[]);
    let mut dr = b.draw(c, f, &mut cache.images, s, 0.0);
    let skip: Vec<Vec<usize>> = d.input.iter().cloned().collect();
    dr.tree(&d.node, &mut vec![], &skip, false);
    let input = d.input.as_ref().and_then(|p| d.node.at(p));
    if let Some(n) = input {
        // The input's own background, then what is typed in it.
        dr.node(n);
        match typed {
            Shown::Line { text, at, secret: false } | Shown::Seen { text, at } => dr.typed(n, Typed::Line(text, at)),
            Shown::Line { text, secret: true, .. } => dr.typed(n, Typed::Stars(text.chars().count())),
            Shown::Lines { lines, at } => dr.typed(n, Typed::Lines(lines, at)),
            Shown::Message { .. } => {}
        }
    }

    // psboot's own over it: its text just above the dialog's box where the dialog has no place for it, the title,
    // the hints, Caps Lock, the keyboard.
    let gs = c.scale();
    let (cw, mid, color) = (c.w as f32, c.w as f32 / 2.0, widgets::solid(t.text));
    if d.rows.is_empty() {
        let font = NativeFont { bold: false, px: ASIDE_SIZE };
        let o = px(d.node.laid.outer.intersect(d.node.laid.clip), s);
        let (size, step, gap) = (ASIDE_SIZE * gs, ASIDE_STEP * gs, ASIDE_GAP * gs);
        let text = if note.trim().is_empty() { label.to_string() } else { format!("{label}\n\n{note}") };
        let max = (o.w() as f32).max(cw * ASIDE_MIN).min(cw * ASIDE_MAX);
        let (ascent, height) = f.line(false, size);
        let above = ((o.y0 as f32 - gap - height) / step).floor() + 1.0;
        let cx = ((o.x0 + o.x1) as f32 / 2.0).clamp(max / 2.0, cw - max / 2.0);
        if above >= 1.0 {
            let rows = widgets::words(f, false, size, &text, max, (above as usize).min(ROWS_MAX));
            let top = o.y0 as f32 - gap - height - step * rows.len().saturating_sub(1) as f32;
            widgets::centred(c, f, font, gs, cx, top + ascent, step, color, &text, max, rows.len());
        } else {
            widgets::centred(c, f, font, gs, cx, o.y1 as f32 + gap + ascent, step, color, &text, max, ROWS_MAX);
        }
    }
    let y = heading(&screen.screen, s, gs);
    let font = NativeFont { bold: true, px: metrics::TITLE };
    widgets::centred(c, f, font, gs, mid, y, TITLE_LINE * gs, color, title, cw * TITLE_SHARE, 2);
    let foot = metrics::foot(c);
    widgets::hints(c, f, cache, &widgets::Hint::plain(t), mid, keys);
    if let (Shown::Message { answer: true }, Some(n)) = (&typed, d.focus.as_ref().and_then(|p| d.node.at(p)))
        && let Some(enter) = keys.iter().position(|k| k.line(None).1 == "Enter")
    {
        let p = px(n.laid.outer.intersect(n.laid.clip), s);
        cache.hints.push((enter, Rect::from(p)));
    }
    if let Some(n) = input.filter(|_| cache.caps) {
        // At the end of its first line, as psboot's own field has it.
        let o = px(n.laid.outer, s);
        let line = (o.h() as f32).min(CAPS_LINE * gs);
        let u = line / CAPS_LINE;
        let (right, middle, size) = (o.x1 as f32 - CAPS_RIGHT * gs, o.y0 as f32 + line / 2.0, (20.0 * u, 36.0 * u));
        widgets::caps_lock(c, f, widgets::solid(t.dim), right, middle, size);
    }
    let Some(osk) = osk else { return Some(vec![]) };
    let bw = (KEYBOARD_WIDTH * gs).min(cw * KEYBOARD_SHARE);
    let unit = (bw / crate::osk::WIDTH).min(KEY_MOST * gs);
    let top = foot - KEYBOARD_GAP * gs - crate::osk::HEIGHT as f32 * unit;
    Some(widgets::keyboard(c, f, cache, t, osk, top, unit))
}

/// The next of `items` after `from`, cyclic, whose class in the theme is `class`, or that of `from`.
pub(crate) fn next_class(b: &Loaded, items: &[Item], from: usize, class: Option<&str>) -> Option<usize> {
    let classes = b.root.child("class");
    let of = |i: usize| items.get(i).and_then(|it| choose_class(classes, &it.look.ids));
    let want = class.map(String::from).or_else(|| of(from))?;
    let n = items.len();
    (1..=n).map(|k| (from + k) % n).find(|&i| of(i).as_deref() == Some(want.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::layout::tests::laid;

    #[test]
    fn the_theme_takes_what_it_draws_and_psboot_text_goes_beside_it() {
        // A container that draws nothing, a heading, a panel with a background and one with a border.
        let (root, s) = laid(
            "screen { panel { direction = left_to_right text { text = ab }
                        panel { width = 2/1 height = 3/1 background = \",,red,#0\" }
                        panel { width = 1/1 height = 1/1 } panel { border_size = 1/1 } } }",
            100,
            100,
        );
        let mut v = vec![];
        taken(&s, Sheet::new(&root), 2.0, &mut v);
        let r = |x0, y0, x1, y1| Px { x0, y0, x1, y1 };
        assert_eq!(v, [r(0, 0, 32, 32), r(32, 0, 36, 32), r(38, 0, 42, 32)]);
        // Nearest below first, then above; none where nothing fits.
        let busy = [r(0, 10, 100, 20), r(0, 30, 100, 40)];
        assert_eq!(free_top(&busy, 0, 10, 5, 12, 2, 100), Some(20));
        assert_eq!(free_top(&busy, 0, 10, 5, 34, 2, 100), Some(40));
        assert_eq!(free_top(&busy, 0, 10, 5, 22, 2, 100), Some(22));
        assert_eq!(free_top(&busy, 0, 10, 5, 34, 2, 44), Some(24));
        assert_eq!(free_top(&busy, 0, 10, 15, 12, 2, 40), None);
    }
}
