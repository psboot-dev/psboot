//! The boot loaders that nothing in psboot's menu stands for ([`programs::loaders`]): the firmware starts them after a
//! restart, by BootNext, as if picked in its own menu, so that a TPM measures what it does without psboot.
use super::find::Source;
use super::taken;
use crate::console::Asks;
use crate::efi;
use crate::file::File;
use crate::{devpath, vars};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::null;
use psboot_chain::Part;
use psboot_chain::load::{self, MINE, Starts};
use psboot_formats::bls::walk::is_limines;
use psboot_formats::programs::{self, Loader};
use uefi_raw::protocol::device_path::{DeviceSubType, DeviceType};
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::{ResetType, VariableVendor};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Handle, Status};

/// The most of BootOrder that is read, and the numbers up to which an option outside it is looked for.
const MAX: u16 = 0x100;

/// One on the partition `dev`.
#[derive(Clone)]
pub(super) struct Found {
    pub(super) dev: Handle,
    /// Its disk's name.
    pub(super) disk: String,
    pub(super) loader: Loader,
}

unsafe fn option(st: &SystemTable, n: u16) -> Option<Vec<u8>> {
    unsafe { vars::read(st, &VariableVendor::GLOBAL_VARIABLE.0, &format!("Boot{n:04X}")) }
}

unsafe fn order(st: &SystemTable) -> Vec<u16> {
    let order = unsafe { vars::read(st, &VariableVendor::GLOBAL_VARIABLE.0, "BootOrder") }.unwrap_or_default();
    order.chunks_exact(2).take(MAX.into()).map(|n| u16::from_le_bytes([n[0], n[1]])).collect()
}

/// What the firmware's own boot menu starts.
unsafe fn options(st: &SystemTable) -> Vec<Starts> {
    let all = unsafe { order(st) }.into_iter().filter_map(|n| load::read(&unsafe { option(st, n) }?));
    all.filter(Starts::listed).collect()
}

/// [`options`], or none where loader.conf hides the boot loaders.
pub(super) unsafe fn shown(st: &SystemTable, asks: &Asks) -> Option<Vec<Starts>> {
    (asks.conf.auto[0] != Some(false)).then(|| unsafe { options(st) })
}

/// The partition `dev` as a boot option names it, and that node of its path; none for a file system without one.
unsafe fn partition(bs: &BootServices, dev: Handle) -> Option<(Part, Vec<u8>)> {
    let last = devpath::nodes(unsafe { efi::device_path(bs, dev) }?).last()?;
    let hd = last.is(DeviceType::MEDIA, DeviceSubType::MEDIA_HARD_DRIVE);
    Some((Part::of(last.data).filter(|_| hd)?, last.bytes.to_vec()))
}

/// Those on the partition `dev`, of which the firmware reads `root` and whose entries are `entries`.
pub(super) unsafe fn on<'a>(
    bs: &BootServices,
    (dev, root): (Handle, &File),
    own: bool,
    options: &[Starts],
    entries: impl Iterator<Item = &'a Source> + Clone,
) -> Vec<Loader> {
    let Some((part, _)) = (unsafe { partition(bs, dev) }) else { return vec![] };
    let here = options.iter().filter(|o| o.on.is_some_and(|on| part.is(&on)) && !o.file.is_empty());
    let open = |f: &str| {
        let f = root.open_at(&super::find::from_top(f))?;
        let size = f.info()?.0;
        Some((f, size))
    };
    let named = here.map(|o| (o.file.clone(), o.desc.clone()));
    let boots = |f: &str| entries.clone().any(|s| programs::same(&s.boots, f));
    programs::loaders(own, named, open, boots, || entries.clone().any(|s| is_limines(&s.name)))
}

/// Has the firmware start `l` of the partition `dev` next, by the option it has for it or one of psboot's, and restarts.
/// Returns only why it cannot.
pub(super) unsafe fn start(st: &SystemTable, bs: &BootServices, asks: &Asks, dev: Handle, l: &Loader) -> String {
    if let Err(why) = unsafe { next(st, bs, dev, &l.file, &[]) } {
        return why;
    }
    unsafe {
        taken(st, asks, &l.id);
        ((*st.runtime_services).reset_system)(ResetType::COLD, Status::SUCCESS, 0, null())
    }
}

/// The next start is that of `file` on the partition `dev`, with `data` for it.
pub(super) unsafe fn next(
    st: &SystemTable,
    bs: &BootServices,
    dev: Handle,
    file: &str,
    data: &[u8],
) -> Result<(), String> {
    let (part, node) = unsafe { partition(bs, dev) }.ok_or("the firmware does not name its partition")?;
    let file = super::find::from_top(file.trim_start_matches('\\'));
    let order = unsafe { order(st) };
    let (mut there, mut mine, mut free) = (None, None, None);
    for n in order.iter().copied().chain((0..MAX).filter(|n| !order.contains(n))) {
        match unsafe { option(st, n) } {
            Some(b) => {
                let Some(o) = load::read(&b) else { continue };
                let own = o.desc == MINE;
                // What an OS's own option has for it, as Windows' has, is no hindrance.
                if o.starts(&part, &file) && (load::data(&b) == Some(data) || !own && data.is_empty()) {
                    there = Some(n);
                    break;
                }
                if own {
                    mine = Some(n);
                }
            }
            None if !order.contains(&n) => free = free.or(Some(n)),
            None => {}
        }
    }
    let set = |name: &str, data: &[u8]| {
        unsafe { vars::set_firmware(st, name, data) }.map_err(|s| format!("{name}: the firmware says {:#x}", s.0))
    };
    let n = match there {
        Some(n) => n,
        None => {
            let n = mine.or(free).ok_or("no Boot#### is free")?;
            set(&format!("Boot{n:04X}"), &load::with_path(MINE, &load::path_from(node, &file), data))?;
            n
        }
    };
    set("BootNext", &n.to_le_bytes())
}
