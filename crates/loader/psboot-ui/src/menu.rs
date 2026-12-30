//! The boot menu.
use crate::bind::{self, Hot};
use crate::evdev::{EV_KEY, KEY_LEFTALT, KEY_LEFTCTRL, KEY_LEFTSHIFT, KEY_RIGHTALT, KEY_RIGHTCTRL, KEY_RIGHTSHIFT};
use crate::input::{Key, burg_key, burg_term_key, hot, key, term_hot, term_key};
use crate::out::{Out, Under};
use crate::pointer::Act;
use crate::tree::keys::Action;
use crate::tree::screen::Stop;
use crate::{Inputs, Instant, Look, Term, beep, menu_tty, serial, settle};
use psboot_rt::debug;
use std::time::Duration;

/// The most [`Item::marks`] shown.
pub const MARKS: usize = 2;

#[derive(Clone, Default, PartialEq)]
pub struct Item {
    pub title: String,
    pub root: String,
    /// In a list, short and at the end of its row: a size, an address. `root` is then said under the list of the
    /// one picked.
    pub value: String,
    /// In a list, the heading over it, when the item before has another.
    pub section: String,
    /// In a list, ids of small pictures at the end of its row, at most [`MARKS`].
    pub marks: Vec<&'static str>,
    /// In a list, a check before it: the one in use.
    pub on: bool,
    pub look: Look,
    /// One of [`Menu::tools`].
    pub tool: bool,
    /// The drive it is on, in a heading over it when the item before is on another.
    pub drive: Option<Drive>,
    /// The drive's partitions while it is picked; none: as they are.
    pub parts: Vec<Part>,
    /// What Left and Right pick from, its `value`, `root` and `parts` then that one's; which it is at first.
    pub picks: Vec<Pick>,
    pub pick: usize,
    /// Grey: not connected.
    pub off: bool,
    /// Triangle or E returns [`Choice::Edit`] for it.
    pub edit: bool,
    /// It has more to pick from, which M, R1 or, where the tiles are one row, Down opens: [`Choice::More`].
    pub more: bool,
    /// A warning in the corner of its icon: not to be trusted.
    pub warn: bool,
    /// The id systemd-boot gives such an entry (auto-reboot), where it has one: bootctl and systemctl ask for it by this.
    pub id: String,
    pub role: Role,
    pub os: Os,
}

/// A drive in a heading over a list's rows, its partitions as a bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drive {
    pub name: String,
    /// At the end of its row: its size.
    pub value: String,
    pub parts: Vec<Part>,
}

/// A partition in a [`Drive`]'s bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    /// What the line under the bar calls it; empty: nothing.
    pub name: String,
    /// How much of the drive it is, against the others.
    pub size: u64,
    pub kind: PartKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PartKind {
    #[default]
    Kept,
    New,
    Free,
}

/// One of [`Item::picks`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    pub value: String,
    pub root: String,
    pub parts: Vec<Part>,
}

/// The steps a menu is one of ([`Menu::steps`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Steps {
    /// What they are the steps of.
    pub title: String,
    /// Each one's name, and what was chosen in it.
    pub names: Vec<(String, String)>,
    /// The one the menu is in; past the last, all are done.
    pub at: usize,
    /// The items are tiles, not rows.
    pub tiles: bool,
}

impl Steps {
    /// `title`, a menu's, where nothing else shows the steps: "Install, 3 of 5: Where to install?".
    pub(crate) fn titled(&self, title: &str) -> String {
        match self.at < self.names.len() {
            true => format!("{}, {} of {}: {title}", self.title, self.at + 1, self.names.len()),
            false => format!("{}: {title}", self.title),
        }
    }
}

/// What an item does that a key, or a setting of loader.conf, stands for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Role {
    #[default]
    None,
    Restart,
    /// Into the firmware's setup.
    Firmware,
    PowerOff,
    /// An EFI shell.
    Shell,
}

/// The system an item starts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Os {
    #[default]
    None,
    Linux,
    Windows,
    MacOs,
}

pub enum Choice {
    Boot(usize),
    /// The menu's seconds went by: the entry picked then.
    Waited(usize),
    /// The command line, with what was picked then.
    Shell(usize),
    /// Esc, or a pad's button for it, when [`choose`] was asked to go back.
    Back,
    /// An entry's options, to change before it boots.
    Edit(usize),
    /// What more there is of an item ([`Item::more`]).
    More(usize),
    /// [`Menu::news`] said so: what was picked then, the seconds left of the countdown, and whether there was
    /// input, which stops a countdown.
    News(usize, Option<u64>, bool),
    /// [`Menu::hot`] ended the menu, with that picked.
    Hot(Hot, usize),
}

