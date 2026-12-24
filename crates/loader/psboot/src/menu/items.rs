//! The menu's lists: the roots' entries, the plugins' items in each place, and what is asked for by name.
use super::At;
use super::hot::kind;
use crate::{Place, Plugin, Root, Want, bli, bls, disk, log, plugins, policy, program, ui};
use std::path::{Path, PathBuf};

/// A plugin's item in a part of the menu, and its number there.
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
    plugins().iter().flat_map(of).filter(|f| bli::shown(&f.item.id)).collect()
}

/// The places whose items systemd-boot has entries for; behind the power icon, those that restart or shut down.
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

/// What the first of `wants` that names something names: an entry of the root to boot, or a plugin's item.
pub(super) enum Spot {
    Entry(usize),
    Item(Place, usize),
}

pub(super) fn spot(entries: &[disk::Choice], wants: &[Want]) -> Option<Spot> {
    wants
        .iter()
        .find_map(|w| entry_at(entries, w).map(Spot::Entry).or_else(|| item_at(w).map(|(p, k)| Spot::Item(p, k))))
}

/// Without a menu: when what is asked for is a plugin's item (`auto-windows`, or once `auto-reboot`) and not
/// an entry of root `dev`, it is picked as in the menu; back from it, it did not start.
pub(crate) fn pick_item(roots: &[Root], dev: &Path, wants: &[Want]) {
    let entries = roots.iter().find(|r| r.dev == dev).map_or(&[][..], |r| &r.entries);
    if let Some(Spot::Item(place, k)) = spot(entries, wants) {
        let f = items(place).swap_remove(k);
        log!("{}, as asked for ({})", f.item.title, f.item.id);
        restart_look(&f);
        f.plugin.picked(place, f.n);
        crate::fail(format!("{} did not start", f.item.title));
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

/// Where `w` (psboot.entry=, LoaderEntryDefault) is in a root's entries: the first [`bls::named`], with tries
/// left when it is to be good.
pub(super) fn entry_at(entries: &[disk::Choice], w: &Want) -> Option<usize> {
    entries.iter().position(|e| bls::named(&e.id, &e.name, &w.name) && !(w.good && e.bad))
}

/// Windows' and macOS' items: picking one writes the firmware's variables, a Mac's NVRAM, and restarts into that
/// system.
pub(super) fn restarts_into(id: &str) -> bool {
    matches!(kind(id, true), 'w' | 'a')
}

/// One of those picked: its icon to the restart, as an entry's to the kexec.
pub(super) fn restart_look(f: &Found) {
    if restarts_into(&f.item.id) {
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
    ui::Item { title: "Advanced".into(), root: "Other ways to boot, and setup".into(), look, ..Default::default() }
}

/// The menu's corner: the plugins' icons `corner`, then power's.
pub(super) fn tools(corner: &[Found]) -> Vec<ui::Item> {
    let look = ui::Look::system("power", "Power", ui::accent::SYSTEM);
    let power = ui::Item { title: "Restart or shut down".into(), look, ..Default::default() };
    let off = (!items(Place::Power).is_empty()).then_some(power);
    corner.iter().map(|c| c.item.clone()).chain(off).collect()
}
