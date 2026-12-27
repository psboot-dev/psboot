//! Advanced, Settings, the plugins' own menus, and the root looked for behind the menu.
use super::hot::{ended, keys_page, kinds, typed_key};
use super::items::{Found, items, listed};
use super::{Pick, Resume, Row, SETTINGS, console, notes, shell, waited};
use crate::{Behind, Picked, Place, Plugin, Root, Step, Submenu, log, plugins, themes, ui};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Mutex;

/// A menu of the plugins' items for `place`, headed `title`.
fn submenu(place: Place, title: &str) -> Pick {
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

/// What an item of Advanced is.
enum Of {
    Found(Found),
    Own(&'static dyn Plugin, Submenu),
    Settings,
    Power,
}

/// Advanced's items: each plugin's, then its own menu, in the plugins' order; Settings and Power last.
fn advanced_items() -> (Vec<ui::Item>, Vec<Of>) {
    let (mut found, mut own) = (items(Place::Advanced), submenus());
    let mut all = vec![];
    for p in plugins() {
        let its = found.extract_if(.., |f| f.plugin.name() == p.name());
        all.extend(its.map(|f| (f.item.clone(), Of::Found(f))));
        let its = own.extract_if(.., |(o, _)| o.name() == p.name());
        all.extend(its.map(|(p, m)| (m.item.clone(), Of::Own(p, m))));
    }
    let own = |icon, title: &str| ui::Item {
        title: title.into(),
        look: ui::Look::system(icon, title, ui::accent::SYSTEM),
        ..Default::default()
    };
    all.push((own("advanced", "Settings"), Of::Settings));
    if !items(Place::Power).is_empty() {
        all.push((own("power", "Power"), Of::Power));
    }
    all.into_iter().unzip()
}

impl Of {
    fn row(&self) -> Option<Row> {
        match self {
            Of::Found(f) => Some((f.plugin.name(), Some(f.n))),
            Of::Own(_, m) => Some((m.id, None)),
            Of::Settings | Of::Power => None,
        }
    }
}

/// Advanced on row `at`, else its first, until something in it is picked or Esc; back in it from the menus it opens.
pub(super) fn advanced(roots: &[Root], mut at: Option<Row>) -> Pick {
    let mut default = 0;
    loop {
        let (shown, mut of) = advanced_items();
        if let Some(at) = at.take() {
            default = of.iter().position(|o| o.row() == Some(at)).unwrap_or(0);
        }
        let menu = ui::Menu {
            title: "Advanced",
            entries: &shown,
            default,
            back: true,
            shell: console().is_some(),
            ..Default::default()
        };
        let i = match ui::choose(menu) {
            ui::Choice::Boot(i) if i < of.len() => i,
            ui::Choice::Shell(_) => return shell(),
            _ => return Pick::Again,
        };
        match of.swap_remove(i) {
            Of::Found(f) => return Pick::Item(f.plugin, Place::Advanced, f.n),
            Of::Own(p, m) => match opened(p, &m, roots, None) {
                Pick::Again => default = i,
                picked => return picked,
            },
            Of::Settings => match settings() {
                Picked::Nothing => default = i,
                done => return Pick::Done(done),
            },
            Of::Power => match submenu(Place::Power, "Power") {
                Pick::Again => default = i,
                picked => return picked,
            },
        }
    }
}

/// What an item of Settings is.
enum Set {
    Found(Found, Place),
    Theme,
    Keys,
}

type Setting = (ui::Item, Set);

/// The corner's icons, Theme when a theme is installed, what the plugins put in [`SETTINGS`], and the menu's keys.
fn settings_items() -> Vec<Setting> {
    let corner = items(Place::Corner).into_iter().map(|f| (row(&f.item), Set::Found(f, Place::Corner)));
    let own = items(SETTINGS).into_iter().map(|f| (f.item.clone(), Set::Found(f, SETTINGS)));
    corner
        .chain(themes::offered().then(|| (themes::item(), Set::Theme)))
        .chain(own)
        .chain([(keys(), Set::Keys)])
        .collect()
}

fn keys() -> ui::Item {
    ui::Item {
        title: "Keys".into(),
        root: "What each key does in the boot menu".into(),
        look: ui::Look::system("file", "Keys", ui::accent::SYSTEM),
        ..Default::default()
    }
}

/// A corner icon as a row: what it says of itself, at the end.
fn row(i: &ui::Item) -> ui::Item {
    let i = i.clone();
    ui::Item { value: i.root, root: String::new(), tool: false, off: false, ..i }
}

/// Settings, until Esc or an item changed what there is to boot.
fn settings() -> Picked {
    log!("Settings");
    let mut default = 0;
    loop {
        let all = settings_items();
        let shown: Vec<ui::Item> = all.iter().map(|s| s.0.clone()).collect();
        let said = |i: &ui::Item| (i.title.clone(), i.value.clone());
        let news = || !settings_items().iter().map(|s| said(&s.0)).eq(shown.iter().map(said));
        let menu = ui::Menu {
            title: "Settings",
            entries: &shown,
            default,
            back: true,
            shell: console().is_some(),
            notes: &notes,
            news: &news,
            ..Default::default()
        };
        match ui::choose(menu) {
            ui::Choice::News(i, ..) => default = i,
            ui::Choice::Boot(i) => {
                default = i;
                match all.get(i) {
                    Some((_, Set::Found(f, place))) => match f.plugin.picked(*place, f.n) {
                        Picked::Nothing => {}
                        done => return done,
                    },
                    Some((_, Set::Theme)) => themes::picker(console().is_some()),
                    Some((_, Set::Keys)) => keys_page(),
                    None => return Picked::Nothing,
                }
            }
            ui::Choice::Shell(i) => {
                default = i;
                shell();
            }
            _ => return Picked::Nothing,
        }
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

/// The notes in plugin `p`'s own menu.
pub(crate) fn notes_in(p: &dyn Plugin) -> Vec<String> {
    notes().into_iter().chain(p.note()).collect()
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
    let notes = || notes_in(p);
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
        ui::Choice::Hot(h, i) => {
            ended(h, Resume { picked: Some(i), menu: Some(m.id), touched: true, ..Default::default() }, &at)
        }
        ui::Choice::News(_, left, touched) => {
            Pick::More(late.into_inner(), Resume { secs: left, menu: Some(m.id), touched, ..Default::default() })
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
    fn a_corner_icon_as_a_row() {
        let wifi = ui::Item { title: "Wi-Fi".into(), root: "Home".into(), tool: true, off: true, ..Default::default() };
        let r = row(&wifi);
        assert_eq!((r.value.as_str(), r.root.as_str(), r.tool, r.off), ("Home", "", false, false));
    }
}