/// What is being done, under the menu's title, and how much of it (of 1), when that is known: a bar of that much,
/// else one that moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bar {
    pub step: String,
    pub part: Option<f32>,
    /// Under the bar, after how much of it: "1.2 of 2.9 GB · 31 MB/s".
    pub detail: String,
}

impl Bar {
    /// What it says under it: "41% · 1.2 of 2.9 GB · 31 MB/s". 99.9% is not 100%.
    pub(crate) fn says(&self) -> String {
        let Some(p) = self.part else { return self.detail.clone() };
        let pct = ((p.clamp(0.0, 1.0) * 1000.0).round() / 10.0).floor();
        match self.detail.as_str() {
            "" => format!("{pct}%"),
            d => format!("{pct}% · {d}"),
        }
    }
}

/// A [`Bar`] as drawn: how much of it is full, eased toward its part, or how far one that moves has moved, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BarAt {
    pub bar: Bar,
    pub at: f32,
}

/// How long a bar takes to come most of the way to what it says.
const EASE: f32 = 0.25;

/// `b` drawn `dt` seconds after `was`: eased toward its part, never back in the same step, a new one from the start.
fn ease(was: Option<&BarAt>, b: Bar, dt: f32) -> BarAt {
    let same = was.filter(|w| w.bar.step == b.step && w.bar.part.is_some() == b.part.is_some());
    let at = match (same, b.part) {
        (Some(w), Some(p)) if p <= w.at + 0.0005 => w.at.max(p),
        (Some(w), Some(p)) => w.at + (p - w.at) * (1.0 - (-dt / EASE).exp()),
        (Some(w), None) => w.at + dt,
        (None, _) => 0.0,
    };
    BarAt { bar: b, at }
}

/// What a typed key did ([`Menu::hot`]).
pub enum Typed {
    Nothing,
    /// A line to show until the next key.
    Note(String),
    /// The entry to pick.
    Go(usize),
    /// The menu ends with [`Choice::Hot`].
    End,
}

/// What [`choose`] shows.
pub struct Menu<'a> {
    pub title: &'a str,
    /// What a list asks or is about, in full under its title.
    pub about: &'a str,
    pub entries: &'a [Item],
    /// A row of tiles, the boot menu's; else a list.
    pub row: bool,
    /// It is one of these steps, which are shown beside it.
    pub steps: Option<&'a Steps>,
    /// Small icons in the corner (Wi-Fi, Bluetooth) that show a state and are never picked, asked again each second.
    pub tools: &'a dyn Fn() -> Vec<Item>,
    /// The entry picked at first.
    pub default: usize,
    /// Seconds without input until the picked entry is taken; none: no countdown.
    pub secs: Option<u64>,
    /// Lines under the corner's icons, asked again each second.
    pub notes: &'a dyn Fn() -> Vec<String>,
    /// A line to show until the first key.
    pub said: Option<String>,
    /// Asked again each second: a bar under the title, the entries below it where they are with any bar.
    pub bar: &'a dyn Fn() -> Option<Bar>,
    /// Esc returns [`Choice::Back`].
    pub back: bool,
    /// `c` returns [`Choice::Shell`], and the hints say so.
    pub shell: bool,
    /// Asked each second: true ends the menu with [`Choice::News`], for one with other entries.
    pub news: &'a dyn Fn() -> bool,
    /// What a typed key does on what is picked, while the menu is up.
    pub hot: &'a dyn Fn(Hot, usize) -> Typed,
    /// Told, as the menu ends, which of its [`Item::picks`] each entry is at.
    pub picked: &'a dyn Fn(&[usize]),
    /// A line under the picked entry as the menu ends with this, for one whose picture stays while what was picked
    /// comes.
    pub leaving: &'a dyn Fn(&Choice) -> Option<String>,
}

/// How far Left and Right go in a list.
const PAGE: usize = 8;

impl Item {
    /// What a menu with no place for a value says of it.
    pub(crate) fn said(&self) -> &str {
        if self.root.is_empty() { &self.value } else { &self.root }
    }

    /// The end of its row in a list where no mark is drawn.
    pub(crate) fn end(&self) -> String {
        if !self.picks.is_empty() {
            return format!("< {} >", self.value);
        }
        match self.marks.contains(&"locked") {
            true if self.value.is_empty() => "locked".into(),
            true => format!("{}, locked", self.value),
            false => self.value.clone(),
        }
    }

    /// It with its pick `n`.
    fn set(&mut self, n: usize) {
        let Some(p) = self.picks.get(n) else { return };
        (self.pick, self.value, self.root, self.parts) = (n, p.value.clone(), p.root.clone(), p.parts.clone());
    }
}

