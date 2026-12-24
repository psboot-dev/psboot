//! Where the menu goes: a picture on the framebuffer or through KMS, else text on a terminal.
use crate::bind::{self, Act, Shown};
use crate::menu::{BarAt, Item};
use crate::osk::Osk;
use crate::pointer::Cursor;
use crate::render::widgets;
use crate::tree::text::Kept;
use crate::turn::Turn;
use crate::{CONSOLE, QUIET, TTY, connected, fb, gfx, line, pad, quiet, theme};
use psboot_core::option;
use psboot_rt::log;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::Ordering;

/// The pointer's size, at [`gfx::LINES`].
const ARROW: f32 = 1.6;

mod pixels;
pub(crate) mod screens;
mod text;

pub(crate) use pixels::Pixels;
use text::{big_font, caret, cut, text_menu, text_page, text_prompt, text_width};
pub(crate) use text::{countdown_text, or, safe, size, text_bar};

pub(crate) struct Pic {
    px: Pixels,
    /// The picture is upright; the screen has it turned.
    turn: Turn,
    /// When the arrows were drawn last.
    turned: std::time::Instant,
    c: gfx::Canvas,
    /// Where the cursor is drawn, and the picture under it.
    under: Option<(gfx::Area, Vec<u32>)>,
    f: gfx::Fonts,
    cache: crate::frame::Cache,
    theme: theme::Theme,
    layout: crate::frame::Layout,
    /// The keyboard's keys on the screen.
    pub(crate) keys: Vec<gfx::Rect>,
}

/// Where the menu goes: a picture on /dev/fb0, else through KMS, else text
/// on the console; psboot.ui=kms tries KMS first, psboot.ui=fb fb0 first, psboot.ui=text only text.
/// The picture is turned as psboot.rotate= says, else as the kernel has the panel.
pub(crate) struct Out {
    tty: File,
    pub(crate) pic: Option<Pic>,
    /// Caps Lock is on, as the keys typed have it.
    caps: bool,
    /// The pad whose buttons the hints name.
    pad: Option<pad::Profile>,
    /// A BURG theme's menu in text.
    cells: Kept,
    /// [`theme::picks`] when its theme was loaded.
    picks: u32,
}

impl Pic {
    fn new(px: Pixels) -> Pic {
        let turn = Turn::wanted().unwrap_or_else(|| px.panel());
        let (w, h) = px.size();
        let (w, h) = turn.size(w, h);
        let theme = theme::Theme::load();
        Pic {
            px,
            turn,
            turned: std::time::Instant::now(),
            c: gfx::Canvas::new(w, h),
            under: None,
            f: gfx::Fonts::with(theme.fonts.as_ref()),
            cache: Default::default(),
            theme,
            layout: Default::default(),
            keys: vec![],
        }
    }
}

thread_local! {
    /// The menu's screen while the menu is away for news.
    static KEPT: std::cell::RefCell<Option<Out>> = const { std::cell::RefCell::new(None) };
}

/// `out` stays the screen's until the next menu or dialog takes it ([`kept`]): no console between, and no
/// second opening, which KMS would not let draw.
pub(crate) fn keep(out: Out) {
    KEPT.with(|k| *k.borrow_mut() = Some(out));
}

pub(crate) fn kept() -> Option<Out> {
    let mut out = KEPT.with(|k| k.borrow_mut().take())?;
    if out.picks != theme::picks() {
        out.themed();
    }
    Some(out)
}

