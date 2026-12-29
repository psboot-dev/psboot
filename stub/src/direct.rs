//! The OS started from here, as systemd-boot starts it, for a boot that shows no menu and whose entry is a plain one on
//! a partition of psboot's own disk that the firmware reads, but with `psboot.direct=0`. What the files and variables
//! mean is psboot-formats', as in psboot's Linux; whatever only that can do, or a doubt, leaves the boot to it.
mod find;
mod load;
mod options;

use crate::console::{Asks, Key};
use crate::efi;
use crate::file::{self, File, names};
use crate::vars::{self, ucs2};
use crate::{dt, tpm};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::{null, null_mut};
use find::{Disk, ELSEWHERE, List, Part, TOPS, auto, pick, program, windows};
use load::{Ready, load, machine, measured, random};
pub use options::LOCKDOWN;
use options::{Options, allowed};
use psboot_formats::bls::{loader_id_by, plain};
use psboot_formats::loader::{self, MENU_ASKED, Mode};
use psboot_formats::psb::{TAIL, unmenued};
use psboot_formats::uki;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::ResetType;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Handle, Status};

/// Why psboot's Linux boots; empty where `psboot.direct=0` asks for it.
type Why = &'static str;

/// Directories in psboot's own that say nothing of a boot without a menu, but for a plugin in one.
const FOR_MENU: [&str; 5] = ["plugins", "themes", "icons", "fonts", "pads"];

/// psboot's directory holds a plugin that a boot without a menu may need ([`unmenued`]) or a directory of a platform's,
/// such as its kernel, or may.
fn extended(bs: &BootServices, root: &File) -> bool {
    let psb = |n: &str| n.to_lowercase().ends_with(".psb");
    let needed = |path: String| {
        let Some(mut f) = file::path(&path).and_then(|p| root.open(&p)) else { return true };
        let Some((len, _)) = f.info() else { return true };
        let mut end = vec![0; len.min(TAIL as u64) as usize];
        uki::Source::read_at(&mut f, len - end.len() as u64, &mut end).is_err() || unmenued(&end).is_none()
    };
    let below = |d: &str| {
        let plugins = names(bs, root, &format!("\\psboot\\{d}"), |n, is_dir| !n.starts_with('.') && !is_dir && psb(n));
        plugins.is_none_or(|v| v.iter().any(|n| needed(format!("\\psboot\\{d}\\{n}"))))
    };
    names(bs, root, "\\psboot", |n, is_dir| !n.starts_with('.') && (is_dir || psb(n))).is_none_or(|v| {
        v.iter().any(|n| match psb(n) {
            true => needed(format!("\\psboot\\{n}")),
            false => !FOR_MENU.iter().any(|d| n.eq_ignore_ascii_case(d)) || below(n),
        })
    })
}

/// Starts the OS, if it may from here. When this returns psboot's Linux is to start: with its menu (true) after an OS
/// that came back or a `key`; with [`Key::asked`] none starts, and [`MENU_ASKED`] is the reason unless psboot's own
/// partition has another.
pub unsafe fn boot(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &Asks,
    key: &mut Key,
) -> bool {
    match unsafe { try_boot(st, bs, image, li, asks, key) } {
        Ok(()) => true,
        Err(why) => {
            if !why.is_empty() {
                unsafe { vars::not_direct(st, why) };
            }
            false
        }
    }
}

unsafe fn try_boot(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &Asks,
    key: &mut Key,
) -> Result<(), Why> {
    let c = unsafe { chosen(st, bs, li, asks, key.asked) }?;
    let ready = unsafe { load(st, bs, image, asks.sb, &c.options, (c.on.dev, &c.on.root), &c.on.list[c.at]) }?;
    if unsafe { key.pad(bs) || key.waited(st, bs) } {
        unsafe { ready.forget(bs) };
        unsafe { vars::not_direct(st, MENU_ASKED) };
        return Ok(());
    }
    unsafe { start(st, bs, asks, c, &ready) }.inspect_err(|_| unsafe { ready.forget(bs) })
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
}

