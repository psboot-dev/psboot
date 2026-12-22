//! Advanced, the plugins' own menus, and the root looked for behind the menu.
use super::hot::{ended, kinds, typed_key};
use super::items::{Found, items, listed};
use super::{Pick, Resume, console, notes, shell, waited};
use crate::{Behind, Place, Plugin, Root, Step, Submenu, log, plugins, themes, ui};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Mutex;

/// A menu of the plugins' items for `place`, headed `title`.
pub(super) fn submenu(place: Place, title: &str) -> Pick {
    let found = items(place);
    if found.is_empty() {
        return Pick::Again;
    }
    let shown: Vec<ui::Item> = found.iter().map(|f| f.item.clone()).collect();
    match ui::choose(ui::Menu { title, entries: &shown, back: true, shell: console().is_some(), ..Default::default() })
    {
        ui::Choice::Boot(i) => found.get(i).map_or(Pick::Again, |f| Pick::Item(f.plugin, place, f.n)),
        ui::Choice::Shell(_) => shell(),
        _ => Pick::Again,
    }
}

/// The plugins' own menus now ([`Plugin::submenu`]), each with its plugin.
pub(crate) fn submenus() -> Vec<(&'static dyn Plugin, Submenu)> {
    plugins().iter().filter_map(|p| p.submenu().map(|m| (*p, m))).collect()
}

/// Advanced's sections: other things to start, and what is done to this computer ([`HERE`]).
const START: &str = "Start something else";
pub(crate) const HERE: &str = "This computer";

/// What an item of Advanced is.
enum Of<'a> {
    Found(&'a Found),
    Own(&'static dyn Plugin, &'a Submenu),
    Theme,
}

/// `all` in their sections, each in the order it is in; with one section there is no heading.
fn sections<T>(mut all: Vec<(ui::Item, T)>) -> (Vec<ui::Item>, Vec<T>) {
    all.sort_by_key(|(i, _)| i.section == HERE);
    let one = all.iter().all(|(i, _)| i.section == HERE) || all.iter().all(|(i, _)| i.section != HERE);
    let head = |i: ui::Item| match (one, i.section.is_empty()) {
        (true, _) => ui::Item { section: String::new(), ..i },
        (false, true) => ui::Item { section: START.into(), ..i },
        (false, false) => i,
    };
    all.into_iter().map(|(i, t)| (head(i), t)).unzip()
}

/// Advanced: what the plugins put there, then the items of their own menus: the menu does not change as they
/// come. Theme is last, when a theme is installed.
pub(super) fn advanced(roots: &[Root]) -> Pick {
    let (found, own) = (items(Place::Advanced), submenus());
    let theme = themes::offered().then(|| (themes::item(), Of::Theme));
    let all = found.iter().map(|f| (f.item.clone(), Of::Found(f)));
    let all = all.chain(own.iter().map(|(p, m)| (m.item.clone(), Of::Own(*p, m)))).chain(theme);
    let (shown, of) = sections(all.collect());
    match ui::choose(ui::Menu {
        title: "Advanced",
        entries: &shown,
        back: true,
        shell: console().is_some(),
        ..Default::default()
    }) {
        ui::Choice::Boot(i) => match of.get(i) {
            Some(Of::Found(f)) => Pick::Item(f.plugin, Place::Advanced, f.n),
            Some(Of::Own(p, m)) => opened(*p, m, roots, None),
            Some(Of::Theme) => {
                themes::picker(console().is_some());
                Pick::Again
            }
            None => Pick::Again,
        },
        ui::Choice::Shell(_) => shell(),
        _ => Pick::Again,
    }
}

/// The root looked for behind the menu ([`behind`]), and the one that came there.
static BEHIND: Mutex<Option<Behind>> = Mutex::new(None);
pub(super) static CAME: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The menu has no root to boot yet: `b` looks for one each second while a menu with news is up. Before anything
/// was pressed in the menu, one that comes ends it ([`Ended::Came`]); after, its entries are in it.
pub(crate) fn behind(b: Behind) {
    *BEHIND.lock().unwrap() = Some(b);
}