impl Out {
    pub(crate) fn open(tty: File) -> Out {
        if let Some(out) = kept().filter(|o| o.pic.is_some()) {
            return out;
        }
        // The last picture's screen, still showing it: the next is drawn over it.
        if let Some(px) = crate::logo::unpark() {
            crate::logo::stop();
            return Out {
                tty,
                pic: Some(Pic::new(px)),
                pad: None,
                caps: false,
                cells: Default::default(),
                picks: theme::picks(),
            };
        }
        let ui = option("ui");
        let order: &[&str] = match ui.as_deref() {
            Some("text") => &[],
            Some("kms") => &["kms", "fb"],
            Some("fb") => &["fb", "kms"],
            _ => match fb::copied() {
                // The kernel takes what is written to such an fb0 to the screen only every 50 ms.
                Some(name) => {
                    log!("fb0 is {name}'s copy: KMS first");
                    &["kms", "fb"]
                }
                None => &["fb", "kms"],
            },
        };
        for how in order {
            match Pixels::open(how, &tty) {
                Ok(p) => {
                    // The log over the boot logo stops once the picture has the screen: no console between.
                    crate::logo::stop();
                    log!("menu through {how}");
                    return Out {
                        tty,
                        pic: Some(Pic::new(p)),
                        pad: None,
                        caps: false,
                        cells: Default::default(),
                        picks: theme::picks(),
                    };
                }
                Err(e) => log!("no {how} menu: {e}"),
            }
        }
        crate::logo::stop();
        big_font(&tty);
        Out::text(tty)
    }

    /// The theme picked since it was loaded, from now on.
    fn themed(&mut self) {
        self.picks = theme::picks();
        self.cells = Default::default();
        if let Some(p) = &mut self.pic {
            let theme = theme::Theme::load();
            p.f = gfx::Fonts::with(theme.fonts.as_ref());
            let (pad, caps) = (p.cache.pad.take(), p.cache.caps);
            p.cache = Default::default();
            (p.cache.pad, p.cache.caps) = (pad, caps);
            p.layout = Default::default();
            p.theme = theme;
        }
    }

    /// A picture when `screen`, else text.
    pub(crate) fn new(tty: File, screen: bool) -> Out {
        if screen { Out::open(tty) } else { Out::text(tty) }
    }

    pub(crate) fn text(mut tty: File) -> Out {
        crate::logo::stop();
        let _ = tty.write_all(b"\x1b[2J");
        Out { tty, pic: None, pad: None, caps: false, cells: Default::default(), picks: theme::picks() }
    }

    /// The pad there is now; true when it is another than before, for the hints to be drawn again.
    pub(crate) fn pad(&mut self, pad: Option<&pad::Profile>) -> bool {
        if self.pad.as_ref() == pad {
            return false;
        }
        self.pad = pad.cloned();
        if let Some(p) = &mut self.pic {
            p.cache.pad = self.pad.clone();
        }
        true
    }

    /// Whether Caps Lock is on now; true when that changed, for a field to be drawn again.
    pub(crate) fn caps(&mut self, on: bool) -> bool {
        let was = std::mem::replace(&mut self.caps, on);
        if let Some(p) = &mut self.pic {
            p.cache.caps = on;
        }
        was != on
    }

    pub(crate) fn cursor(&self) -> Cursor {
        self.pic.as_ref().map_or(Cursor::new(0, 0), |p| Cursor::new(p.c.w, p.c.h).turned(p.turn))
    }

    /// `left`: the countdown's seconds, and how much of it, of 1; `keys`: [`bind::MENU`]'s state, but for the
    /// picked entry's part of it.
    pub(crate) fn draw(
        &mut self,
        title: &str,
        items: &[Item],
        sel: usize,
        left: Option<(u64, f32)>,
        notes: &[String],
        bar: Option<&BarAt>,
        keys: u8,
        cur: &Cursor,
    ) {
        match &mut self.pic {
            Some(p) => {
                let (c, f, cache, t) = (&mut p.c, &mut p.f, &mut p.cache, &p.theme);
                (cache.seconds, cache.pointer) = (left.map(|l| l.0), cur.shown.then_some((cur.x, cur.y)));
                p.layout = screens::frame(c, f, cache, t, title, items, sel, left.map(|l| l.1), notes, bar, keys);
                p.turned = std::time::Instant::now();
                self.fresh(cur);
            }
            None => {
                self.cells.load(theme::burg_named);
                let (size, pad) = (size(&self.tty), self.pad.as_ref());
                let s = text_menu(&mut self.cells, size, pad, title, items, sel, left, notes, bar, keys);
                let _ = self.tty.write_all(s.as_bytes());
            }
        }
    }