/// `items` for a menu with no headings: each says its drive too, after what it does, and the drive's size where it has
/// no value of its own.
pub(crate) fn whole(items: &[Item]) -> Vec<Item> {
    let one = |it: &Item| match &it.drive {
        Some(d) => Item {
            title: format!("{}: {}", it.title, d.name),
            value: if it.value.is_empty() { d.value.clone() } else { it.value.clone() },
            ..it.clone()
        },
        None => it.clone(),
    };
    items.iter().map(one).collect()
}

impl Default for Menu<'_> {
    fn default() -> Self {
        Menu {
            title: "",
            about: "",
            entries: &[],
            row: false,
            steps: None,
            tools: &Vec::new,
            default: 0,
            secs: None,
            notes: &Vec::new,
            said: None,
            bar: &|| None,
            back: false,
            shell: false,
            news: &|| false,
            hot: &|_, _| Typed::Nothing,
            picked: &|_| {},
            leaving: &|_| None,
        }
    }
}

/// What a menu's hints say of its keys ([`bind::MENU`]'s states).
fn hinted(back: bool, shell: bool) -> u8 {
    (if back { bind::BACK } else { 0 }) | if shell { bind::COMMANDS } else { 0 }
}

/// What there is around the picked item in the menu as drawn last.
pub(crate) trait Places {
    /// The one of the `n` entries beside `sel` that an arrow goes to, in the picture; the one before or after in a list
    /// or in text. Past the last one there, with `round`, the first from the other side.
    fn step(&self, sel: usize, n: usize, arrow: Key, round: bool) -> usize;
    /// Whether the picture's tiles are one row, which Up and Down have nothing to move in; never in a list or in text.
    fn one_row(&self, n: usize) -> bool;
    /// Where a BURG theme's anchors (with `anchors`, else its nodes one by one) take the focus from `focus`, else
    /// from the item `sel`; `None` in text, where nothing but an item has it.
    fn anchor(&self, focus: Option<&[usize]>, sel: usize, forward: bool, anchors: bool) -> Option<Stop>;
    /// The fixed action of the node with the focus.
    fn focused(&self, at: &[usize]) -> Option<Action>;
    /// The next of `items` after `from` whose BURG class is `class`, or that of `from`.
    fn next_class(&self, items: &[Item], from: usize, class: Option<&str>) -> Option<usize>;
}

/// The one of `n` after or before `sel`; past the end, with `round`, the one at the other end.
pub(crate) fn along(sel: usize, n: usize, forward: bool, round: bool) -> usize {
    let last = n.saturating_sub(1);
    match (forward, sel) {
        (true, s) if s < last => s + 1,
        (false, s) if s > 0 => s - 1,
        _ if forward == round => 0,
        _ => last,
    }
}

/// Where a menu is.
#[derive(Default)]
struct At {
    sel: usize,
    /// Which of its picks each entry is at.
    picks: Vec<usize>,
    /// A BURG theme's node that has the focus instead of an item: one of its buttons, reached by its anchors.
    focus: Option<Vec<usize>>,
    /// What a typed key said, until the next key.
    note: Option<String>,
    /// The focus or the note changed: the menu is to be drawn again.
    changed: bool,
}

/// A key pressed in a menu.
struct Press {
    key: Key,
    hot: Option<Hot>,
    /// It repeats.
    held: bool,
    /// What a BURG theme binds to it.
    theme: Option<Action>,
}

/// What a menu's keys go by: its entries, and [`Menu`]'s own.
struct Keys<'a> {
    items: &'a [Item],
    row: bool,
    /// [`hinted`]'s.
    state: u8,
    hot: &'a dyn Fn(Hot, usize) -> Typed,
}

