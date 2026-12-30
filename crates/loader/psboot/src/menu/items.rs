//! The menu's lists: the roots' entries, the plugins' items in each place, and what is asked for by name.
use super::At;
use crate::{Place, Plugin, Root, Want, bli, bls, disk, log, plugins, policy, program, ui};
use std::path::{Path, PathBuf};

/// A plugin's item in a part of the menu, and its number there.
#[derive(Clone)]
pub(crate) struct Found {
    pub(super) plugin: &'static dyn Plugin,
    pub(super) n: usize,
    pub(crate) item: ui::Item,
}

/// The plugins' items for `place`, but those loader.conf takes away ([`bli::shown`]).
pub(crate) fn items(place: Place) -> Vec<Found> {
    let of = |p: &&'static dyn Plugin| {
        let plugin = *p;
        p.items(place).into_iter().enumerate().map(move |(n, item)| Found { plugin, n, item })
    };
    plugins().iter().flat_map(of).filter(|f| bli::shown(&f.item)).collect()
}

/// The places whose items systemd-boot has entries for; in Advanced's Power, those that restart or shut down.
const NAMED: [Place; 2] = [Place::Entries, Place::Power];

/// The ids of the items systemd-boot has too, for LoaderEntries.
pub(crate) fn item_ids() -> Vec<String> {
    let ids = NAMED.into_iter().flat_map(items).map(|f| f.item.id);
    ids.filter(|id| !id.is_empty()).collect()
}

/// The item `w` names by its id: one to restart or shut down only when asked for once, which a setting that
/// stays would do at every start.
fn item_at(w: &Want) -> Option<(Place, usize)> {
    let named = |f: &Found| !f.item.id.is_empty() && bls::named(&f.item.id, &f.item.id, &w.name);
    let places = NAMED.into_iter().filter(|p| *p == Place::Entries || w.once);
    places.into_iter().find_map(|p| Some((p, items(p).iter().position(named)?)))
}

/// What the first of `wants` that names something names: an entry of one of the roots, or a plugin's item.
pub(super) enum Spot<'a> {
    Entry(&'a Root, usize),
    Item(Place, usize),
}

pub(super) fn spot<'a>(roots: &[&'a Root], wants: &[Want]) -> Option<Spot<'a>> {
    let entry = |w: &Want| roots.iter().find_map(|r| Some(Spot::Entry(r, entry_at(&r.entries, w)?)));
    wants.iter().find_map(|w| entry(w).or_else(|| item_at(w).map(|(p, k)| Spot::Item(p, k))))
}

/// The roots an entry asked for by name is looked for on: `dev`, the one to boot, then the other disks' in the
/// scan's order, those of psboot's own disk first. Only `dev` when psboot.root= names it or it is no disk's.
pub(super) fn looked_in<'a>(roots: &'a [Root], dev: &Path) -> Vec<&'a Root> {
    let own = roots.iter().find(|r| r.dev == dev);
    let alone = psboot_core::option("root").is_some() || own.is_none_or(|r| r.kind() != disk::Kind::Disk);
    let others = roots.iter().filter(|r| !alone && r.dev != dev && r.kind() == disk::Kind::Disk);
    own.into_iter().chain(others).collect()
}

/// Whether what psboot-stub's menu has booted, `w`, is there: `on` the root `dev` by its very name, else as
/// [`pick_item`] and [`root_with`] find it.
pub(crate) fn there(roots: &[Root], dev: &Path, w: &Want, on: bool) -> bool {
    if !on {
        return spot(&looked_in(roots, dev), std::slice::from_ref(w)).is_some();
    }
    match roots.iter().find(|r| r.dev == dev) {
        Some(r) => r.entries.iter().any(|e| e.name == w.name),
        // Another device of a file system on several, which the scan has once.
        None => crate::entry_on(dev, &w.name, "").map(|_| disk::umount(psboot_rt::MNT_C)).is_ok(),
    }
}

/// The root to boot without a menu: the one with the entry the first of `wants` names, else `dev`.
pub(crate) fn root_with(roots: &[Root], dev: &Path, wants: &[Want]) -> PathBuf {
    match spot(&looked_in(roots, dev), wants) {
        Some(Spot::Entry(r, n)) if r.dev != dev => {
            log!("{} is not on {} but on {}", r.entries[n].name, dev.display(), r.dev.display());
            r.dev.clone()
        }
        _ => dev.into(),
    }
}

