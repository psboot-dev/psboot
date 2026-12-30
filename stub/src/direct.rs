//! The OS started from here, as systemd-boot starts it, whose entry is a plain one on a partition that the firmware
//! reads, but with `psboot.direct=0`: on psboot's own disk without a menu, else as the [`menu`] says. What the files and
//! variables mean is psboot-formats', as in psboot's Linux; whatever only that can do, or a doubt, leaves the boot to it.
//! Without psboot's Linux ([`alone`]) the stub is a boot loader of what it reads itself, and the menu tells the rest.
mod all;
mod edit;
#[cfg(target_os = "uefi")]
mod enroll;
mod find;
mod load;
mod loaders;
#[cfg(target_os = "uefi")]
mod locked;
#[cfg(target_os = "uefi")]
mod menu;
mod options;
mod remote;
#[cfg(target_os = "uefi")]
mod reset;

use crate::asks::{Asks, MENU, Shows};
use crate::efi;
use crate::file::{self, File, names};
use crate::fs::{crypt, driver};
use crate::key::Key;
use crate::vars::{self, ucs2};
use crate::{dt, tpm};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::{null, null_mut};
use find::{Disk, ELSEWHERE, Given, List, NONE, Part, TOPS, auto, besides, pick, windows};
use load::{Ready, load, machine, measured, random};
use loaders::Found;
pub use options::LOCKDOWN;
use options::{Options, allowed};
use psboot_chain::load::Starts;
use psboot_formats::bls::{ASKS, entry_file, loader_id_by, plain};
use psboot_formats::loader::{self, Choice, MENU_ASKED, MENU_GIVEN};
use psboot_formats::programs::OSX;
use psboot_formats::psb::{TAIL, unmenued};
use psboot_formats::uki;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::ResetType;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Handle, Status};

/// Why psboot's Linux boots; empty where `psboot.direct=0` asks for it.
type Why = &'static str;

/// Without psboot's Linux: there is nothing to boot.
const NOTHING: Why = "no entries found";

/// Directories in psboot's own that say nothing of a boot without a menu, but for a plugin in one.
const FOR_MENU: [&str; 6] = ["plugins", "themes", "icons", "fonts", "pads", "cache"];

/// Whether a file of this name is a plugin, where psboot's Linux loads them: in psboot's directory and those in it.
fn psb(name: &str) -> bool {
    name.to_lowercase().ends_with(".psb")
}

/// psboot's directory holds a plugin that a boot without a menu may need ([`unmenued`]) or a directory of a platform's,
/// such as its kernel, or may.
fn extended(bs: &BootServices, root: &File) -> bool {
    let needed = |path: String| {
        let Some(mut f) = file::path(&path).and_then(|p| root.open(&p)) else { return true };
        let Some((len, _)) = f.info() else { return true };
        let mut end = vec![0; len.min(TAIL as u64) as usize];
        uki::Source::read_at(&mut f, len - end.len() as u64, &mut end).is_err() || unmenued(&end).is_none()
    };
    let below = |d: &str| {
        let plugins = names(bs, root, &format!("\\psboot\\{d}"), |n, is_dir| !is_dir && psb(n));
        plugins.is_none_or(|v| v.iter().any(|n| needed(format!("\\psboot\\{d}\\{n}"))))
    };
    names(bs, root, "\\psboot", |n, is_dir| is_dir || psb(n)).is_none_or(|v| {
        v.iter().any(|n| match psb(n) {
            true => needed(format!("\\psboot\\{n}")),
            false => !FOR_MENU.iter().any(|d| n.eq_ignore_ascii_case(d)) || below(n),
        })
    })
}

/// What comes before any boot: a factory reset's part, and Secure Boot keys to enroll by themselves.
#[cfg_attr(not(target_os = "uefi"), allow(unused_variables))]
pub unsafe fn first(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol, asks: &Asks) {
    #[cfg(target_os = "uefi")]
    unsafe {
        reset::asked(st, bs, asks);
        enroll::auto(st, bs, li, asks);
    }
}