    /// The theme's own tree that draws the menu, on the screen or in text.
    fn own_tree(&self) -> Option<&crate::tree::screen::Loaded> {
        match &self.pic {
            Some(p) => p.theme.own.as_deref(),
            None => self.cells.theme(),
        }
    }

    /// The countdown's ring alone with `left` of it, between the seconds; false: no picture has one.
    pub(crate) fn ring(&mut self, left: f32, cur: &Cursor) -> bool {
        self.part(cur, |p| {
            let cd = p.layout.countdown.as_ref()?;
            crate::tree::screen::tick(&mut p.c, &mut p.f, &mut p.cache, &p.theme, cd, left)
        })
    }

    /// The bar alone, between the seconds; false: no picture has one.
    pub(crate) fn bar(&mut self, b: &BarAt, cur: &Cursor) -> bool {
        self.part(cur, |p| match (&p.layout.bar, &p.layout.tree_bar) {
            (Some(at), _) => Some(widgets::bar_again(&mut p.c, &mut p.f, &p.theme, at, b)),
            (None, Some(bd)) => crate::tree::screen::bar_tick(&mut p.c, &mut p.f, &mut p.cache, &p.theme, bd, b),
            (None, None) => None,
        })
    }

    /// The arrows of the entries with more to pick from, turning alone; false: they are where they should be.
    pub(crate) fn arrows(&mut self, cur: &Cursor) -> bool {
        let Some(p) = &mut self.pic else { return false };
        let dt = std::mem::replace(&mut p.turned, std::time::Instant::now()).elapsed().as_secs_f32();
        let n = p.layout.arrows.len();
        let mut turning = false;
        for i in 0..n {
            turning |= self.part(cur, |p| {
                crate::tree::screen::arrow_tick(&mut p.c, &mut p.f, &mut p.cache, &p.theme, &p.layout.arrows[i], dt)
            });
        }
        turning
    }

    /// The entry whose arrow is under the cursor.
    pub(crate) fn arrow(&self, cur: &Cursor) -> Option<usize> {
        self.pic.as_ref()?.layout.arrows.iter().find(|a| a.has(cur.x, cur.y)).map(|a| a.item)
    }

    /// A part of the picture drawn again by `draw`, which says where, to the screen, the cursor over it; false: `draw`
    /// had nothing to draw.
    fn part(&mut self, cur: &Cursor, draw: impl FnOnce(&mut Pic) -> Option<gfx::Area>) -> bool {
        let Some(p) = &mut self.pic else { return false };
        let was = p.under.take().map(|(a, px)| {
            p.c.restore(a, &px);
            a
        });
        let a = draw(p);
        p.under = cur.shown.then(|| p.c.arrow(cur.x, cur.y, ARROW * p.c.scale()));
        // Nothing drawn: the picture is as it was.
        let Some(a) = a else { return false };
        let areas: Vec<_> = was.into_iter().chain([a]).chain(p.under.as_ref().map(|u| u.0)).collect();
        p.px.show(&p.c, p.turn, &areas);
        true
    }

    /// The picture was drawn again: all of it to the screen, the cursor on it.
    fn fresh(&mut self, cur: &Cursor) {
        if let Some(p) = &mut self.pic {
            p.under = cur.shown.then(|| p.c.arrow(cur.x, cur.y, ARROW * p.c.scale()));
            p.px.show(&p.c, p.turn, &[p.c.all()]);
        }
    }