/// Chooses it; nothing changes. `asked`: [`Key::asked`].
unsafe fn chosen(
    st: &SystemTable,
    bs: &BootServices,
    li: &LoadedImageProtocol,
    asks: &Asks,
    asked: bool,
) -> Result<Chosen, Why> {
    let (words, sb) = (asks.words(), asks.sb);
    let mut options = allowed(words.clone(), sb)?;
    if let Some(why) = asks.unread {
        return Err(why);
    }
    let choice = asks.choice(words, options.entry.take());
    if unsafe { vars::read(st, &efi::PSBOOT, "PsbootOptionsOneShot") }.is_some() {
        return Err("PsbootOptionsOneShot");
    }
    if unsafe { vars::text(st, "LoaderSysFailReason") }.is_some() {
        return Err("the firmware's last update failed");
    }
    let machine = machine(st);
    if machine.iter().any(|s| s.windows(15).any(|w| w == b"io.systemd.boot")) {
        return Err("SMBIOS has settings for the boot loader");
    }
    let esp = unsafe { File::root(bs, li.device_handle) }.ok_or("psboot's partition does not read")?;
    if extended(bs, &esp) {
        return Err("a plugin it may need, or a kernel, in psboot's directory");
    }
    if asks.conf.enroll.mode != Mode::Off && efi::setup_mode(st) && esp.has("\\loader\\keys") {
        return Err("Secure Boot keys to enroll");
    }
    // Before any other partition is read: a held key also helps where that hangs.
    if asked {
        return Err(MENU_ASKED);
    }
    let has_tpm = unsafe { tpm::find(bs) }.is_some();
    let state = |k: &str| match k {
        "CONDITION_TPM" => has_tpm,
        "CONDITION_SECUREBOOT" => sb,
        _ => false,
    };
    let disk = unsafe { Disk::of(bs, li.device_handle) }?;
    let mut more = disk.read(&state);
    let mut parts: Vec<Part> = more.next().transpose()?.into_iter().collect();
    // psboot's Linux goes by the loader.conf there where psboot's partition has none.
    let own_conf = |root: &File| TOPS.iter().any(|top| root.has(&format!("{top}\\loader\\loader.conf")));
    if asks.text.is_none() && parts.first().is_some_and(|p| p.dev != li.device_handle && own_conf(&p.root)) {
        return Err("a loader.conf beside the entries and none beside psboot");
    }
    let auto = auto(st, &esp, li, &asks.conf);
    let programs: List = auto.iter().filter_map(|id| program(id)).collect();
    let pick = |parts: &[Part]| {
        let lists: Vec<&List> = parts.iter().map(|p| &p.list).collect();
        pick(&lists, &programs, choice.entry.as_deref(), &choice.default)
    };
    let mut at = pick(&parts);
    if at == Err(ELSEWHERE) {
        for p in more {
            parts.push(p?);
        }
        at = pick(&parts);
    }
    let (n, at) = match at? {
        Some(at) => at,
        None => (0, disk.default(&parts[0])?),
    };
    let ids = |list: &List| list.iter().map(|(s, e)| loader_id_by(&s.name, e)).collect::<Vec<_>>();
    let mut ids = parts.get(n).or(parts.first()).map(|p| ids(&p.list)).unwrap_or_default();
    ids.extend(auto);
    if n == parts.len() {
        let root = unsafe { File::root(bs, li.device_handle) }.ok_or("psboot's partition does not read")?;
        parts.push(Part { dev: li.device_handle, root, list: programs });
    }
    let on = parts.swap_remove(n);
    let picked = &on.list[at];
    plain(&picked.1)?;
    if picked.1.program && windows(&on.root, &picked.0.boots) {
        return Err("the entry starts Windows");
    }
    Ok(Chosen { options, machine, esp, on, at, ids })
}

/// Starts it: the disk and the variables change. An error comes before the start, not from what started and came back.
unsafe fn start(st: &SystemTable, bs: &BootServices, asks: &Asks, c: Chosen, ready: &Ready<'_>) -> Result<(), Why> {
    if ready.tree.as_ref().is_some_and(|d| unsafe { dt::install(bs, d) }.is_err()) {
        return Err("the firmware does not take the entry's DeviceTree");
    }
    let (find::Source { dir, name, .. }, e) = &c.on.list[c.at];
    let mut counted = None;
    if let Some(to) = &ready.counts {
        let f = file::path(&format!("{dir}\\{name}")).and_then(|p| c.on.root.open_to_write(&p));
        counted = f.and_then(|mut f| f.rename(to).then_some(f));
        if counted.is_none() {
            return Err("the boot could not be counted");
        }
    }
    let _ = unsafe { random(st, bs, &c.esp, asks.sb) };
    if !unsafe { measured(bs, &c.machine, asks.text.as_deref(), ready) } {
        // psboot's Linux counts it.
        if let Some(f) = &mut counted {
            f.rename(name);
        }
        return Err("the TPM neither measures what boots nor marks that as failed");
    }
    let id = loader_id_by(name, e);
    if asks.asked.entry.is_some() {
        unsafe { vars::forget_one_shot(st) };
    } else if loader::saving(&asks.asked, &asks.conf) && asks.asked.last.as_ref() != Some(&id) {
        unsafe { vars::save_last(st, &id) };
    }
    // From the top of the boot partition, which a root's /boot is.
    let top =
        dir.strip_prefix(TOPS[0]).filter(|_| !["\\EFI", "\\loader"].iter().any(|d| c.on.root.has(d))).unwrap_or(dir);
    drop(counted);
    let counted = ready.counts.as_ref().map(|to| format!("{top}\\{to}"));
    let left = ready.counts.as_ref().and(e.tries).map(|(left, _)| left);
    let ids = c.ids;
    // Files are closed before it starts.
    drop((c.on, c.esp));
    let kli = unsafe { efi::protocol::<LoadedImageProtocol>(bs, ready.kernel, &LoadedImageProtocol::GUID) };
    if let Some(kli) = kli.filter(|_| !ready.options.is_empty()) {
        unsafe {
            (*kli).load_options = ready.options.as_ptr().cast::<c_void>();
            (*kli).load_options_size = size_of_val(&ready.options[..]) as u32;
        }
    }
    let s = unsafe {
        vars::direct(st, bs, &ids, &id, counted.as_deref());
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
        vars::not_direct(st, &why);
    }
    Ok(())
}