/// Starts the OS, if it may from here. When this returns psboot's Linux is to start, with this word on its command line:
/// for its menu after an OS that came back or a `key`, or what the menu here leaves to it.
pub unsafe fn boot(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &mut Asks,
    key: &mut Key,
) -> Option<&'static [u8]> {
    match unsafe { try_boot(st, bs, image, li, asks, key) } {
        Ok(opening) => Some(opening),
        Err(why) => {
            if !why.is_empty() {
                unsafe { vars::not_direct(st, why) };
            }
            None
        }
    }
}

/// The boot without psboot's Linux ([`Asks::alone`]): the OS, or the menu, which comes for one that does not start too.
/// When this returns nothing did, and the firmware goes on to its next boot option.
pub unsafe fn alone(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &mut Asks,
    key: &mut Key,
) -> Status {
    #[cfg(target_os = "uefi")]
    unsafe {
        locked::before(st, bs, li, asks)
    };
    let failed = |r: Result<_, Why>| r.err().unwrap_or_default();
    // What failed of psboot's Linux is to be seen.
    if asks.alone.as_ref().is_none_or(String::is_empty) {
        match failed(unsafe { try_boot(st, bs, image, li, asks, key) }) {
            "" => {}
            NOTHING => asks.alone = Some(told(NOTHING)),
            why => asks.alone = Some(format!("Cannot boot the entry: {why}")),
        }
    }
    key.menu = Shows::Once;
    let why = failed(unsafe { here(st, bs, li, asks).and_then(|h| menu(st, bs, image, li, asks, key, h)) });
    efi::print(st, &ucs2(&format!("psboot-stub: nothing starts: {why}\r\n")));
    Status::NOT_FOUND
}

unsafe fn try_boot(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &mut Asks,
    key: &mut Key,
) -> Result<&'static [u8], Why> {
    let h = unsafe { here(st, bs, li, asks) }?;
    // An entry asked for by its name shows no menu, as with psboot's Linux.
    let named = h.choice.entry.is_some();
    if !named && key.menu != Shows::No {
        return unsafe { menu(st, bs, image, li, asks, key, h) };
    }
    let alone = asks.alone.is_some();
    // Before a kernel is loaded, which a TPM measures: psboot's Linux is not there to restart for that.
    if alone && !named && unsafe { key.waited(st, bs) } {
        key.menu = Shows::Once;
        return unsafe { menu(st, bs, image, li, asks, key, h) };
    }
    let c = unsafe { chosen(st, bs, li, asks, h) }?;
    let ready = match c.loader {
        Some(_) => None,
        None => Some(unsafe { load(st, bs, image, asks.sb, &c.options, (c.on.dev, &c.on.root), &c.on.list[c.at]) }?),
    };
    if !alone && !named && unsafe { key.pad(bs) || key.waited(st, bs) } {
        if let Some(ready) = &ready {
            unsafe { ready.forget(bs) };
            // The firmware has measured its kernel, which only a restart undoes: psboot's Linux sees to that.
            if unsafe { tpm::find(bs) }.is_some() {
                unsafe { vars::not_direct(st, MENU_ASKED) };
                return Ok(MENU);
            }
        }
        drop((ready, c));
        key.menu = Shows::Once;
        let shown = unsafe { here(st, bs, li, asks).and_then(|h| menu(st, bs, image, li, asks, key, h)) };
        return Ok(shown.unwrap_or_else(|why| {
            unsafe { vars::not_direct(st, why) };
            MENU
        }));
    }
    let ready = match (ready, &c.loader) {
        (Some(ready), _) => ready,
        (None, l) => {
            let why = l.as_ref().map(|l| unsafe { loaders::start(st, bs, asks, l.dev, &l.loader) });
            return Err(why.unwrap_or_default().leak());
        }
    };
    let (_, why) = unsafe { start(st, bs, asks, c, &ready) }.inspect_err(|_| unsafe { ready.forget(bs) })?;
    if alone {
        asks.alone = Some(why);
        return Err("");
    }
    unsafe { vars::not_direct(st, &why) };
    Ok(MENU)
}