    /// The cursor moved: where it was and where it is now go to the screen.
    pub(crate) fn point(&mut self, cur: &Cursor) {
        if let Some(p) = &mut self.pic {
            let was = p.under.take().map(|(a, px)| {
                p.c.restore(a, &px);
                a
            });
            p.under = cur.shown.then(|| p.c.arrow(cur.x, cur.y, ARROW * p.c.scale()));
            let areas: Vec<_> = was.into_iter().chain(p.under.as_ref().map(|u| u.0)).collect();
            p.px.show(&p.c, p.turn, &areas);
        }
    }

    pub(crate) fn hit(&self, cur: &Cursor) -> Option<usize> {
        self.pic.as_ref().and_then(|p| p.layout.hit(cur.x, cur.y))
    }

    /// The action of a BURG theme's button under the cursor.
    pub(crate) fn button(&self, cur: &Cursor) -> Option<crate::tree::keys::Action> {
        let p = self.pic.as_ref()?;
        p.layout.buttons.iter().find(|b| b.0.contains(cur.x, cur.y)).map(|b| b.1.clone())
    }

    /// Whether the pointer came over another of a native tree's parts than it was over when the picture was drawn.
    pub(crate) fn hover_moved(&self, cur: &Cursor) -> bool {
        let Some(p) = &self.pic else { return false };
        let l = &p.layout;
        let now = l.hover.iter().position(|r| cur.shown && r.contains(cur.x, cur.y));
        !l.hover.is_empty() && now != l.hovered
    }

    /// The hint under the cursor, by its place among the screen's.
    pub(crate) fn hint(&self, cur: &Cursor) -> Option<usize> {
        let at = |h: &&(usize, gfx::Rect)| h.1.contains(cur.x, cur.y);
        self.pic.as_ref().and_then(|p| p.cache.hints.iter().find(at).map(|h| h.0))
    }

    /// What a theme binds to a key psboot leaves unbound; on a BURG theme's screen, Tab moves the focus as BURG's does.
    pub(crate) fn theme_key(&self, key: crate::tree::keys::KeyName) -> Option<crate::tree::keys::Action> {
        use crate::tree::keys::{Action, KeyName};
        let b = self.own_tree()?;
        let screen = self.pic.is_some();
        let burg = b.dialect == crate::tree::value::Dialect::Burg;
        b.key(key).cloned().or_else(|| (screen && burg && key == KeyName::Tab).then_some(Action::NextAnchor))
    }

    /// The node of a BURG theme's screen that has the focus instead of an item, for the next picture.
    pub(crate) fn focus(&mut self, at: Option<Vec<usize>>) {
        if let Some(p) = &mut self.pic {
            p.cache.focus = at;
        }
    }

    /// Where a BURG theme's anchors (with `anchors`, else its nodes one by one) take the focus from `focus`, else
    /// from the item `sel`; `None` in text, where nothing but an item has it.
    pub(crate) fn anchor(
        &self,
        focus: Option<&[usize]>,
        sel: usize,
        forward: bool,
        anchors: bool,
    ) -> Option<crate::tree::screen::Stop> {
        self.pic.as_ref()?.layout.drawn.as_ref()?.step(focus, sel, forward, anchors)
    }

    /// The fixed action of the node with the focus.
    pub(crate) fn focused(&self, at: &[usize]) -> Option<crate::tree::keys::Action> {
        let p = self.pic.as_ref()?;
        p.layout.drawn.as_ref()?.action(p.theme.own.as_deref()?, at)
    }

    /// The next of `items` after `from` whose BURG class is `class`, or that of `from`.
    pub(crate) fn next_class(&self, items: &[Item], from: usize, class: Option<&str>) -> Option<usize> {
        crate::tree::screen::next_class(self.own_tree()?, items, from, class)
    }

    /// Whether nothing is below `sel` in the picture's rows of tiles; never in a column or in text, where Down moves.
    pub(crate) fn lowest(&self, sel: usize) -> bool {
        self.pic.as_ref().is_some_and(|p| p.layout.lowest(sel))
    }

