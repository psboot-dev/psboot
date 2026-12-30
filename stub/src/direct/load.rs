//! The entry read into memory, and what else a boot of it takes: the count, the random seed, the measurements.
use super::Why;
use super::find::{Source, info, resolve};
use super::options::{Options, arguments};
use crate::efi::{self, Pages, pages_of, tables};
use crate::file::{self, File};
use crate::tpm::{self, PCR_KERNEL_IMAGE, PCR_KERNEL_PARAMETERS, PCR_LOADER_CONF, PCR_SMBIOS, bytes};
use crate::vars::{self, LOADER, ucs2};
use crate::{addon, devpath, dt, initrd, measure, security};
use alloc::format;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::null;
use psboot_formats::bls::{Entry, next, words};
use psboot_formats::uki::Source as _;
use psboot_formats::{cpio, fdt, gpt, mkdir, pe, seed, smbios, uki};
use uefi_raw::protocol::file_system::FileAttribute;
use uefi_raw::protocol::rng::RngProtocol;
use uefi_raw::table::boot::{BootServices, MemoryType};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Handle, Status, guid};

const SMBIOS: Guid = guid!("eb9d2d31-2d88-11d3-9a16-0090273fc14d");
const SMBIOS3: Guid = guid!("f2fd1544-9794-4a2c-992e-e5bbcf20e394");

/// The firmware's SMBIOS table.
pub(super) fn smbios(st: &SystemTable) -> Option<&'static [u8]> {
    // The entry point's size, and in it the table's size and address, each with its own size.
    let entry = |g, size, (len, len_n), (at, at_n)| {
        let p = tables(st).iter().find(|t| t.vendor_guid == g)?.vendor_table as *const u8;
        let e = unsafe { core::slice::from_raw_parts(p, size) };
        Some((gpt::le(e, at, at_n) as *const u8, gpt::le(e, len, len_n) as usize))
    };
    let table = entry(SMBIOS3, 0x18, (0x0c, 4), (0x10, 8)).or_else(|| entry(SMBIOS, 0x1f, (0x16, 2), (0x18, 4)));
    table.filter(|(p, _)| !p.is_null()).map(|(p, len)| unsafe { core::slice::from_raw_parts(p, len) })
}

/// The structures of it that systemd-boot measures.
pub(super) fn machine(st: &SystemTable) -> Vec<Vec<u8>> {
    smbios(st).map(smbios::measured).unwrap_or_default()
}

/// An entry read into memory and taken by the firmware, nothing on the disk or in the variables changed yet.
pub(super) struct Ready<'a> {
    pub(super) kernel: Handle,
    /// A `linux` entry's kernel, to measure: a UKI's stub measures its own.
    linux: Option<Pages<'a>>,
    /// What [`initrd::register`] has.
    initrd: Option<Pages<'a>>,
    /// Its DeviceTree.
    pub(super) tree: Option<Pages<'a>>,
    /// Its arguments with a NUL, or empty.
    pub(super) options: Vec<u16>,
    /// The firmware's own DeviceTree.
    firmware: *const u8,
    /// The name that counts this boot.
    pub(super) counts: Option<String>,
}

/// Linux's EFI stub asks LoadFile2 for its initrd from this image version on (LINUX_EFISTUB_MAJOR_VERSION).
const TAKES_INITRD: u16 = 1;

impl Ready<'_> {
    /// Takes back what the firmware was given for it.
    pub(super) unsafe fn withdraw(&self, bs: &BootServices) {
        unsafe {
            initrd::withdraw(bs);
            if self.tree.is_some() {
                dt::restore(bs, self.firmware);
            }
        }
    }

    /// And the kernel, which does not start.
    pub(super) unsafe fn forget(&self, bs: &BootServices) {
        unsafe {
            self.withdraw(bs);
            let _ = (bs.unload_image)(self.kernel);
        }
    }
}

/// The entry's initrds, then the archive psboot.mkdir= asks for, if there is any of them.
fn initrd<'a>(bs: &'a BootServices, root: &File, e: &Entry) -> Result<Option<Pages<'a>>, Why> {
    const UNREAD: Why = "an initrd does not read";
    let mut files = vec![];
    for p in e.initrd.iter().filter(|_| !e.linux.is_empty()) {
        let (_, mut f) = resolve(root, p)?.ok_or(UNREAD)?;
        let (len, _) = f.info().filter(|(_, a)| !a.contains(FileAttribute::DIRECTORY)).ok_or(UNREAD)?;
        files.push((len as usize, move |b: &mut [u8]| f.read_at(0, b).is_ok()));
    }
    // As psboot's Linux does; [`plain`] left no other option of psboot's.
    let made = words(e).filter_map(|w| w.strip_prefix(mkdir::KEY)).last();
    let made = made.map(|v| mkdir::names(v).ok().and_then(|n| mkdir::archive(&n).ok()));
    let made = made.map(|a| a.ok_or("directories it cannot name")).transpose()?;
    let mut archive = made.as_ref().map(|a| {
        let copy = move |b: &mut [u8]| {
            b.copy_from_slice(a);
            true
        };
        (a.len(), copy)
    });
    let mut parts: Vec<(usize, initrd::Fill)> = files.iter_mut().map(|(len, f)| (*len, f as initrd::Fill)).collect();
    parts.extend(archive.iter_mut().map(|(len, f)| (*len, f as initrd::Fill)));
    if parts.is_empty() {
        return Ok(None);
    }
    initrd::read(bs, &mut parts).map_err(|_| "no memory for the initrd")?.ok_or(UNREAD).map(Some)
}