/// The [`menu`], or why psboot's Linux shows its own.
unsafe fn menu(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &mut Asks,
    key: &mut Key,
    h: Here,
) -> Result<&'static [u8], Why> {
    let how = key.menu;
    #[cfg(target_os = "uefi")]
    let shown = match menu::settled(bs, asks, &h.esp) {
        Some(why) => Err(left(how, false, why)),
        None => unsafe {
            menu::show(st, bs, image, li, asks, key, h).map_err(|why| match asks.alone {
                Some(_) => why.into(),
                None => passing(st, bs, li, asks, how, why),
            })
        },
    };
    #[cfg(not(target_os = "uefi"))]
    let shown = {
        let _ = (image, key, h);
        Err(unsafe { passing(st, bs, li, asks, how, "a program of the firmware's alone has one") })
    };
    shown.map_err(|why| &*why.leak())
}

/// `why` psboot's Linux shows the menu, after how there came to be one; `starts`: only for what is attached now, and
/// without a menu the default entry starts from here.
fn left(menu: Shows, starts: bool, why: Why) -> String {
    let how = match menu {
        Shows::Once => MENU_ASKED,
        _ if starts => MENU_GIVEN,
        _ => "the menu always shows",
    };
    format!("{how}: {why}")
}

/// [`left`] for what is attached now.
unsafe fn passing(
    st: &SystemTable,
    bs: &BootServices,
    li: &LoadedImageProtocol,
    asks: &Asks,
    menu: Shows,
    why: Why,
) -> String {
    // Else a restart to start the entry from here would only bring psboot's Linux again, at every boot.
    let starts = || unsafe { here(st, bs, li, asks).and_then(|h| chosen(st, bs, li, asks, h)) }.is_ok();
    left(menu, menu == Shows::Always && starts(), why)
}

/// What is known before any other partition than psboot's is read.
struct Here {
    options: Options,
    choice: Choice,
    machine: Vec<Vec<u8>>,
    esp: File,
}

/// Whether the OS may start from here, whichever entry it is.
unsafe fn here(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol, asks: &Asks) -> Result<Here, Why> {
    let words = asks.words();
    let mut options = allowed(words.clone(), asks.sb, asks.alone.is_some())?;
    options.more = asks.told("io.systemd.boot.kernel-cmdline-extra=").next();
    let choice = asks.choice(words, options.entry.take());
    let machine = machine(st);
    let esp = unsafe { File::root(bs, li.device_handle) }.ok_or("psboot's partition does not read")?;
    if asks.alone.is_none() {
        unsafe { for_linux(st, bs, asks, &machine, &esp) }?;
    }
    Ok(Here { options, choice, machine, esp })
}

/// What psboot's Linux is to see to, whichever entry it is.
unsafe fn for_linux(
    st: &SystemTable,
    bs: &BootServices,
    asks: &Asks,
    machine: &[Vec<u8>],
    esp: &File,
) -> Result<(), Why> {
    if let Some(why) = asks.unread {
        return Err(why);
    }
    if unsafe { vars::read(st, &efi::PSBOOT, "PsbootOptionsOneShot") }.is_some() {
        return Err("PsbootOptionsOneShot");
    }
    if machine.iter().any(|s| s.windows(15).any(|w| w == b"io.systemd.boot")) {
        return Err("SMBIOS has settings for the boot loader");
    }
    if extended(bs, esp) {
        return Err("a plugin it may need, or a kernel, in psboot's directory");
    }
    Ok(())
}

unsafe fn given(bs: &BootServices, li: &LoadedImageProtocol, asks: &Asks) -> Given {
    let entry = |t: String| {
        let (name, text) = t.split_once('=')?;
        entry_file(&name.to_lowercase(), "conf").then(|| (name.into(), text.into()))
    };
    Given {
        own: li.device_handle,
        entries: asks.told("io.systemd.boot.entries-extra:").filter_map(entry).collect(),
        url: unsafe { vars::uri(bs, li) }.map(uki::decoded),
        tpm: unsafe { tpm::find(bs) }.is_some(),
        sb: asks.sb,
    }
}