impl Keys<'_> {
    /// Does what `p` does to `at`; what it ends the menu with.
    fn act(&self, at: &mut At, p: Press, out: &impl Places) -> Option<Choice> {
        let Press { mut key, hot, held, mut theme } = p;
        // Enter does what the node with the focus does, nothing when that is none of psboot's actions.
        if let Some(node) = at.focus.as_ref().filter(|_| key == Key::Boot) {
            (key, theme) = (Key::Other, out.focused(node));
        }
        // The key that brought the line, held, leaves it.
        if !held && at.note.take().is_some() {
            at.changed = true;
        }
        let (key, hot) = match theme {
            Some(theme) => self.themed(at, key, theme, out),
            None => (key, hot),
        };
        // With the focus on a theme's button, Left and Right go from button to button, round to the menu; the
        // other arrows go back to the menu as it was.
        if let Some(node) = at.focus.clone()
            && matches!(key, Key::Up | Key::Down | Key::Left | Key::Right | Key::First | Key::Last)
        {
            let beside = matches!(key, Key::Left | Key::Right);
            let next = beside.then(|| out.anchor(Some(&node), at.sel, key == Key::Right, false)).flatten();
            at.focus = match next {
                Some(Stop::Node(to)) => Some(to),
                _ => None,
            };
            at.changed = true;
            return None;
        }
        let (sel, last) = (at.sel, self.items.len().saturating_sub(1));
        let entry = self.items.get(sel);
        let more = entry.is_some_and(|e| e.more);
        if let (Key::Left | Key::Right, Some(e)) = (key, entry.filter(|e| !e.picks.is_empty())) {
            self.turn(at, sel, e, key == Key::Right);
            return None;
        }
        match key {
            Key::Down if self.row && more && out.one_row(self.items.len()) => return Some(Choice::More(sel)),
            Key::More if more => return Some(Choice::More(sel)),
            Key::Edit if entry.is_some_and(|e| e.edit) => return Some(Choice::Edit(sel)),
            Key::Boot if entry.is_some() => return Some(Choice::Boot(sel)),
            Key::Shell if self.state & bind::COMMANDS != 0 => return Some(Choice::Shell(sel)),
            Key::Back if self.state & bind::BACK != 0 => return Some(Choice::Back),
            Key::Left if !self.row => at.sel = sel.saturating_sub(PAGE),
            Key::Right if !self.row => at.sel = (sel + PAGE).min(last),
            // Held, it stops at the end.
            Key::Up | Key::Down | Key::Left | Key::Right => at.sel = out.step(sel, self.items.len(), key, !held),
            Key::First => at.sel = 0,
            Key::Last => at.sel = last,
            Key::Other => match hot.map_or(Typed::Nothing, |h| (self.hot)(h, sel)) {
                Typed::Nothing => {}
                Typed::Note(n) => (at.note, at.changed) = (Some(n), true),
                Typed::Go(i) => at.sel = i.min(last),
                Typed::End => return hot.map(|h| Choice::Hot(h, sel)),
            },
            Key::More | Key::Edit | Key::Boot | Key::Shell | Key::Back => {}
        }
        None
    }

    /// Entry `i`, `e`, to its next or previous pick.
    fn turn(&self, at: &mut At, i: usize, e: &Item, forward: bool) {
        if let Some(p) = at.picks.get_mut(i) {
            *p = if forward { (*p + 1).min(e.picks.len() - 1) } else { p.saturating_sub(1) };
            at.changed = true;
        }
    }

    /// To the next or previous entry, round the end; with the focus on a theme's button, the arrow that goes on from it.
    fn along(&self, at: &mut At, forward: bool) -> Key {
        if at.focus.is_some() {
            return if forward { Key::Right } else { Key::Left };
        }
        at.sel = along(at.sel, self.items.len(), forward, true);
        Key::Other
    }

    /// What a BURG theme's action on `key` is of psboot's own; one that moves the focus is done.
    fn themed(&self, at: &mut At, key: Key, theme: Action, out: &impl Places) -> (Key, Option<Hot>) {
        match theme {
            Action::NextAnchor | Action::PrevAnchor => {
                let forward = theme == Action::NextAnchor;
                let k = match out.anchor(at.focus.as_deref(), at.sel, forward, true) {
                    Some(Stop::Node(to)) => {
                        (at.focus, at.changed) = (Some(to), true);
                        Key::Other
                    }
                    // Back from a button to the menu, the picked item stays picked.
                    Some(Stop::Item(i)) => {
                        at.sel = if at.focus.take().is_some() { at.sel } else { i };
                        at.changed = true;
                        Key::Other
                    }
                    // In text, and with no tree to move in, the next or previous item.
                    None => self.along(at, forward),
                };
                (k, None)
            }
            Action::Next | Action::Prev => (self.along(at, theme == Action::Next), None),
            Action::Back => (Key::Back, None),
            Action::Choose => (Key::Boot, None),
            Action::Edit => (Key::Edit, None),
            Action::Shell => (Key::Shell, None),
            Action::Off => (key, Some(Hot::Off)),
            Action::Restart => (key, Some(Hot::Restart)),
            Action::Help => (key, Some(Hot::Help)),
            Action::Version => (key, Some(Hot::Version)),
            Action::Themes => (key, Some(Hot::Themes)),
            Action::NextClass(class) => {
                at.sel = out.next_class(self.items, at.sel, class.as_deref()).unwrap_or(at.sel);
                at.changed |= at.focus.take().is_some();
                (key, None)
            }
        }
    }
}

