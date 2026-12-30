//! The boot menu: the roots' entries, the plugins' items, Advanced and the plugins' own menus, and an entry's
//! editor.
use crate::boot::Edited;
use crate::open::{self, Asked, Open};
use crate::search::SETTLED;
use crate::{
    Opts, Picked, Place, Plugin, Root, Want, bli, bls, disk, each, keys, log, modules, plugins, policy, scratch,
    themes, title, ui,
};
use psboot_formats::loader::SIGNED_ONLY;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Once;

/// The place of the plugins' items in Settings, after the corner's icons.
pub(crate) const SETTINGS: Place = Place::Menu("settings");
/// The heading there of what connects psboot to something.
pub(crate) const LINKS: &str = "Connections";

/// An entry in the menu: its root, its file as [`bls::loader_id`] names it, and why to ask before it boots.
#[derive(Clone, Default)]
pub(crate) struct At {
    dev: PathBuf,
    name: String,
    /// psboot's id: two entries may have one systemd-boot name.
    id: String,
    title: String,
    version: String,
    system: Option<disk::System>,
    pub(crate) why: Option<String>,
    /// Why it cannot start: it is grey.
    off: Option<&'static str>,
    /// An EFI program that is not Linux.
    program: bool,
    look: ui::Look,
}

enum Pick {
    Entry(At),
    /// The same, to change first.
    Edit(At),
    /// The same, started the way of the plugin's [`Plugin::variants`] of this number.
    Variant(At, &'static dyn Plugin, usize),
    Item(Found, Place),
    /// An item picked in Settings brought this.
    Done(Picked),
    /// Roots that came while the menu was up.
    More(Vec<Root>, Resume),
    Again,
}

/// How the menu shows again.
#[derive(Default)]
struct Resume {
    /// The entry picked when it was left.
    picked: Option<usize>,
    /// The seconds left of the countdown; none: no countdown.
    secs: Option<u64>,
    /// The plugin's own menu of this id was up.
    menu: Option<&'static str>,
    /// Something was pressed in it.
    touched: bool,
    /// Advanced was up, on this row of it.
    advanced: Option<Row>,
    /// The first entry that a new look at the drives brought, or psboot-stub's menu was on, by its root and its id: to
    /// start on.
    fresh: Option<(PathBuf, String)>,
    /// psboot-stub's menu was on the item of this id: to start on.
    item: Option<String>,
}

/// What a row of Advanced is known by: the plugin's name and its item's number, or a plugin's own menu's id.
type Row = (&'static str, Option<usize>);

/// The entry to boot, picked in the menu and found again on its root, now on /mnt.
pub(crate) struct Chosen {
    pub dev: PathBuf,
    pub list: Vec<(PathBuf, bls::Entry)>,
    pub at: usize,
    pub edited: Option<Edited>,
    /// To start a plugin's way ([`Plugin::variant`]).
    pub varied: bool,
    /// How it looks in the menu, with one or not: its icon is the picture to the kexec.
    pub look: Option<ui::Look>,
}

/// A plugin's command line ([`Plugin::console`]), unless the [`crate::Policy`](crate::opts::Policy) says none.
pub(crate) fn console() -> Option<fn()> {
    plugins().iter().find_map(|p| p.console()).filter(|_| policy().console)
}

fn shell() -> Pick {
    if let Some(open) = console() {
        open();
    }
    Pick::Again
}

/// The seconds went by: the configuration's choice, not asked about.
fn waited(a: Option<&At>) -> Pick {
    a.map_or(Pick::Again, |a| Pick::Entry(At { why: None, ..a.clone() }))
}

fn picked(a: Option<&At>) -> Pick {
    a.map_or(Pick::Again, |a| Pick::Entry(a.clone()))
}

pub(crate) fn notes() -> Vec<String> {
    let locked = policy().locked.then(|| SIGNED_ONLY.to_string());
    let tpm = crate::measure::no_driver().then(|| "TPM: no driver for it, nothing is measured".to_string());
    // That no root is there, or is still looked for behind the menu, is in the log alone.
    #[cfg(feature = "plugins")]
    let plugins = crate::plugins::notes();
    #[cfg(not(feature = "plugins"))]
    let plugins: Vec<String> = vec![];
    #[cfg(all(feature = "plugins", feature = "wifi"))]
    let wifi = crate::wifi::note().filter(|_| !plugins.iter().any(|n| n.starts_with(&crate::network::psb("wifi"))));
    #[cfg(not(all(feature = "plugins", feature = "wifi")))]
    let wifi = None;
    locked.into_iter().chain(tpm).chain(wifi).chain(plugins).chain(crate::keep::note()).collect()
}

/// Asks before an entry that is not to be trusted boots; says why one that cannot start does not.
fn sure(a: &At) -> bool {
    if let Some(why) = a.off {
        ui::tell(title(), &format!("Cannot start {}", a.title), &format!("An EFI program that is not Linux {why}."));
        return false;
    }
    a.why.as_ref().is_none_or(|why| ui::confirm(title(), &format!("Boot {}?", a.title), why))
}

/// The boot menu, starting on the first of `wants` there is, an entry ([`looked_in`]) or an item after the
/// entries, else on that root's first. With what it picks, the place in it of what was picked, to start on when it
/// shows again.
fn menu(
    roots: &[Root],
    dev: Option<&Path>,
    wants: &[Want],
    mut r: Resume,
    held: Option<ui::Hot>,
) -> (Pick, Option<usize>) {
    let menus = submenus();
    let behind = |x: &Root| menus.iter().find(|(p, _)| p.behind(x));
    let own = || roots.iter().filter(|x| behind(x).is_none());
    let (rows, all) = listed(own());
    let more = items(Place::Entries);
    // The root to boot is behind a plugin's own menu: the countdown is there.
    let there = roots.iter().filter(|x| Some(x.dev.as_path()) == dev).find_map(behind);
    let up = menus.iter().find(|(_, m)| r.menu == Some(m.id));
    if let Some((p, m)) = up.or(there.filter(|_| r.secs.is_some() && r.picked.is_none())) {
        match opened(*p, m, roots, r.secs) {
            Pick::Again if up.is_some() => r.advanced = Some((m.id, None)),
            pick => return (pick, None),
        }
    }
    let new = r.fresh.and_then(|(dev, id)| all.iter().position(|a| a.dev == dev && a.id == id));
    let on = r.item.map(|name| Want { name, good: false, once: false });
    // Also where no root is to boot, which `start_on` needs.
    let item = on.as_ref().and_then(|w| more.iter().position(|m| m.item.id == w.name));
    let wants: Vec<Want> = on.into_iter().chain(wants.iter().cloned()).collect();
    let start = dev
        .filter(|_| there.is_none())
        .and_then(|dev| start_on(&own().collect::<Vec<_>>(), roots, dev, &wants, rows.len()));
    let start = new.or(start).or(item.map(|k| rows.len() + k));
    let groups = grouped(&all, start.unwrap_or(0));
    let at: Vec<At> = groups.iter().map(|g| all[g.head].clone()).collect();
    let entries = groups.len();
    let mut shown: Vec<ui::Item> = groups.iter().map(|g| versions::item(g, &rows, &all)).collect();
    shown.extend(more.iter().map(|m| m.item.clone()));
    let default = match (there.is_some() && new.is_none(), start) {
        (true, _) => shown.len(),
        (false, None) => 0,
        (false, Some(i)) => groups.iter().position(|g| g.all.contains(&i)).unwrap_or(entries + i - rows.len()),
    };
    shown.push(advanced_item());
    if r.advanced.is_some() {
        return (advanced(roots, r.advanced), Some(shown.len() - 1));
    }
    let late = RefCell::new(vec![]);
    let tools = || items(Place::Corner).into_iter().map(|f| f.item).collect();
    let news = || came(&late);
    let kinds = kinds(&shown, &at);
    let hot = |h, sel| typed_key(h, sel, &at, &more, &kinds);
    // As in systemd-boot, the one an entry's own key held for the hidden menu stands for boots; else the menu shows.
    if let Some(i) = held.and_then(|h| ui::shortcut(h, default, &kinds[..entries + more.len()])) {
        match (at.get(i), more.get(i.wrapping_sub(entries))) {
            (Some(a), _) => return (picked(Some(a)), Some(i)),
            (None, Some(m)) => return (Pick::Item(m.clone(), Place::Entries), Some(i)),
            _ => {}
        }
    }
    let choice = ui::choose(ui::Menu {
        title: title(),
        entries: &shown,
        row: true,
        tools: &tools,
        default: r.picked.filter(|_| new.is_none()).unwrap_or(default),
        // None for a default that is not in the menu.
        secs: r.secs.filter(|_| entries > 0 && (start.is_some() || there.is_some())),
        notes: &notes,
        back: false,
        shell: console().is_some(),
        news: &news,
        hot: &hot,
        ..Default::default()
    });
    let last = match choice {
        ui::Choice::Boot(i)
        | ui::Choice::Waited(i)
        | ui::Choice::Edit(i)
        | ui::Choice::More(i)
        | ui::Choice::Hot(_, i)
        | ui::Choice::Shell(i) => Some(i),
        ui::Choice::News(..) | ui::Choice::Back => None,
    };
    let pick = match choice {
        ui::Choice::More(i) => {
            groups.get(i).map_or(Pick::Again, |g| versions::pick(g, i, &shown[i].title, &rows, &all))
        }
        // The status page is of every entry.
        ui::Choice::Hot(h, i) => ended(h, Resume { picked: Some(i), touched: true, ..Default::default() }, &all),
        _ => in_menu(choice, roots, &at, &more, late.into_inner()),
    };
    (pick, last)
}

/// The item the menu starts on for root `dev`, the `entries` of `shown` before the plugins' items: the first of
/// `wants` there is, else its default; None where it is not shown.
pub(crate) fn start_on(shown: &[&Root], roots: &[Root], dev: &Path, wants: &[Want], entries: usize) -> Option<usize> {
    let before = |d: &Path| shown.iter().take_while(|x| x.dev != d).map(|x| x.entries.len()).sum::<usize>();
    let at = match spot(&looked_in(roots, dev), wants) {
        Some(Spot::Item(Place::Entries, k)) => return Some(entries + k),
        Some(Spot::Entry(r, n)) => before(&r.dev) + n,
        _ => before(dev) + shown.iter().find(|x| x.dev == dev)?.default,
    };
    Some(at.min(entries.saturating_sub(1)))
}

/// What `choice` in the boot menu picks: its entries at `at`, then the plugins' items `more`, then Advanced;
/// `late` the roots that came while it was up.
fn in_menu(choice: ui::Choice, roots: &[Root], at: &[At], more: &[Found], late: Vec<Root>) -> Pick {
    let entries = at.len();
    match choice {
        ui::Choice::News(i, left, touched) => {
            Pick::More(late, Resume { picked: (i < entries).then_some(i), secs: left, touched, ..Default::default() })
        }
        ui::Choice::Boot(i) if i < entries => picked(at.get(i)),
        ui::Choice::Waited(i) if i < entries => waited(at.get(i)),
        ui::Choice::Boot(i) | ui::Choice::Waited(i) => match more.get(i - entries) {
            Some(m) => Pick::Item(m.clone(), Place::Entries),
            None => {
                log!("Advanced");
                advanced(roots, None)
            }
        },
        ui::Choice::Edit(i) => at.get(i).map_or(Pick::Again, |a| Pick::Edit(a.clone())),
        ui::Choice::Shell(_) => shell(),
        ui::Choice::Back | ui::Choice::More(_) | ui::Choice::Hot(..) => Pick::Again,
    }
}

/// What to boot or start on, the first of them there is: what psboot-stub's menu has booted, alone; else
/// LoaderEntrySysFail after a failure of the firmware, psboot.entry= or LoaderEntryOneShot, then the preferred and
/// default entries ([`bli::apply`]).
pub(crate) fn wanted(o: &Opts) -> Vec<Want> {
    if let Some(w) = open::picked() {
        return vec![w];
    }
    let entry = o.entry.clone().map(|name| Want { name, good: false, once: o.once });
    bli::sysfail().into_iter().chain(entry).chain(o.default.iter().cloned()).collect()
}

/// How the menu ended.
pub(crate) enum Ended {
    Chosen(Chosen),
    /// The root looked for behind it came before anything was pressed in it.
    Came(PathBuf),
    /// No screen.
    Gone,
}

/// The menu on `screen` until an entry is picked and found again. `o` is read again after each item, for what
/// the command line's `set` changed. `held`: an entry's own key held for the hidden menu.
pub(crate) fn choose(
    screen: &mut ui::Screen,
    o: &mut Opts,
    roots: &mut Vec<Root>,
    dev: Option<&Path>,
    args: &[String],
    mut held: Option<ui::Hot>,
) -> Ended {
    let again = Path::new(scratch::AGAIN).exists();
    let mut open = open::first();
    let mut resume = Resume { secs: start(o, roots, dev), ..Default::default() };
    logos::cached(roots);
    let mut want = wanted(o);
    let mut touched = false;
    while screen.up() {
        roots.extend(plugins().iter().flat_map(|p| p.late()));
        let first = open.take().and_then(|open| opening(open, roots, &mut resume));
        let (pick, last) = match first {
            Some(pick) => (pick, None),
            None => menu(roots, dev, &want, std::mem::take(&mut resume), held.take()),
        };
        match pick {
            Pick::More(more, r) => {
                roots.extend(more);
                touched |= r.touched;
                resume = r;
                let came = CAME.lock().unwrap().take();
                match came {
                    Some(dev) if !touched => {
                        log!("{} came behind the menu, nothing pressed in it: on as if found in time", dev.display());
                        // The menu that may come next is not one shown again: it has its countdown.
                        if !again {
                            fs::remove_file(scratch::AGAIN).ok();
                        }
                        ui::let_go();
                        return Ended::Came(dev);
                    }
                    Some(dev) => {
                        log!("{} came behind the menu: its entries are in it", dev.display());
                        item_picked(roots, Picked::Rescan);
                    }
                    None => {}
                }
                continue;
            }
            Pick::Entry(a) => {
                if sure(&a)
                    && let Some(c) = found(&a, None)
                {
                    return Ended::Chosen(c);
                }
            }
            Pick::Edit(a) => {
                if let Some(edited) = edit(o, args, &a).filter(|_| sure(&a))
                    && let Some(c) = found(&a, Some(edited))
                {
                    return Ended::Chosen(c);
                }
            }
            Pick::Variant(a, p, v) => {
                if sure(&a)
                    && let Some(c) = found(&a, None)
                {
                    let (conf, e) = &c.list[c.at];
                    match p.variant(v, &c.dev, conf, e, args) {
                        Ok(()) => return Ended::Chosen(Chosen { varied: true, ..c }),
                        Err(e) => {
                            disk::umount(psboot_rt::MNT_C);
                            log!("{}: {e}", a.title);
                            ui::tell(title(), &format!("Cannot boot {}", a.title), &e);
                        }
                    }
                }
            }
            Pick::Item(f, place) => {
                if place == Place::Entries {
                    restart_look(&f);
                }
                // Back in a plugin's own menu after an item of it.
                resume.menu = if let Place::Menu(id) = place { Some(id) } else { None };
                let before = seen(roots);
                let what = f.plugin.picked(place, f.n);
                if place == Place::Advanced && matches!(what, Picked::Nothing) {
                    resume.advanced = Some((f.plugin.name(), Some(f.n)));
                }
                let looked = matches!(what, Picked::Rescan);
                item_picked(roots, what);
                if looked {
                    resume.fresh = fresh(&before, roots);
                }
            }
            Pick::Done(what) => item_picked(roots, what),
            Pick::Again => {}
        }
        // Back in the menu, on what was picked in it.
        resume.picked = resume.picked.or(last);
        touched = true;
        *o = crate::opts();
        bli::apply(o);
        want = wanted(o);
    }
    Ended::Gone
}

/// What `open` picks as if in the menu; none for the menu, as `r` has it: on what psboot-stub's was on.
fn opening(Asked { open, part, id }: Asked, roots: &mut Vec<Root>, r: &mut Resume) -> Option<Pick> {
    log!("the menu goes on from psboot-stub's: {open:?}");
    let node = || part.as_deref().and_then(disk::node);
    let entry = |roots: &[Root], dev: Option<PathBuf>| {
        let (_, all) = listed(roots.iter().filter(|x| Some(&x.dev) == dev.as_ref()));
        all.into_iter().find(|a| a.name == id)
    };
    if !matches!(open, Open::Edit | Open::Advanced) {
        r.fresh = entry(roots, node()).map(|a| (a.dev, a.id));
        r.item = part.is_none().then(|| id.clone());
    }
    match open {
        Open::Edit => {
            let dev = node().or_else(|| {
                modules::settle(SETTLED);
                node()
            });
            if !roots.iter().any(|x| Some(&x.dev) == dev.as_ref()) {
                item_picked(roots, Picked::Rescan);
            }
            let entry = entry(roots, dev);
            r.fresh = entry.as_ref().map(|a| (a.dev.clone(), a.id.clone()));
            if entry.is_none() {
                let on = part.map(|on| format!(" on {on}")).unwrap_or_default();
                ui::tell(title(), &format!("Cannot edit {id}"), &format!("psboot's Linux does not find it{on}."));
            }
            return entry.map(Pick::Edit);
        }
        Open::Unlock => {
            let f = items(Place::Entries).into_iter().find(|f| f.plugin.name() == "volumes" && !f.item.off)?;
            return Some(Pick::Item(f, Place::Entries));
        }
        // No row's name: its first.
        Open::Advanced => r.advanced = Some(("", None)),
        Open::Shell => return Some(shell()),
        Open::Themes => themes::picker(),
        Open::Menu => {}
        Open::Boot => {
            if let Some(why) = open::gone() {
                ui::tell(title(), &format!("Cannot boot {id}"), why);
            }
        }
    }
    None
}

/// The firmware told of the roots, the plugins started, and the keys' timeout set: the menu's countdown, if any.
fn start(o: &Opts, roots: &[Root], dev: Option<&Path>) -> Option<u64> {
    let mut devs: Vec<PathBuf> = dev.into_iter().map(Path::to_path_buf).collect();
    devs.extend(roots.iter().map(|r| r.dev.clone()).filter(|d| Some(d.as_path()) != dev));
    psboot_core::firmware::from(&devs);
    // Once, also when the root came behind a menu and another starts.
    static STARTED: Once = Once::new();
    STARTED.call_once(|| each(|p| p.start()));
    // Back from the shell, or no root to boot: no countdown.
    let again = Path::new(scratch::AGAIN).exists();
    fs::write(scratch::AGAIN, "").ok();
    // A hidden menu a key brought: its timeout is still systemd-boot's 0, for t and T.
    keys::start(if o.hidden { 0 } else { o.menu_secs() });
    (!again && dev.is_some()).then(|| o.menu_secs()).filter(|&s| s != bli::FOREVER)
}

/// What tells each entry of `roots` from one that an install put in its place: its root's name and device, its id,
/// title and version.
fn seen(roots: &[Root]) -> Vec<[String; 5]> {
    let of = |r: &Root, e: &disk::Choice| {
        [r.spec.clone(), r.dev.display().to_string(), e.id.clone(), e.title.clone(), e.version.clone()]
    };
    roots.iter().flat_map(|r| r.entries.iter().map(move |e| of(r, e))).collect()
}

/// The first entry of `roots` that was not there `before`: its root and its id.
fn fresh(before: &[[String; 5]], roots: &[Root]) -> Option<(PathBuf, String)> {
    let new = seen(roots).into_iter().find(|e| !before.contains(e));
    new.map(|[_, dev, id, ..]| (dev.into(), id))
}

/// `roots` after a plugin's item gave `what`.
fn item_picked(roots: &mut Vec<Root>, what: Picked) {
    match what {
        // One that came again takes the place of the one before.
        Picked::Roots(r) => {
            roots.retain(|old| !r.iter().any(|new| new.dev == old.dev));
            roots.extend(r);
        }
        Picked::Rescan => {
            let others: Vec<_> = std::mem::take(roots).into_iter().filter(|r| r.kind() == disk::Kind::Dir).collect();
            *roots = crate::scan();
            logos::cached(roots);
            roots.extend(others);
        }
        Picked::Nothing => {}
    }
}

/// The entry `a` names, on its root now on /mnt; None, and a note, when it is no longer there.
fn found(a: &At, edited: Option<Edited>) -> Option<Chosen> {
    match crate::entry_on(&a.dev, &a.name, &a.id) {
        Ok((list, at)) => {
            Some(Chosen { dev: a.dev.clone(), list, at, edited, varied: false, look: Some(a.look.clone()) })
        }
        Err(e) => {
            log!("{e}");
            ui::tell(title(), &format!("Cannot boot {}", a.title), &e);
            None
        }
    }
}

mod editor;
mod hot;
mod items;
mod logos;
mod settings;
mod submenu;
mod versions;
use editor::edit;
use hot::{ended, kinds, typed_key};
use items::{Found, Spot, advanced_item, looked_in, restart_look, spot};
pub(crate) use items::{entry_at, first_of, item_ids, look_of, pick_item, place, root_with, there};
pub(crate) use items::{items, listed};
#[cfg(test)]
pub(crate) use submenu::looked;
#[cfg(test)]
pub(crate) use submenu::notes_in;
use submenu::{CAME, advanced, opened};
pub(crate) use submenu::{behind, came, looking, submenus, take_behind};
use ui::grouped;
#[cfg(test)]
pub(crate) use versions::item;

#[cfg(test)]
mod tests {
    use super::items::restarts_into;
    use super::*;
    use ui::{Os, Role};

    fn item(id: &str, role: Role, os: Os) -> ui::Item {
        ui::Item { id: id.into(), role, os, ..Default::default() }
    }

    /// `w`, `a` and `s`, and what psboot restarts into, go by what an item says it is, whatever its id.
    #[test]
    fn kinds_by_role_and_system() {
        let of = |role, os| item("x", role, os);
        let list = [
            of(Role::None, Os::Linux),
            of(Role::None, Os::Windows),
            of(Role::None, Os::MacOs),
            of(Role::Shell, Os::None),
            of(Role::Restart, Os::None),
            item("auto-windows", Role::None, Os::None),
        ];
        assert_eq!(list.iter().map(ui::kind).collect::<String>(), "lwas  ");
        assert_eq!(list.iter().map(|i| restarts_into(i) as u8).collect::<Vec<_>>(), [0, 1, 1, 0, 0, 0]);
    }

    /// An install over the same partition leaves the device and often the entry's id as they were.
    #[test]
    fn an_entry_that_an_install_brought() {
        let root = |spec: &str, ids: &[&str]| Root {
            dev: "/dev/sda3".into(),
            spec: spec.into(),
            name: String::new(),
            entries: ids.iter().map(|id| disk::Choice { id: id.to_string(), ..choice("Fedora", false) }).collect(),
            default: 0,
        };
        let new = |after: &[Root]| fresh(&seen(&[root("UUID=1", &["a", "b"])]), after).map(|f| f.1);
        assert_eq!(new(&[root("UUID=1", &["a", "b"])]), None);
        assert_eq!(new(&[root("UUID=1", &["b"])]), None);
        assert_eq!(new(&[root("UUID=1", &["b", "c", "d"])]), Some("c".into()));
        assert_eq!(new(&[root("UUID=2", &["a"])]), Some("a".into()));
    }

    /// An item has no partition: psboot-stub names it by its id alone.
    #[test]
    fn the_item_the_stubs_menu_was_on() {
        let on = |part: Option<&str>| {
            let mut r = Resume::default();
            let asked = Asked { open: Open::Menu, part: part.map(String::from), id: "auto-windows".into() };
            assert!(opening(asked, &mut vec![], &mut r).is_none());
            r.item
        };
        assert_eq!([on(None), on(Some("PARTUUID=0"))], [Some("auto-windows".to_string()), None]);
    }

    fn choice(name: &str, bad: bool) -> disk::Choice {
        disk::Choice { id: format!("id-{name}"), name: name.into(), title: name.into(), bad, ..Default::default() }
    }

    fn root(dev: &str, entries: &[&str]) -> Root {
        let entries = entries.iter().map(|n| choice(n, false)).collect();
        Root { dev: dev.into(), spec: String::new(), name: String::new(), entries, default: 0 }
    }

    /// An XBOOTLDR and the ESP of psboot's disk, another disk and a network's, as the scan has them; the nodes are
    /// any that are there.
    #[test]
    fn the_entry_wanted_on_another_root() {
        let (esp, boot, other, net) = ("/dev/null", "/dev/zero", "/dev/full", "/tmp");
        let roots = [
            root(esp, &["uki.efi", "both.conf"]),
            root(boot, &["a.conf", "both.conf"]),
            root(other, &["uki.efi", "far.conf", "a.conf"]),
            root(net, &["net.conf"]),
        ];
        let w = |names: &[&str]| -> Vec<Want> {
            names.iter().map(|n| Want { name: n.to_string(), good: false, once: false }).collect()
        };
        let at = |dev: &str, names: &[&str]| {
            let shown: Vec<&Root> = roots.iter().collect();
            let (dev, wants) = (Path::new(dev), w(names));
            (root_with(&roots, dev, &wants), start_on(&shown, &roots, dev, &wants, 8).unwrap())
        };
        let on = |dev: &str, n: usize| (PathBuf::from(dev), n);
        assert_eq!(at(boot, &["both.conf"]), on(boot, 3), "the default root's own first");
        assert_eq!(at(boot, &["uki.efi"]), on(esp, 0), "then psboot's own disk");
        assert_eq!(at(boot, &["far.conf"]), on(other, 5), "then another");
        assert_eq!(at(boot, &["uki.efi", "a.conf"]), on(esp, 0), "asked for once, before the default one");
        assert_eq!(at(boot, &["gone.conf", "a*"]), on(boot, 2));
        // Nowhere, or only on what is no disk: the default root's first.
        assert_eq!(at(boot, &["gone.conf"]), on(boot, 2));
        assert_eq!(at(boot, &["net.conf"]), on(boot, 2));
        // What psboot-stub's menu has booted: on its partition alone, by its very name.
        let is = |dev: &str, name: &str, on| there(&roots, Path::new(dev), &w(&[name])[0], on);
        assert_eq!([is(boot, "a.conf", true), is(boot, "far.conf", true), is(boot, "a*", true)], [true, false, false]);
        assert_eq!([is(boot, "far.conf", false), is(boot, "gone.conf", false)], [true, false]);
        // The one GRUB would start there.
        let saved = [Root { default: 2, ..root(boot, &["a.conf", "b.conf", "c.conf"]) }];
        let on_it = |names: &[&str]| start_on(&[&saved[0]], &saved, Path::new(boot), &w(names), 3).unwrap();
        assert_eq!([on_it(&[]), on_it(&["gone.conf"]), on_it(&["b.conf"])], [2, 2, 1]);
        let unseen = start_on(&[&saved[0]], &saved, Path::new(other), &[], 3);
        assert_eq!(unseen, None, "the default root is not in the menu");
        // A root that is no disk is left for no disk's entry.
        assert_eq!(at(net, &["a.conf"]), on(net, 7));
    }

    /// B and O find the items of Power by their roles.
    #[test]
    fn restart_and_shut_down_keys_find_their_items() {
        let roles: Vec<Role> = crate::PowerMenu.items(Place::Power).into_iter().map(|i| i.role).collect();
        assert_eq!([ui::Hot::Restart, ui::Hot::Off].map(ui::power_role)[..], roles);
    }

    #[test]
    fn the_entry_wanted_and_the_preferred_one_with_tries_left() {
        let e = choice;
        let r = Root { entries: vec![e("a.conf", false), e("b-2.conf", true), e("b-1.conf", false)], ..root("", &[]) };
        let entries = &r.entries;
        let w = |name: &str, good| Want { name: name.into(), good, once: false };
        assert_eq!(entry_at(entries, &w("B-*", false)), Some(1), "LoaderEntryDefault takes one out of tries");
        assert_eq!(entry_at(entries, &w("b-*", true)), Some(2), "LoaderEntryPreferred passes it over");
        assert_eq!(
            (entry_at(entries, &w("id-a.conf", true)), entry_at(entries, &w("b-2.conf", true))),
            (Some(0), None)
        );
        let brackets = [e("a1.conf", false), e("a[1].conf", false)];
        assert_eq!(entry_at(&brackets, &w("a[1].conf", false)), Some(1), "its very name before a glob");
        assert_eq!(entry_at(&brackets, &w("a*", false)), Some(0));
        // The first that names something: the preferred one is out of tries, so the default.
        let at = |wants: &[Want]| match spot(&[&r], wants) {
            Some(Spot::Entry(_, n)) => Some(n),
            _ => None,
        };
        assert_eq!(at(&[w("b-2.conf", true), w("gone.conf", false), w("a*", false)]), Some(0));
        assert_eq!(at(&[w("auto-windows", false)]), None);
    }
}