/// psboot's Linux goes by the loader.conf beside the entries of `part` where psboot's partition has none.
fn other_conf(li: &LoadedImageProtocol, asks: &Asks, part: Option<&Part>) -> Result<(), Why> {
    let there = |root: &File| TOPS.iter().any(|top| root.has(&format!("{top}\\loader\\loader.conf")));
    match asks.alone.is_none()
        && asks.text.is_none()
        && part.is_some_and(|p| p.dev != li.device_handle && there(&p.root))
    {
        true => Err("a loader.conf beside the entries and none beside psboot"),
        false => Ok(()),
    }
}

/// The entry that boots, and what was read for it.
struct Chosen {
    options: Options,
    machine: Vec<Vec<u8>>,
    esp: File,
    /// Its partition, and its place in the list there.
    on: Part,
    at: usize,
    /// LoaderEntries.
    ids: Vec<String>,
    /// It is this boot loader.
    loader: Option<Found>,
}

/// Chooses it, without a menu; nothing changes.
unsafe fn chosen(
    st: &SystemTable,
    bs: &BootServices,
    li: &LoadedImageProtocol,
    asks: &Asks,
    h: Here,
) -> Result<Chosen, Why> {
    let Here { options, choice, machine, esp } = h;
    let auto = auto(st, &esp, li, &asks.conf);
    let starts = unsafe { loaders::shown(st, asks) };
    let alone = asks.alone.is_some();
    let picked = match unsafe { on_disk(bs, li, asks, &choice, &esp, (starts.as_deref(), &auto)) } {
        // psboot is on no GPT, or the entry is on another disk.
        Ok(_) if alone && choice.entry.iter().chain(choice.default.iter().map(|w| &w.name)).any(|n| n == OSX) => {
            unsafe { anywhere(bs, li, asks, &choice, (starts.as_deref(), &auto)) }?
        }
        Err(_) if alone => unsafe { anywhere(bs, li, asks, &choice, (starts.as_deref(), &auto)) }?,
        // One without entries, then: as its menu, unless psboot's Linux may find more.
        Err(NONE) => unsafe { anywhere(bs, li, asks, &choice, (starts.as_deref(), &auto)) }?,
        r => r?,
    };
    let Picked { n, at, mut parts, mut loaders } = picked;
    let ids = |list: &List| list.iter().map(|(s, e)| loader_id_by(&s.name, e)).collect::<Vec<_>>();
    let mut ids = match alone {
        true => parts.iter().flat_map(|p| ids(&p.list)).collect(),
        false => parts.get(n).or(parts.first()).map(|p| ids(&p.list)).unwrap_or_default(),
    };
    ids.extend(loaders.iter().filter(|f| f.dev == li.device_handle).map(|f| f.loader.id.clone()));
    let other = n == parts.len();
    if other {
        parts.push(unsafe { beside(bs, li, besides(&loaders, &auto)) }?);
    }
    let osx = || !unsafe { all::macs(bs) }.is_empty();
    if alone && starts.is_some() && !ids.iter().any(|id| id == OSX) && osx() {
        ids.push(OSX.into());
    }
    ids.extend(auto);
    let loader = (other && at < loaders.len()).then(|| loaders.swap_remove(at));
    let on = parts.swap_remove(n);
    if loader.is_none() {
        startable(&on, at, alone)?;
        // The menu does.
        if on.list[at].1.confirm.is_some() {
            return Err(ASKS);
        }
    }
    Ok(Chosen { options, machine, esp, on, at, ids, loader })
}

/// The entry that boots, by its partition's place in `parts`, or after them for one of [`besides`], and its own there.
struct Picked {
    n: usize,
    at: usize,
    parts: Vec<Part>,
    loaders: Vec<Found>,
}