/// Shows the entries until one is picked, or the menu's seconds go by without input.
pub fn choose(menu: Menu) -> Choice {
    let Menu { title, about, entries, steps, tools, default, secs, notes, bar, back, shell, news, .. } = menu;
    let (typed, picked_of, leaving) = (menu.hot, menu.picked, menu.leaving);
    let row = menu.row || steps.is_some_and(|s| s.tiles);
    let state = hinted(back, shell) | if row { 0 } else { bind::LIST } | if bar().is_some() { bind::CANCEL } else { 0 };
    let n = entries.len();
    let mut items = entries.to_vec();
    let Some((tty, screen)) = menu_tty() else { return Choice::Boot(default) };
    // The screen the menu had when it went for news: shown again without going back to the console.
    let mut out = crate::out::kept().unwrap_or_else(|| Out::new(tty, screen));
    let mut cur = out.cursor();
    let mut inputs = Inputs::resumed(serial().then(Term::open).flatten());
    inputs.scan();
    out.pad(inputs.pad());
    // Input stops the countdown, which starts once the menu is seen: a drive's icons may take a while.
    let (mut start, mut seen, mut touched) = (Instant::now(), false, false);
    let picks = entries.iter().map(|e| e.pick).collect();
    let mut at = At { sel: default, picks, note: menu.said, ..At::default() };
    let (mut shown, mut beeped) = (None, None);
    // What the picture has: drawn again only when that changes, a big screen taking a while.
    let mut drawn = None;
    let (mut shift, mut ctrl, mut alt) = (false, false, false);
    // The bar as drawn last, and when.
    let (mut eased, mut eased_at) = (None::<BarAt>, Instant::now());
    let choice = loop {
        let counting = secs.is_some() && !touched;
        let left = counting.then(|| secs.unwrap_or(0).saturating_sub(start.elapsed().as_secs()));
        if left == Some(0) {
            break Choice::Waited(at.sel);
        }
        // How much of the countdown is left, for its ring.
        let part = secs.filter(|_| counting).map(|s| 1.0 - start.elapsed().as_secs_f32() / (s as f32).max(1.0));
        // Each second too, for the notes and icons.
        let now = (at.sel, left, start.elapsed().as_secs());
        if shown != Some(now) {
            if news() {
                break Choice::News(at.sel, left, touched);
            }
            items.truncate(n);
            items.iter_mut().zip(&at.picks).for_each(|(it, &p)| it.set(p));
            items.extend(tools().into_iter().map(|t| Item { tool: true, ..t }));
            at.sel = at.sel.min(n.saturating_sub(1));
            let notes = notes();
            let said = bar();
            let has =
                Some((at.sel, left, items.clone(), notes.clone(), said.clone(), at.focus.clone(), at.note.clone()));
            if shown.is_none() || drawn != has {
                let dt = eased_at.elapsed().as_secs_f32();
                (eased, eased_at) = (said.map(|b| ease(eased.as_ref(), b, dt)), Instant::now());
                let t = Instant::now();
                out.focus(at.focus.clone());
                let note = at.note.as_deref();
                out.draw(
                    title,
                    about,
                    steps,
                    &items,
                    at.sel,
                    left.zip(part).map(|(n, part)| Under::Count(n, part)),
                    &notes,
                    note,
                    eased.as_ref(),
                    state,
                    &cur,
                );
                debug!("menu drawn in {} ms", t.elapsed().as_millis());
                drawn = has;
                if !std::mem::replace(&mut seen, true) {
                    start = Instant::now();
                }
            }
            shown = Some(now);
        }
        // Between the seconds the ring alone, so that it turns evenly; and the bar alone, asked again, eased toward
        // what it says while it moves.
        let mut even = part.is_some_and(|p| out.ring(p, &cur));
        if let Some(said) = eased.as_ref().and_then(|_| bar()) {
            let b = ease(eased.as_ref(), said.clone(), eased_at.elapsed().as_secs_f32());
            if eased.as_ref() != Some(&b) && out.bar(&b, &cur) {
                if let Some(d) = &mut drawn {
                    d.4 = Some(said);
                }
                even |= b.bar.part.is_none_or(|p| b.at < p);
            }
            (eased, eased_at) = (Some(b), Instant::now());
        }
        // systemd-boot's beeps, as many as the picked entry's place: each second of the countdown, and at a key.
        if beeped != Some((at.sel, left)) {
            beep::beep(at.sel + 1);
            beeped = Some((at.sel, left));
        }
        // A pad that just connected counts as input.
        if inputs.scan() {
            touched = true;
        }
        if out.pad(inputs.pad()) {
            shown = None;
        }
        let mut picked = None;
        let menu = Keys { items: &items[..n], row, state, hot: typed };
        let (events, acts) = inputs.events(Duration::from_millis(if even { 33 } else { 100 }), &mut cur);
        // A key held since before the menu is none of its keys, but stops the countdown.
        touched |= inputs.held();
        // A click on a BURG theme's button does its action, one on a hint what its key does.
        let (mut button, mut hint) = (None, None);
        if !acts.is_empty() {
            let click = acts.iter().any(|a| matches!(a, Act::Click));
            let hit = out.hit(&cur).filter(|&i| i < n);
            // A click, or the pointer on an entry, stops the countdown; a mouse that shakes or a palm on a touchpad
            // does not.
            touched |= click || hit.is_some();
            hint = out.hint(&cur).filter(|_| click && hit.is_none());
            let mark = out.mark(&cur).filter(|_| click);
            let turn = out.turn(&cur).filter(|_| click);
            // Pointing picks the entry under the cursor, clicking boots it.
            match hit {
                Some(_) if turn.is_some() => {
                    if let Some((i, forward)) = turn {
                        (at.sel, at.focus) = (i, None);
                        menu.turn(&mut at, i, &items[i], forward);
                    }
                }
                Some(_) if mark.is_some() => picked = mark.map(Choice::More),
                Some(i) if click => picked = Some(Choice::Boot(i)),
                Some(i) if i != at.sel || at.focus.is_some() => (at.sel, at.focus) = (i, None),
                // Onto or off a native theme's part that has a look for the pointer: drawn again.
                _ if out.hover_moved(&cur) => {
                    button = out.button(&cur).filter(|_| click);
                    (shown, drawn) = (None, None);
                }
                _ => {
                    button = out.button(&cur).filter(|_| click);
                    let t = Instant::now();
                    out.point(&cur);
                    if t.elapsed() > Duration::from_millis(8) {
                        debug!("cursor drawn in {} ms", t.elapsed().as_millis());
                    }
                }
            }
        }
        let mut keys = vec![];
        for (t, c, v) in events {
            if t == EV_KEY && matches!(c, KEY_LEFTSHIFT | KEY_RIGHTSHIFT) {
                shift = v != 0;
            }
            if t == EV_KEY && matches!(c, KEY_LEFTCTRL | KEY_RIGHTCTRL) {
                ctrl = v != 0;
            }
            if t == EV_KEY && matches!(c, KEY_LEFTALT | KEY_RIGHTALT) {
                alt = v != 0;
            }
            // A BURG theme names Ctrl chords, none with Alt.
            let name = burg_key(t, c, v, shift, ctrl).filter(|_| !alt);
            let hot = hot(t, c, v, shift, ctrl || alt);
            keys.extend(key(t, c, v, ctrl || alt).map(|key| (Press { key, hot, held: v == 2, theme: None }, name)));
        }
        let press = |key| Press { key, hot: None, held: false, theme: None };
        for (k, held) in inputs.term() {
            // Held, it only moves on: it may have been pressed in the screen before.
            let key = term_key(k);
            keys.push(match held {
                false => (Press { hot: term_hot(k), ..press(key) }, burg_term_key(k)),
                true if matches!(key, Key::Up | Key::Down | Key::Left | Key::Right) => {
                    (Press { held, ..press(key) }, None)
                }
                true => (Press { held, ..press(Key::Other) }, None),
            });
        }
        // A key psboot leaves unbound does what a BURG theme binds to it.
        let mut presses: Vec<Press> = vec![];
        for (p, name) in keys {
            let theme = name.filter(|_| p.key == Key::Other && p.hot.is_none()).and_then(|n| out.theme_key(n));
            presses.push(Press { theme, ..p });
        }
        presses.extend(button.map(|a| Press { theme: Some(a), ..press(Key::Other) }));
        let hint = hint.and_then(|i| bind::MENU.hint(bind::on_item(state, items.get(at.sel)), i));
        presses.extend(hint.filter(|k| *k != Key::Up).map(press));
        for p in presses {
            touched = true;
            if !p.held {
                beeped = None;
            }
            picked = menu.act(&mut at, p, &out).or(picked);
        }
        if std::mem::take(&mut at.changed) {
            shown = None;
        }
        if let Some(p) = picked {
            break p;
        }
    };
    beep::stop();
    picked_of(&at.picks);
    if let Some(line) = leaving(&choice) {
        out.draw(title, about, steps, &items, at.sel, Some(Under::Leaving(&line)), &notes(), None, None, state, &cur);
    }
    if matches!(choice, Choice::News(..)) {
        inputs.carry();
        crate::out::keep(out);
        return choice;
    }
    if !out.handed() {
        out.done();
        settle();
    }
    choice
}