pub(super) unsafe fn load<'a>(
    st: &SystemTable,
    bs: &'a BootServices,
    image: Handle,
    sb: bool,
    options: &Options,
    (dev, root): (Handle, &File),
    (source, e): &(Source, Entry),
) -> Result<Ready<'a>, Why> {
    let read = |p: &str| unsafe { addon::read(bs, root.raw(), &file::path(p)?) };
    let own = format!("{}\\{}", source.dir, source.name);
    let boots = &source.boots;
    let counts = next(&source.name).filter(|_| {
        let info = file::path(&own).and_then(|p| root.open(&p)).and_then(|f| f.info());
        info.is_some_and(|(_, a)| !a.contains(FileAttribute::READ_ONLY))
    });
    if options.counted && counts.is_some() {
        return Err("psboot.count=always, which names the entry counted in its arguments");
    }
    let is_linux = !e.linux.is_empty();
    let mut at = file::path(boots).ok_or("a path the firmware cannot take")?;
    let mut f = root.open(&at).ok_or("the kernel does not read")?;
    let uki_line = match is_linux {
        true => {
            let s = uki::sections(&mut f).map_err(|_| "the kernel is no EFI program")?;
            if s.iter().any(|s| s.name == ".linux") {
                return Err("a UKI where the entry says linux");
            }
            None
        }
        false if e.program => None,
        false => Some(info(&mut f, e.profile)?.ok_or("the UKI does not read")?.cmdline),
    };
    drop(f);
    let mut options = match e.program {
        true => e.options.join(" "),
        false => arguments(e, source.implied, &options.pass, uki_line.as_deref(), sb)?,
    };
    let data = read(boots).ok_or("the kernel does not read")?;
    let version = pe::Headers::read(&data).and_then(|h| efi::le16(&data, h.opt + 44)).unwrap_or(0);
    if is_linux && !e.initrd.is_empty() && version < TAKES_INITRD {
        return Err("a kernel too old to take an initrd from here");
    }
    // The image is named as its file is once the boot is counted.
    if let Some(to) = counts.as_ref().filter(|_| *boots == own) {
        at = file::path(&format!("{}\\{to}", source.dir)).ok_or("a path the firmware cannot take")?;
    }
    let device = unsafe { efi::device_path(bs, dev) }.unwrap_or_default();
    let path = unsafe { devpath::with_file(bs, device, at.chars().iter().copied()) }.map_err(|_| "no memory")?;
    let initrd = initrd(bs, root, e)?;
    // As psboot's Linux: only arm64 kernels take one, and under Secure Boot none, as nothing signs it.
    let tree = match e.devicetree.as_ref().filter(|_| cfg!(target_arch = "aarch64") && !sb) {
        Some(p) => {
            let file = resolve(root, p)?.filter(|(_, f)| f.info().is_some_and(|(len, _)| len <= fdt::MAX));
            let tree = file.and_then(|(at, _)| read(&at)).filter(|d| dt::whole(d));
            Some(tree.ok_or("the entry's DeviceTree does not read")?)
        }
        None => None,
    };
    let kernel = unsafe { security::load(bs, image, path, &data, sb, false) };
    let kernel = kernel.map_err(|_| "the firmware does not take the kernel")?;
    if initrd.as_ref().is_some_and(|i| unsafe { initrd::register(bs, i, true) }.is_err()) {
        unsafe { initrd::withdraw(bs) };
        let _ = unsafe { (bs.unload_image)(kernel) };
        return Err("no memory for the initrd");
    }
    if e.profile > 0 {
        options = format!("@{} {options}", e.profile).trim_end().to_string();
    }
    let options = if options.is_empty() { vec![] } else { ucs2(&options) };
    let firmware = dt::firmware(st).map_or(null(), <[u8]>::as_ptr);
    Ok(Ready { kernel, linux: is_linux.then_some(data), initrd, tree, options, firmware, counts })
}