/// Whether the first of `wants`, if any, is an entry of root `dev` or of another on psboot's own disk, before
/// which no disk that comes later is looked at.
pub(crate) fn first_of(roots: &[Root], dev: &Path, wants: &[Want]) -> bool {
    let own = |r: &Root| r.dev.file_name().and_then(|n| n.to_str()).is_some_and(psboot_core::home::holds_own_dir);
    let near = looked_in(roots, dev).into_iter().filter(|r| r.dev == dev || own(r));
    wants.first().is_none_or(|w| near.clone().any(|r| entry_at(&r.entries, w).is_some()))
}

/// Without a menu: when what is asked for is a plugin's item (`auto-windows`, or once `auto-reboot`) and not
/// an entry ([`looked_in`]), it is picked as in the menu; back from it, it did not start.
pub(crate) fn pick_item(roots: &[Root], dev: &Path, wants: &[Want]) {
    if let Some(Spot::Item(place, k)) = spot(&looked_in(roots, dev), wants) {
        let f = items(place).swap_remove(k);
        log!("{}, as asked for ({})", f.item.title, f.item.id);
        restart_look(&f);
        f.plugin.picked(place, f.n);
        crate::failed_boot(format!("{} did not start", f.item.title));
    }
}

/// The entries of `roots` as a menu shows them, and where each is.
pub(crate) fn listed<'a>(roots: impl Iterator<Item = &'a Root>) -> (Vec<ui::Item>, Vec<At>) {
    let edit = policy().edit;
    let (mut shown, mut at) = (vec![], vec![]);
    for r in roots {
        for (n, e) in r.entries.iter().enumerate() {
            let why = plugins().iter().find_map(|p| p.untrusted(r, n));
            let off = (e.program && !program::startable()).then_some(program::NEEDS);
            shown.push(ui::Item {
                title: e.title.clone(),
                root: off.map_or_else(|| r.name.clone(), String::from),
                look: e.look.clone(),
                edit: edit && !e.program,
                warn: why.is_some(),
                off: off.is_some(),
                ..Default::default()
            });
            at.push(At {
                dev: r.dev.clone(),
                name: e.name.clone(),
                id: e.id.clone(),
                title: e.title.clone(),
                version: e.version.clone(),
                system: e.system.clone(),
                why,
                off,
                program: e.program,
                look: e.look.clone(),
            });
        }
    }
    (shown, at)
}

/// Where `w` (psboot.entry=, LoaderEntryDefault) is in a root's entries ([`place`]).
pub(crate) fn entry_at(entries: &[disk::Choice], w: &Want) -> Option<usize> {
    place(entries, w, |e| Some((e.id.clone(), e.name.clone(), e.bad)))
}

/// The first of `list` that `w` names by its very name, else the first [`Want::is`] takes: `of` gives an entry's id,
/// systemd-boot's name for it, and whether it is out of tries; none: no name.
pub(crate) fn place<T>(list: &[T], w: &Want, of: impl Fn(&T) -> Option<(String, String, bool)>) -> Option<usize> {
    let want = w.name.to_lowercase();
    let is = |e| of(e).is_some_and(|(id, name, dead)| w.is(&id, &name, dead));
    let exact = |e| of(e).is_some_and(|(id, name, dead)| (id == w.name || name == want) && !(w.good && dead));
    list.iter().position(exact).or_else(|| list.iter().position(is))
}

/// Windows' and macOS' items: picking one writes the firmware's variables, a Mac's NVRAM, and restarts into that
/// system.
pub(super) fn restarts_into(i: &ui::Item) -> bool {
    matches!(i.os, ui::Os::Windows | ui::Os::MacOs)
}

/// One of those picked: its icon to the restart, as an entry's to the kexec.
pub(super) fn restart_look(f: &Found) {
    if restarts_into(&f.item) {
        ui::logo_entry(&f.item.look);
    }
}

/// How entry `at` of `list`, on root `dev`, looked in `roots`: for an entry booted with no menu.
pub(crate) fn look_of(roots: &[Root], dev: &Path, list: &[(PathBuf, bls::Entry)], at: usize) -> Option<ui::Look> {
    let (p, e) = list.get(at)?;
    let (name, id) = (bls::loader_id(p, e), bls::mounted().entry_id(p, e));
    let entries = &roots.iter().find(|r| r.dev == dev)?.entries;
    let named = entries.iter().filter(|x| x.name == name);
    named.clone().find(|x| x.id == id).or_else(|| named.clone().next()).map(|x| x.look.clone())
}

pub(super) fn advanced_item() -> ui::Item {
    let look = ui::Look::system("advanced", "Advanced", ui::accent::SYSTEM);
    ui::Item { title: "Advanced".into(), look, ..Default::default() }
}