    /// The entry above or below in the picture; the one before or after in the list.
    pub(crate) fn step(&self, sel: usize, n: usize, down: bool) -> usize {
        match &self.pic {
            Some(p) => p.layout.step(sel, down),
            None if down => (sel + 1).min(n.saturating_sub(1)),
            None => sel.saturating_sub(1),
        }
    }

    /// `typed`: what to show of the text so far and where the caret is, with `secret` a passphrase as dots; None: no
    /// field, a message only. A BURG theme's dialog shows it where the theme has one that holds it.
    pub(crate) fn prompt(
        &mut self,
        title: &str,
        label: &str,
        typed: Option<(&str, usize)>,
        secret: bool,
        note: &str,
        osk: Option<&Osk>,
        cur: &Cursor,
        keys: &[Shown],
    ) {
        match &mut self.pic {
            Some(p) => {
                use crate::tree::screen::{Shown as In, dialog};
                let shown = match typed {
                    Some((text, at)) => In::Line { text, at, secret },
                    None => In::Message { answer: !keys.is_empty() },
                };
                let (c, f, cache, t) = (&mut p.c, &mut p.f, &mut p.cache, &p.theme);
                let own = t.own.as_ref().and_then(|b| dialog(c, f, cache, t, b, title, label, note, shown, osk, keys));
                p.keys = match own {
                    Some(k) => k,
                    None => screens::prompt(c, f, cache, t, title, label, typed, note, osk, keys),
                };
                self.fresh(cur);
            }
            None => {
                let s = text_prompt(size(&self.tty).1, title, label, typed.unwrap_or_default(), self.caps, note);
                let _ = self.tty.write_all(s.as_bytes());
            }
        }
    }

    /// A line being typed, as `field` has it: drawn by the theme's native tree where it has one, else as
    /// [`Out::prompt`] draws it.
    pub(crate) fn line(
        &mut self,
        title: &str,
        label: &str,
        note: &str,
        field: crate::tree::prompt::Field,
        osk: Option<&Osk>,
        cur: &Cursor,
        keys: &[Shown],
    ) {
        if let Some(p) = &mut self.pic {
            let (c, f, cache, t) = (&mut p.c, &mut p.f, &mut p.cache, &p.theme);
            let tree = t.menu_tree().filter(|b| b.dialect == crate::tree::value::Dialect::Native);
            let drawn =
                tree.and_then(|b| crate::tree::prompt::draw(c, f, cache, t, b, title, label, note, field, osk, keys));
            if let Some(k) = drawn {
                p.keys = k;
                return self.fresh(cur);
            }
        }
        let (typed, at) = field.shown();
        let secret = matches!(field, crate::tree::prompt::Field::Secret(..));
        self.prompt(title, label, Some((&typed, at)), secret, note, osk, cur, keys);
    }