const SEED_TABLE: Guid = guid!("1ce1e5bc-7ceb-42f2-81e5-8aadf180f57b");

/// The random seed of the ESP `root` replaced and, on the disk, given to the kernel, with the one a boot loader before
/// gave it. As systemd-boot, only with random bytes of the firmware's, or without Secure Boot a system token.
pub(super) unsafe fn random(st: &SystemTable, bs: &BootServices, root: &File, sb: bool) -> Option<()> {
    let mut f = root.open_to_write(&file::path("\\loader\\random-seed")?)?;
    if f.info()?.1.contains(FileAttribute::READ_ONLY) {
        return None;
    }
    let old = f.read(seed::MAX)?;
    let mut more = [0u8; seed::SIZE];
    let has_rng = unsafe { efi::locate::<RngProtocol>(bs, &RngProtocol::GUID) }.is_some_and(|r| {
        let get = unsafe { (*r).get_rng };
        unsafe { get(r, core::ptr::null(), more.len(), more.as_mut_ptr()) == Status::SUCCESS }
    });
    let token = unsafe { vars::read(st, &LOADER, "LoaderSystemToken") }.unwrap_or_default();
    if !has_rng && (sb || old.len() < seed::SIZE || token.len() < seed::SIZE) {
        return None;
    }
    let mut more = more.to_vec();
    if let Some(t) = tables(st).iter().find(|t| t.vendor_guid == SEED_TABLE) {
        let len = unsafe { t.vendor_table.cast::<u32>().read_unaligned() };
        more.extend_from_slice(unsafe {
            core::slice::from_raw_parts(t.vendor_table.cast::<u8>().add(4), (len as usize).min(seed::MAX as usize))
        });
    }
    // Nothing of a longer one stays.
    let mut new = vec![0; old.len().max(seed::SIZE)];
    new[..seed::SIZE].copy_from_slice(&seed::next(&old, &token, &more));
    if !f.write(&new) {
        return None;
    }
    // LINUX_EFI_RANDOM_SEED_TABLE_GUID's: the size, then the seed.
    let table = [&(seed::SIZE as u32).to_le_bytes()[..], &seed::kernel(&old, &token, &more)].concat();
    unsafe {
        let p = pages_of(bs, table.len(), MemoryType::ACPI_RECLAIM).ok()?;
        p.copy_from_nonoverlapping(table.as_ptr(), table.len());
        efi::ok((bs.install_configuration_table)(&SEED_TABLE, p.cast())).ok()
    }
}

/// The event tags systemd-boot measures loader.conf and SMBIOS structures with (tpm2-pcr.h).
const LOADER_CONF: u32 = 0xf5bc_582a;
const SMBIOS_TYPES: [(u8, u32); 3] = [(1, 0xd5cb_7cbc), (2, 0xe0d4_7bc8), (11, 0xc0b3_bd23)];

/// What systemd-boot measures, and of a `linux` entry the kernel and initrd as psboot's Linux does. When one fails, each
/// of these PCRs is marked as failed; false when even that fails.
pub(super) unsafe fn measured(bs: &BootServices, machine: &[Vec<u8>], conf: Option<&[u8]>, r: &Ready<'_>) -> bool {
    unsafe {
        if tpm::find(bs).is_none() {
            return true;
        }
        let mut all = true;
        for s in machine {
            if let Some((_, tag)) = SMBIOS_TYPES.iter().find(|(t, _)| *t == s[0]) {
                all &= tpm::tagged(bs, PCR_SMBIOS, *tag, s, bytes(&ucs2("SMBIOS")));
            }
        }
        if let Some(c) = conf {
            all &= tpm::tagged(bs, PCR_LOADER_CONF, LOADER_CONF, c, bytes(&ucs2("loader.conf")));
        }
        // For no initrd psboot's Linux has an empty archive.
        let parts = r.linux.as_deref().map(|l| [("linux", l), ("initrd", r.initrd.as_deref().unwrap_or(cpio::EMPTY))]);
        for (name, data) in parts.into_iter().flatten() {
            let what = ucs2(&format!(".{name}"));
            all &= tpm::measure(bs, PCR_KERNEL_IMAGE, format!(".{name}\0").as_bytes(), &what);
            all &= tpm::measure(bs, PCR_KERNEL_IMAGE, data, &what);
        }
        if let [options @ .., 0] = &r.options[..] {
            all &= measure::options(bs, options);
        }
        let pcrs = [PCR_SMBIOS, PCR_LOADER_CONF, PCR_KERNEL_IMAGE, PCR_KERNEL_PARAMETERS];
        all || pcrs.into_iter().fold(true, |ok, pcr| tpm::failed(bs, pcr) && ok)
    }
}