/// The entry that boots, of psboot's disk; of the boot loaders those on its partition, `esp`, count. `starts`:
/// [`loaders::shown`]; `auto`: [`auto`].
unsafe fn on_disk(
    bs: &BootServices,
    li: &LoadedImageProtocol,
    asks: &Asks,
    choice: &Choice,
    esp: &File,
    (starts, auto): (Option<&[Starts]>, &[String]),
) -> Result<Picked, Why> {
    let given = unsafe { given(bs, li, asks) };
    let disk = unsafe { Disk::of(bs, li.device_handle, asks.alone.is_some()) }?;
    let mut more = disk.read(&given);
    let mut parts: Vec<Part> = more.next().transpose()?.into_iter().collect();
    other_conf(li, asks, parts.first())?;
    let here = parts.iter().filter(|p| p.dev == li.device_handle).flat_map(|p| &p.list).map(|(s, _)| s);
    let loaders = starts.map(|s| unsafe { loaders::on(bs, (li.device_handle, esp), true, s, here) });
    let own = |loader| Found { dev: li.device_handle, disk: String::new(), loader };
    let loaders: Vec<Found> = loaders.into_iter().flatten().map(own).collect();
    let programs = besides(&loaders, auto);
    let pick = |parts: &[Part]| {
        let lists: Vec<&List> = parts.iter().map(|p| &p.list).collect();
        pick(&lists, &programs, choice.entry.as_deref(), &choice.default)
    };
    let mut at = pick(&parts);
    if at == Err(ELSEWHERE) {
        if parts.is_empty() {
            return Err(NONE);
        }
        for p in more {
            parts.push(p?);
        }
        at = pick(&parts);
    }
    let (n, at) = match at? {
        Some(at) => at,
        None => (0, disk.default(&parts[0])?),
    };
    Ok(Picked { n, at, parts, loaders })
}

/// [`on_disk`], of every disk: an entry asked for that is on none gives way to the default one.
unsafe fn anywhere(
    bs: &BootServices,
    li: &LoadedImageProtocol,
    asks: &Asks,
    choice: &Choice,
    (starts, auto): (Option<&[Starts]>, &[String]),
) -> Result<Picked, Why> {
    let alone = asks.alone.is_some();
    let all = unsafe { all::all(bs, &given(bs, li, asks), starts, alone) }?;
    other_conf(li, asks, all.order.first().map(|&i| &all.on[i].part))?;
    let at = all.pick(auto, choice);
    if !alone && at.is_none() && (choice.entry.is_some() || !choice.default.is_empty()) {
        return Err(ELSEWHERE);
    }
    let at = at.or(all.order.first().map(|&n| (n, all.default)));
    let (n, at) = at.ok_or(if alone { NOTHING } else { NONE })?;
    Ok(Picked { n, at, parts: all.on.into_iter().map(|on| on.part).collect(), loaders: all.loaders })
}

/// The programs `list` on psboot's partition, as a partition's entries.
unsafe fn beside(bs: &BootServices, li: &LoadedImageProtocol, list: List) -> Result<Part, Why> {
    let root = unsafe { File::root(bs, li.device_handle) }.ok_or("psboot's partition does not read")?;
    Ok(Part { dev: li.device_handle, uuid: String::new(), root, list })
}

/// `why` as a sentence.
fn told(why: &str) -> String {
    let mut c = why.chars();
    let first = c.next().map(char::to_uppercase);
    first.into_iter().flatten().chain(c).collect()
}

/// Whether entry `at` of `on` is one to start from here. `alone` that is Windows too, as with systemd-boot, and one with
/// options for psboot.
fn startable(on: &Part, at: usize, alone: bool) -> Result<(), Why> {
    let (source, e) = &on.list[at];
    if alone {
        return Ok(());
    }
    plain(e)?;
    if e.program && windows(&on.root, &source.boots) {
        return Err("the entry starts Windows");
    }
    Ok(())
}

/// The entry `id` starts: what asked for one once is done with, and it is the last one.
unsafe fn taken(st: &SystemTable, asks: &Asks, id: &str) {
    if asks.asked.menu_once.is_some() {
        let _ = unsafe { vars::keep(st, vars::MENU_ONCE, None) };
    }
    if asks.asked.entry.is_some() {
        unsafe { vars::forget_one_shot(st) };
    } else if loader::saving(&asks.asked, &asks.conf) && asks.asked.last.as_deref() != Some(id) {
        unsafe { vars::save_last(st, id) };
    }
}