    /// An entry's `lines` to change, the caret in line `at.0` at char `at.1`; `shell`: the command line is
    /// a key away.
    pub(crate) fn entry(
        &mut self,
        title: &str,
        head: &str,
        lines: &[String],
        at: (usize, usize),
        note: &str,
        osk: Option<&Osk>,
        cur: &Cursor,
        shell: bool,
    ) {
        match &mut self.pic {
            Some(p) => {
                let (c, f, cache, t) = (&mut p.c, &mut p.f, &mut p.cache, &p.theme);
                let keys = bind::ENTRY.screen.hints(if shell { bind::SHELL } else { 0 });
                let shown = crate::tree::screen::Shown::Lines { lines, at };
                let own = t.own.as_ref();
                let own = own
                    .and_then(|b| crate::tree::screen::dialog(c, f, cache, t, b, title, head, note, shown, osk, &keys));
                p.keys = match own {
                    Some(k) => k,
                    None => screens::entry(c, f, cache, t, title, head, lines, at, note, osk, &keys),
                };
                self.fresh(cur);
            }
            None => {
                let (rows, cols) = size(&self.tty);
                let (w, room) = (cols.saturating_sub(4), rows.saturating_sub(10).max(1));
                let first = at.0.saturating_sub(room - 1).min(lines.len().saturating_sub(room));
                let mut s = format!("\x1b[H\x1b[?25l\n  {}: {}\x1b[K\n\x1b[K\n", safe(title), safe(head));
                for (i, l) in lines.iter().enumerate().skip(first).take(room) {
                    let l = if i == at.0 { caret(l, at.1, w) } else { line::window(&safe(l), 0, w).0 };
                    s += &format!("  {l}\x1b[K\n");
                }
                let or = |key, act| or(self.pad.as_ref(), key, bind::ENTRY.screen.on(act));
                let (boot, back) = (or("Ctrl-x", Act::Done), or("Esc", Act::Line(line::Key::Esc)));
                let commands = if shell { "   Ctrl-c: commands" } else { "" };
                let keys = format!("Up, Down: line   {boot}: boot{commands}   {back}: discard");
                let fit = |s: &str| safe(s).chars().take(w).collect::<String>();
                s += &format!("\x1b[K\n  {}\x1b[K\n\x1b[K\n  {}\x1b[K\n\x1b[J", fit(&keys), fit(note));
                let _ = self.tty.write_all(s.as_bytes());
            }
        }
    }

    /// `text` in rows as wide as the console's.
    pub(crate) fn rows(&mut self, text: &str) -> Vec<String> {
        match &mut self.pic {
            Some(p) => screens::rows(&p.c, &mut p.f, &p.theme, text),
            None => {
                let w = text_width(size(&self.tty).1);
                let clean = |l: &str| l.replace('\t', "    ").chars().filter(|c| !c.is_control()).collect::<String>();
                text.lines().flat_map(|l| cut(&clean(l), w)).collect()
            }
        }
    }

    /// The command line: `rows`, the last one shown `back` rows from the end, and under them the line being
    /// typed (its prompt, the text, the caret), none while a command runs. Returns the rows a page holds.
    pub(crate) fn console(
        &mut self,
        title: &str,
        rows: &[String],
        back: usize,
        typed: Option<(&str, &str, usize)>,
        osk: Option<&Osk>,
        cur: &Cursor,
    ) -> usize {
        match &mut self.pic {
            Some(p) => {
                let (c, f, cache, t) = (&mut p.c, &mut p.f, &mut p.cache, &p.theme);
                let (per, keys) =
                    screens::console(c, f, cache, t, title, rows, back, typed, osk, &bind::CONSOLE.screen.hints(0));
                p.keys = keys;
                self.fresh(cur);
                per
            }
            None => {
                let (n, cols) = size(&self.tty);
                let per = n.saturating_sub(6).max(1);
                let back = back.min(rows.len().saturating_sub(per));
                let mut s = format!("\x1b[H\x1b[?25l\n  {}\x1b[K\n\x1b[K\n", safe(title));
                for r in &rows[rows.len().saturating_sub(back + per)..rows.len() - back] {
                    s += &format!("  {}\x1b[K\n", safe(r));
                }
                if let Some((prompt, text, at)) = typed {
                    let room = cols.saturating_sub(4 + prompt.chars().count());
                    s += &format!("  {}{}\x1b[K\n", safe(prompt), caret(text, at, room));
                }
                s += "\x1b[J";
                let _ = self.tty.write_all(s.as_bytes());
                per
            }
        }
    }

    /// Text to read, from row `first`; the first row shown and the rows a page holds.
    pub(crate) fn page(&mut self, title: &str, head: &str, text: &str, first: usize, cur: &Cursor) -> (usize, usize) {
        match &mut self.pic {
            Some(p) => {
                let keys = bind::READ.hints(0);
                let r = screens::page(&mut p.c, &mut p.f, &mut p.cache, &p.theme, title, head, text, first, &keys);
                self.fresh(cur);
                r
            }
            None => {
                let (s, first, per) = text_page(size(&self.tty), title, head, text, first);
                let _ = self.tty.write_all(s.as_bytes());
                (first, per)
            }
        }
    }