/// The screen a menu kept when it went for news, when no menu takes it again: given up as a menu gives it up
/// for the entry picked, to the log over the boot logo or else the console.
pub fn let_go() {
    if let Some(mut out) = crate::out::kept()
        && !out.handed()
    {
        out.done();
        settle();
    }
}

/// The screen given up for a program that opens it itself, the log over the boot logo not on it either until the
/// next menu or dialog is done.
pub fn leave() {
    if let Some(mut out) = crate::out::kept() {
        out.done();
    }
    crate::logo::stop();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Entries in a row, or a list; a BURG button at [9] after them.
    struct Tiles;

    impl Places for Tiles {
        fn step(&self, sel: usize, n: usize, arrow: Key, round: bool) -> usize {
            along(sel, n, matches!(arrow, Key::Down | Key::Right), round)
        }
        fn one_row(&self, n: usize) -> bool {
            n < 4
        }
        fn anchor(&self, focus: Option<&[usize]>, _: usize, _: bool, _: bool) -> Option<Stop> {
            Some(if focus.is_some() { Stop::Item(0) } else { Stop::Node(vec![9]) })
        }
        fn focused(&self, _: &[usize]) -> Option<Action> {
            Some(Action::Help)
        }
        fn next_class(&self, _: &[Item], from: usize, _: Option<&str>) -> Option<usize> {
            Some(from + 1)
        }
    }

    fn press(key: Key) -> Press {
        Press { key, hot: None, held: false, theme: None }
    }

    /// Cut at the row's end, it is the drive's name that goes; a row with no value of its own says the drive's.
    #[test]
    fn without_headings_a_row_says_its_drive() {
        let drive = Drive { name: "SanDisk (sda)".into(), value: "USB drive, 64 GB".into(), parts: vec![] };
        let row = |title: &str, value: &str, drive: Option<&Drive>| Item {
            title: title.into(),
            value: value.into(),
            drive: drive.cloned(),
            ..Item::default()
        };
        let rows = [row("Erase the whole drive", "", Some(&drive)), row("In its free space", "20 GB", Some(&drive))];
        let said = whole(&[rows.as_slice(), &[row("Back", "", None)]].concat());
        assert_eq!(
            said.iter().map(|i| (i.title.as_str(), i.value.as_str())).collect::<Vec<_>>(),
            [
                ("Erase the whole drive: SanDisk (sda)", "USB drive, 64 GB"),
                ("In its free space: SanDisk (sda)", "20 GB"),
                ("Back", "")
            ]
        );
    }

    #[test]
    fn a_key_moves_or_ends_the_menu() {
        let of = |more, edit| Item { more, edit, ..Item::default() };
        let items = [of(true, false), of(false, true), of(true, false)];
        let hot = |h, _| match h {
            Hot::Help => Typed::End,
            Hot::Entry(i) => Typed::Go(i),
            _ => Typed::Note("said".into()),
        };
        let menu = Keys { items: &items, row: true, state: bind::COMMANDS, hot: &hot };
        let ends = |sel, p| menu.act(&mut At { sel, ..At::default() }, p, &Tiles);
        let goes = |sel, p| {
            let mut at = At { sel, ..At::default() };
            assert!(menu.act(&mut at, p, &Tiles).is_none());
            at.sel
        };
        // Down opens the versions where the tiles are one row, M anywhere.
        assert!(matches!(ends(2, press(Key::Down)), Some(Choice::More(2))));
        assert!(matches!(ends(0, press(Key::More)), Some(Choice::More(0))));
        assert_eq!((goes(1, press(Key::More)), goes(1, press(Key::Down))), (1, 2));
        let four = [items.as_slice(), &[of(true, false)]].concat();
        let rows = Keys { items: &four, ..menu };
        let mut at = At { sel: 3, ..At::default() };
        assert!(rows.act(&mut at, press(Key::Down), &Tiles).is_none());
        assert_eq!(at.sel, 0);
        // Round the ends, but not while held.
        let held = |key| Press { held: true, ..press(key) };
        assert_eq!((goes(2, press(Key::Right)), goes(0, press(Key::Left))), (0, 2));
        assert_eq!((goes(2, held(Key::Right)), goes(0, held(Key::Left)), goes(0, held(Key::Right))), (2, 0, 1));
        assert!(matches!(ends(1, press(Key::Edit)), Some(Choice::Edit(1))));
        assert_eq!(goes(0, press(Key::Edit)), 0);
        assert!(matches!(ends(2, press(Key::Boot)), Some(Choice::Boot(2))));
        // Back only from a menu that has it.
        assert!(matches!(ends(1, press(Key::Shell)), Some(Choice::Shell(1))));
        assert_eq!(goes(1, press(Key::Back)), 1);
        let list = Keys { row: false, state: bind::BACK, ..menu };
        assert!(matches!(list.act(&mut At::default(), press(Key::Back), &Tiles), Some(Choice::Back)));
        assert!(list.act(&mut At::default(), press(Key::Shell), &Tiles).is_none());
        // A list goes a page across and Down moves.
        let mut at = At { sel: 2, ..At::default() };
        assert!(list.act(&mut at, press(Key::Down), &Tiles).is_none());
        assert_eq!(at.sel, 0);
        assert!(list.act(&mut at, press(Key::Up), &Tiles).is_none());
        assert_eq!(at.sel, 2);
        assert!(list.act(&mut at, press(Key::Right), &Tiles).is_none());
        assert_eq!(at.sel, 2);
        assert!(list.act(&mut at, press(Key::Left), &Tiles).is_none());
        assert_eq!(at.sel, 0);
        // On an entry with picks they go through those, to the ends, and it stays the picked one.
        let pick = |value: &str| Pick { value: value.into(), ..Pick::default() };
        let mut sized = [Item::default(), Item { picks: ["8 GB", "16 GB", "All"].map(pick).into(), ..Item::default() }];
        let list = Keys { items: &sized.clone(), ..list };
        let mut at = At { sel: 1, picks: vec![0, 0], ..At::default() };
        let turned = [Key::Right, Key::Right, Key::Right, Key::Left, Key::Left, Key::Left].map(|k| {
            assert!(list.act(&mut at, press(k), &Tiles).is_none());
            (at.sel, at.picks[1])
        });
        assert_eq!(turned, [(1, 1), (1, 2), (1, 2), (1, 1), (1, 0), (1, 0)]);
        sized[1].set(2);
        assert_eq!((sized[1].pick, sized[1].end()), (2, "< All >".to_string()));
    }

    #[test]
    fn a_line_stays_until_the_next_key_and_a_button_takes_the_focus() {
        let items = [Item::default(), Item::default()];
        let hot = |h, _| if h == Hot::Help { Typed::End } else { Typed::Note("said".into()) };
        let menu = Keys { items: &items, row: true, state: 0, hot: &hot };
        let mut at = At::default();
        let key = |at: &mut At, p| (menu.act(at, p, &Tiles), std::mem::take(&mut at.changed));
        let v = || Press { hot: Some(Hot::Version), ..press(Key::Other) };
        assert!(matches!(key(&mut at, v()), (None, true)));
        assert!(matches!(key(&mut at, Press { held: true, ..press(Key::Other) }), (None, false)));
        assert_eq!(at.note.as_deref(), Some("said"));
        assert!(matches!(key(&mut at, press(Key::Right)), (None, true)));
        assert_eq!((at.note.take(), at.sel), (None, 1));
        // Onto the button, whose own action Enter does; back to the item as it was.
        let tab = || Press { theme: Some(Action::NextAnchor), ..press(Key::Other) };
        assert!(matches!(key(&mut at, tab()), (None, true)));
        assert_eq!((at.focus.as_deref(), at.sel), (Some(&[9][..]), 1));
        assert!(matches!(key(&mut at, press(Key::Boot)), (Some(Choice::Hot(Hot::Help, 1)), false)));
        assert!(matches!(key(&mut at, press(Key::Up)), (None, true)));
        assert_eq!((at.focus.take(), at.sel), (None, 1));
    }

    /// A menu with no command line, the main one too, names no `c`.
    #[test]
    fn commands_hinted_only_with_a_command_line() {
        let says = |back, shell| bind::lines(&bind::MENU.hints(hinted(back, shell)), None).iter().any(|l| l.1 == "C");
        assert_eq!(
            [(false, false), (true, false), (false, true), (true, true)].map(|(b, s)| says(b, s)),
            [false, false, true, true]
        );
    }

    /// Toward what it says, never back in its step; a new step from the start.
    #[test]
    fn a_bar_eased() {
        let bar = |step: &str, part| Bar { step: step.into(), part, ..Default::default() };
        let b = ease(None, bar("Downloading", Some(0.5)), 1.0);
        assert_eq!(b.at, 0.0);
        let b = ease(Some(&b), bar("Downloading", Some(0.5)), 0.1);
        assert!(b.at > 0.0 && b.at < 0.5);
        let b = ease(Some(&b), bar("Downloading", Some(0.5)), 10.0);
        assert_eq!(b.at, 0.5);
        assert_eq!(ease(Some(&b), bar("Downloading", Some(0.3)), 1.0).at, 0.5);
        assert_eq!(ease(Some(&b), bar("Installing", Some(0.9)), 1.0).at, 0.0);
        assert_eq!(ease(Some(&b), bar("Downloading", None), 1.0).at, 0.0);
    }
}