/// Whether the root is looked for behind the menu.
pub(crate) fn looking() -> bool {
    BEHIND.lock().unwrap().is_some()
}

/// The root still looked for, which no menu came up to look behind.
pub(crate) fn take_behind() -> Option<Behind> {
    BEHIND.lock().unwrap().take()
}

/// A look for the root behind the menu: whether it came. At the end of the wait the log says there is none.
pub(crate) fn looked() -> bool {
    let mut behind = BEHIND.lock().unwrap();
    let Some(b) = behind.as_mut() else { return false };
    match b.step() {
        Step::Looked(Some(dev)) => {
            *behind = None;
            *CAME.lock().unwrap() = Some(dev);
            true
        }
        Step::Over => {
            let why = b.over();
            log!("{why}: nothing boots by itself");
            *behind = None;
            false
        }
        Step::Looked(None) | Step::Later => false,
    }
}

/// Asked each second while a menu is up: whether roots came, which it keeps in `late`, or the root looked for
/// behind it ([`behind`]).
pub(crate) fn came(late: &RefCell<Vec<Root>>) -> bool {
    late.borrow_mut().extend(plugins().iter().flat_map(|p| p.late()));
    looked() || !late.borrow().is_empty()
}

/// Plugin `p`'s own menu `m`: the entries of the roots behind it, then the plugins' items for it.
pub(super) fn opened(p: &dyn Plugin, m: &Submenu, roots: &[Root], secs: Option<u64>) -> Pick {
    let (mut shown, at) = listed(roots.iter().filter(|r| p.behind(r)));
    let place = Place::Menu(m.id);
    let more = items(place);
    shown.extend(more.iter().map(|m| m.item.clone()));
    log!("{}: {} entries", m.item.title, at.len());
    let late = RefCell::new(vec![]);
    let news = || came(&late);
    let kinds = kinds(&shown, &at);
    let hot = |h, sel| typed_key(h, sel, &at, &kinds);
    match ui::choose(ui::Menu {
        title: &m.item.title,
        entries: &shown,
        secs: secs.filter(|_| !at.is_empty()),
        notes: &notes,
        back: true,
        shell: console().is_some(),
        news: &news,
        hot: &hot,
        ..Default::default()
    }) {
        ui::Choice::Hot(h, i) => ended(h, Resume { picked: Some(i), secs: None, menu: Some(m.id), touched: true }, &at),
        ui::Choice::News(_, left, touched) => {
            Pick::More(late.into_inner(), Resume { picked: None, secs: left, menu: Some(m.id), touched })
        }
        ui::Choice::Waited(i) if i < at.len() => waited(at.get(i)),
        ui::Choice::Boot(i) | ui::Choice::Waited(i) => match (at.get(i), more.get(i.saturating_sub(at.len()))) {
            (Some(a), _) => Pick::Entry(a.clone()),
            (None, Some(m)) => Pick::Item(m.plugin, place, m.n),
            (None, None) => Pick::Again,
        },
        ui::Choice::Edit(i) => at.get(i).map_or(Pick::Again, |a| Pick::Edit(a.clone())),
        ui::Choice::Shell(_) => shell(),
        _ => Pick::Again,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advanced_in_two_sections() {
        let item = |title: &str, section: &str| {
            (ui::Item { title: title.into(), section: section.into(), ..Default::default() }, title.to_string())
        };
        let (shown, of) =
            sections(vec![item("Install", HERE), item("Files", ""), item("Theme", HERE), item("Net", "")]);
        assert_eq!(of, ["Files", "Net", "Install", "Theme"]);
        assert_eq!(shown.iter().map(|i| i.section.as_str()).collect::<Vec<_>>(), [START, START, HERE, HERE]);
        for one in ["", HERE] {
            let (shown, _) = sections(vec![item("a", one), item("b", one)]);
            assert!(shown.iter().all(|i| i.section.is_empty()));
        }
    }
}