    /// Done with the picture, which stays on the screen ([`crate::logo::park`]): for the next one, else the log
    /// over the boot logo has the screen from it to the kexec. Not with psboot.logo_log=0, or once a shell or a
    /// failure made psboot loud: false, and the picture is still the caller's.
    pub(crate) fn handed(&mut self) -> bool {
        if psboot_rt::is_loud() || !crate::logo::on() {
            return false;
        }
        let Some(p) = self.pic.take() else { return false };
        crate::logo::park(p.px, p.turn);
        true
    }

    /// The console back, empty.
    pub(crate) fn done(&mut self) {
        self.pic = None;
        let _ = self.tty.write_all(b"\x1b[2J\x1b[H\x1b[?25h");
    }
}

/// The terminal for a menu or editor that may be text on the serial console, and whether there is a screen.
pub(crate) fn menu_tty() -> Option<(File, bool)> {
    let screen = connected();
    let tty = if screen { screen_tty() } else { OpenOptions::new().write(true).open(CONSOLE) };
    Some((tty.ok()?, screen))
}

/// The screen's terminal: its virtual terminal, else the console, which is all a screen without virtual terminals
/// (unkernel's, a kernel without CONFIG_VT) has.
fn screen_tty() -> io::Result<File> {
    let open = |p| OpenOptions::new().write(true).open(p);
    open(TTY).or_else(|_| open(CONSOLE))
}

/// The screen for one thing shown on it, the kernel's messages quiet meanwhile; dropped, the log over the boot
/// logo has it ([`Out::handed`]), else the console is back and they are as before.
pub(crate) struct OnScreen {
    out: Out,
    was: bool,
}

impl OnScreen {
    /// None without a screen.
    pub(crate) fn open() -> Option<OnScreen> {
        if !connected() {
            return None;
        }
        let tty = screen_tty().ok()?;
        let was = QUIET.load(Ordering::Relaxed);
        quiet(true);
        Some(OnScreen { out: Out::open(tty), was })
    }
}

impl Deref for OnScreen {
    type Target = Out;

    fn deref(&self) -> &Out {
        &self.out
    }
}

impl DerefMut for OnScreen {
    fn deref_mut(&mut self) -> &mut Out {
        &mut self.out
    }
}

impl Drop for OnScreen {
    fn drop(&mut self) {
        if !self.out.handed() {
            self.out.done();
            quiet(self.was);
        }
    }
}

impl Out {
    /// A question or message as a native tree's card: `label` and `note` in it, a warning when `warn`, `keys` as its
    /// answers (the one in place `default` picked) and its hints; false, with nothing drawn, without such a tree.
    pub(crate) fn ask(
        &mut self,
        label: &str,
        note: &str,
        warn: bool,
        keys: &[Shown],
        default: Option<usize>,
        cur: &Cursor,
    ) -> bool {
        let Some(p) = &mut self.pic else { return false };
        let Some(b) = p.theme.menu_tree().cloned() else { return false };
        let pad = p.cache.pad.as_ref();
        let lines = crate::tree::ask::lines(keys, pad);
        let a = crate::tree::ask::Asked {
            title: label,
            text: note,
            warn,
            choices: lines.clone(),
            default,
            hints: lines,
            pad: pad.is_some(),
            pointer: cur.shown.then_some((cur.x, cur.y)),
        };
        let Some(shown) = crate::tree::ask::draw(&mut p.c, &mut p.f, &mut p.cache, &p.theme, &b, &a) else {
            return false;
        };
        p.keys = vec![];
        p.layout = crate::frame::Layout::default();
        (p.layout.hover, p.layout.hovered) = (shown.hover, shown.hovered);
        self.fresh(cur);
        true
    }
}