/// Starts it: the disk and the variables change. An error comes before the start; what started and came back, or did
/// not start, is told, with the status it gave.
unsafe fn start(
    st: &SystemTable,
    bs: &BootServices,
    asks: &Asks,
    c: Chosen,
    ready: &Ready<'_>,
) -> Result<(Status, String), Why> {
    if ready.tree.as_ref().is_some_and(|d| unsafe { dt::install(bs, d) }.is_err()) {
        return Err("the firmware does not take the entry's DeviceTree");
    }
    let (find::Source { dir, name, boots, .. }, e) = &c.on.list[c.at];
    let mut counted = None;
    if let Some(to) = &ready.counts {
        let f = file::path(&format!("{dir}\\{name}")).and_then(|p| c.on.root.open_to_write(&p));
        counted = f.and_then(|mut f| f.rename(to).then_some(f));
        if counted.is_none() && asks.alone.is_none() {
            return Err("the boot could not be counted");
        }
    }
    let _ = unsafe { random(st, bs, &c.esp, asks.sb) };
    if !unsafe { measured(bs, &c.machine, asks.text.as_deref(), ready) } && asks.alone.is_none() {
        // psboot's Linux counts it.
        if let Some(f) = &mut counted {
            f.rename(name);
        }
        return Err("the TPM neither measures what boots nor marks that as failed");
    }
    let id = loader_id_by(name, e);
    unsafe { taken(st, asks, &id) };
    // From the top of the boot partition, which a root's /boot is.
    let top =
        dir.strip_prefix(TOPS[0]).filter(|_| !["\\EFI", "\\loader"].iter().any(|d| c.on.root.has(d))).unwrap_or(dir);
    let counts = ready.counts.as_ref().filter(|_| counted.is_some());
    drop(counted);
    let counted = counts.map(|to| format!("{top}\\{to}"));
    let left = counts.and(e.tries).map(|(left, _)| left);
    // The firmware does not read what this stub's own driver does.
    if e.next_boot && unsafe { driver::volume(bs, c.on.dev) }.is_none() {
        // As a program that is started from here gets them.
        let data: Vec<u8> = ready.options.iter().flat_map(|c| c.to_le_bytes()).collect();
        match unsafe { loaders::next(st, bs, c.on.dev, boots, &data) } {
            Ok(()) => unsafe {
                ((*st.runtime_services).reset_system)(ResetType::COLD, Status::SUCCESS, 0, null());
            },
            // Else from here, as systemd-boot.
            Err(why) => efi::print(st, &ucs2(&format!("psboot-stub: {id} not after a restart: {why}\r\n"))),
        }
    }
    let ids = c.ids;
    let one_shot = e.one_shot.clone();
    // The network's is on none.
    let on = Some(c.on.dev).filter(|_| e.uki_url.is_none());
    // Files are closed before it starts, and the volumes that it is not on locked.
    drop((c.on, c.esp));
    crypt::lock(bs, |dev| on != Some(dev));
    let kli = unsafe { efi::protocol::<LoadedImageProtocol>(bs, ready.kernel, &LoadedImageProtocol::GUID) };
    if let Some(kli) = kli.filter(|_| !ready.options.is_empty()) {
        unsafe {
            (*kli).load_options = ready.options.as_ptr().cast::<c_void>();
            (*kli).load_options_size = size_of_val(&ready.options[..]) as u32;
        }
    }
    let s = unsafe {
        vars::direct(st, &ids, &id, counted.as_deref());
        if let Some(entry) = &one_shot {
            vars::one_shot(st, entry);
        }
        (bs.start_image)(ready.kernel, null_mut(), null_mut())
    };
    // An EFI shell left, say: psboot's menu, as systemd-boot's.
    let ended = s == Status::SUCCESS;
    let why = if ended { format!("{id} ended") } else { format!("{id} did not start ({:#x})", s.0) };
    unsafe {
        if !ended {
            efi::print(st, &ucs2(&format!("psboot-stub: {why}\r\n")));
            if asks.conf.on_error.restarts(left) {
                let _ = (bs.stall)(5_000_000);
                ((*st.runtime_services).reset_system)(ResetType::COLD, Status::SUCCESS, 0, null());
            }
        }
        ready.withdraw(bs);
        vars::undo_direct(st);
        if one_shot.is_some() {
            vars::forget_one_shot(st);
            let _ = vars::keep(st, vars::MENU_ONCE, None);
        }
    }
    Ok((s, why))
}
