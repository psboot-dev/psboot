//! The entry read into memory, and what else a boot of it takes: the count, the random seed, the measurements.
use super::find::{Source, info, resolve};
use super::options::{Options, arguments};
use super::{Why, remote};
use crate::efi::{self, Pages, pages_of, tables};
use crate::file::{self, File};
use crate::fs::crypt::{self, Keyed};
use crate::pe::{Pe, loaded};
use crate::tpm::{self, PCR_KERNEL_IMAGE, PCR_KERNEL_PARAMETERS, PCR_LOADER_CONF, PCR_SMBIOS, bytes};
use crate::vars::{self, LOADER, ucs2};
use crate::{addon, devpath, dt, initrd, measure, security};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::mem::ManuallyDrop;
use core::ops::Range;
use core::ptr::null;
use psboot_formats::bls::{Entry, next, words};
use psboot_formats::uki::{Source as _, decoded};
use psboot_formats::{cpio, extra, fdt, mkdir, pe, seed, smbios, uki};
use psboot_luks::Secret;
use uefi_raw::protocol::file_system::FileAttribute;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::protocol::rng::RngProtocol;
use uefi_raw::table::boot::{BootServices, MemoryType};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Handle, Status, guid};

/// The structures of the firmware's SMBIOS table that systemd-boot measures.
pub(super) fn machine(st: &SystemTable) -> Vec<Vec<u8>> {
    efi::smbios(st).map(smbios::measured).unwrap_or_default()
}

/// An entry read into memory and taken by the firmware, nothing on the disk or in the variables changed yet.
pub(super) struct Ready<'a> {
    pub(super) kernel: Handle,
    /// A `linux` entry's kernel, to measure: a UKI's stub measures its own.
    linux: Option<Pages<'a>>,
    /// Before the initrd, which it wipes.
    _keyed: Option<Keyed>,
    /// What [`initrd::register`] has.
    initrd: Option<Pages<'a>>,
    archives: Vec<Archive>,
    _addons: Vec<addon::Given<'a>>,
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

/// A part of the initrd: its length, and what fills it.
type Part<'a> = (usize, Box<dyn FnMut(&mut [u8]) -> bool + 'a>);

fn part<'a>(b: Vec<u8>) -> Part<'a> {
    let len = b.len();
    let fill = move |to: &mut [u8]| {
        to.copy_from_slice(&b);
        true
    };
    (len, Box::new(fill))
}

fn part_of<'a>(mut f: File, len: u64) -> Part<'a> {
    (len as usize, Box::new(move |b| f.read_at(0, b).is_ok()))
}

/// An archive in the initrd: the PCR it is measured into, where it is and what systemd-boot calls it.
type Archive = (u32, Range<usize>, &'static str);

/// The entry's initrds, or for a UKI the archives of its `extra` files, then the archive psboot.mkdir= asks for, if there
/// is any of them, and last `keys`, the archive with a passphrase.
fn initrd<'a>(
    st: &SystemTable,
    bs: &'a BootServices,
    root: &File,
    e: &Entry,
    keys: Option<Secret>,
) -> Result<(Option<Pages<'a>>, Vec<Archive>), Why> {
    const UNREAD: Why = "an initrd does not read";
    let (mut parts, mut archives): (Vec<Part>, _) = (vec![], vec![]);
    for p in e.initrd.iter().filter(|_| !e.linux.is_empty()) {
        let (_, f) = resolve(root, p)?.ok_or(UNREAD)?;
        let (len, _) = f.info().filter(|(_, a)| !a.contains(FileAttribute::DIRECTORY)).ok_or(UNREAD)?;
        parts.push(part_of(f, len));
    }
    let mut at = 0;
    for (n, set) in extras(st, root, e).into_iter().enumerate().filter(|(_, set)| !set.is_empty()) {
        let start = at;
        parts.extend(
            set.into_iter().chain([part(cpio::EMPTY.into())]).inspect(|(len, _)| at += len.next_multiple_of(4)),
        );
        let (_, to, what) = &extra::ENTRY[n];
        archives.push((to.pcr, start..at, *what));
    }
    // As psboot's Linux does.
    let made = words(e).filter_map(|w| w.strip_prefix(mkdir::KEY)).last();
    let made = made.map(|v| mkdir::names(v).ok().and_then(|n| mkdir::archive(&n).ok()));
    parts.extend(made.map(|a| a.map(part).ok_or("directories it cannot name")).transpose()?);
    // A kernel without an initrd asks for none.
    if parts.is_empty() && (!is_uki(e) || keys.is_none()) {
        return Ok((None, archives));
    }
    parts.extend(keys.map(|k| -> Part { (k.len(), Box::new(move |to| (to.copy_from_slice(&k), true).1)) }));
    let mut parts: Vec<(usize, initrd::Fill)> = parts.iter_mut().map(|(len, f)| (*len, &mut **f as _)).collect();
    let all = initrd::read(bs, &mut parts).map_err(|_| "no memory for the initrd")?.ok_or(UNREAD)?;
    Ok((Some(all), archives))
}

/// Whether the entry gets the passphrase of the volume that it is on, as from psboot's Linux: no EFI program, nothing that
/// the network sends, no entry that was changed, nor under Secure Boot (`sb`) a kernel whose initrd and arguments nothing
/// signs.
fn trusted((source, e): &(Source, Entry), sb: bool) -> bool {
    !e.program && e.uki_url.is_none() && !source.edited && (!sb || is_uki(e))
}

/// Whether the entry boots a UKI, which takes `extra`.
fn is_uki(e: &Entry) -> bool {
    e.linux.is_empty() && !e.program
}

/// A UKI's `extra` files but its addons, those of each kind as an archive holds them; what is none is left out.
fn extras<'a>(st: &SystemTable, root: &File, e: &Entry) -> [Vec<Part<'a>>; 3] {
    let mut sets = [vec![], vec![], vec![]];
    let mut ino = 1;
    for p in e.extra.iter().filter(|p| is_uki(e) && !is_addon(p)) {
        let file = resolve(root, p).ok().flatten().and_then(|(_, f)| Some((f.named()?, f)));
        let file = file.filter(|((.., a), _)| !a.contains(FileAttribute::DIRECTORY));
        let packed = file.and_then(|((name, len, _), f)| {
            let n = extra::of_entry(&name, len)?;
            let to = &extra::ENTRY[n].1;
            let head = [to.dirs(&mut ino).ok()?, to.file(&mut ino, &name, len).ok()?].concat();
            sets[n].extend([part(head), part_of(f, len)]);
            Some(())
        });
        if packed.is_none() {
            left_out(st, p);
        }
    }
    sets
}

fn is_addon(path: &str) -> bool {
    path.to_lowercase().ends_with(extra::ADDON)
}

fn left_out(st: &SystemTable, path: &str) {
    efi::print(st, &ucs2(&format!("psboot-stub: extra {path}: left out\r\n")));
}

/// A UKI's `extra` addons, handed to its stub.
unsafe fn addons<'a>(st: &SystemTable, bs: &'a BootServices, root: &File, e: &Entry) -> Vec<addon::Given<'a>> {
    let given = |p: &String| {
        let (at, _) = resolve(root, p).ok().flatten()?;
        let data = root.open_at(&at)?.pages(bs)?;
        unsafe { addon::Given::new(bs, at.rsplit('\\').next()?, data) }.ok()
    };
    // As systemd-boot, none for a UKI from the network.
    let all = e.extra.iter().filter(|p| is_uki(e) && e.uki_url.is_none() && is_addon(p));
    all.filter_map(|p| given(p).or_else(|| (left_out(st, p), None).1)).collect()
}

pub(super) unsafe fn load<'a>(
    st: &SystemTable,
    bs: &'a BootServices,
    image: Handle,
    sb: bool,
    options: &Options,
    (dev, root): (Handle, &File),
    entry: &(Source, Entry),
) -> Result<Ready<'a>, Why> {
    let (source, e) = entry;
    let read = |p: &str| root.open_at(p)?.pages(bs);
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
    // Before anything else: what it says of itself is not known until it is here.
    let fetched = e.uki_url.as_ref().map(|url| unsafe { remote::load(bs, image, url, sb) }).transpose()?;
    let fetched = fetched.map(|h| Image(bs, h));
    let mut at = file::path(boots).ok_or("a path the firmware cannot take")?;
    let uki_line = match (&fetched, is_linux) {
        (Some(i), _) => {
            let li = unsafe { efi::protocol::<LoadedImageProtocol>(bs, i.1, &LoadedImageProtocol::GUID) };
            let of = li.and_then(|li| Pe::profile(unsafe { loaded(&*li) }, e.profile as usize));
            Some(
                of.ok_or("what the URL has is no UKI of that profile")?
                    .section(b".cmdline")
                    .map_or(String::new(), decoded),
            )
        }
        _ if e.program => None,
        (None, linux) => {
            let mut f = root.open(&at).ok_or("the kernel does not read")?;
            match linux {
                true => {
                    let s = uki::sections(&mut f).map_err(|_| "the kernel is no EFI program")?;
                    if s.iter().any(|s| s.name == ".linux") {
                        return Err("a UKI where the entry says linux");
                    }
                    None
                }
                false => Some(info(&mut f, e.profile)?.ok_or("the UKI does not read")?.cmdline),
            }
        }
    };
    let more = options.more.as_deref().filter(|_| is_linux);
    let mut options = match e.program {
        true => e.options.join(" "),
        false => arguments(e, source.implied, options, uki_line.as_deref(), sb)?,
    };
    if let Some(more) = more {
        options = format!("{options} {more}").trim_start().into();
    }
    let data = match &fetched {
        Some(_) => None,
        None => Some(read(boots).ok_or("the kernel does not read")?),
    };
    let version = data.as_deref().and_then(|d| efi::le16(d, pe::Headers::read(d)?.opt + 44)).unwrap_or(0);
    if is_linux && !e.initrd.is_empty() && version < TAKES_INITRD {
        return Err("a kernel too old to take an initrd from here");
    }
    // The image is named as its file is once the boot is counted.
    if let Some(to) = counts.as_ref().filter(|_| *boots == own) {
        at = file::path(&format!("{}\\{to}", source.dir)).ok_or("a path the firmware cannot take")?;
    }
    let keys = crypt::keys(dev, &options).filter(|_| trusted(entry, sb));
    let has_keys = keys.is_some();
    let (mut initrd, archives) = initrd(st, bs, root, e, keys)?;
    let keyed = initrd.as_mut().filter(|_| has_keys).map(Keyed::new);
    // As psboot's Linux: only arm64 kernels take one, and under Secure Boot none, as nothing signs it.
    let tree = match e.devicetree.as_ref().filter(|_| cfg!(target_arch = "aarch64") && !sb) {
        Some(p) => {
            let file = resolve(root, p)?.filter(|(_, f)| f.info().is_some_and(|(len, _)| len <= fdt::MAX));
            let tree = file.and_then(|(at, _)| read(&at)).filter(|d| dt::whole(d));
            Some(tree.ok_or("the entry's DeviceTree does not read")?)
        }
        None => None,
    };
    let kernel = match (fetched, &data) {
        (None, Some(data)) => {
            let device = unsafe { efi::device_path(bs, dev) }.unwrap_or_default();
            let path = devpath::with_file(device, at.chars().iter().copied());
            let kernel = unsafe { security::load(bs, image, path.as_ptr().cast(), data, sb, false) };
            Image(bs, kernel.map_err(|_| "the firmware does not take the kernel")?)
        }
        (fetched, _) => fetched.ok_or("nothing to boot")?,
    };
    if initrd.as_ref().is_some_and(|i| unsafe { initrd::register(bs, i, true) }.is_err()) {
        unsafe { initrd::withdraw(bs) };
        return Err("no memory for the initrd");
    }
    if e.profile > 0 {
        options = format!("@{} {options}", e.profile).trim_end().to_string();
    }
    let options = if options.is_empty() { vec![] } else { ucs2(&options) };
    let firmware = dt::firmware(st).map_or(null(), <[u8]>::as_ptr);
    let addons = unsafe { addons(st, bs, root, e) };
    let (kernel, linux) = (kernel.keep(), data.filter(|_| is_linux));
    Ok(Ready { kernel, linux, _keyed: keyed, initrd, archives, _addons: addons, tree, options, firmware, counts })
}

/// An image that the firmware has loaded, taken back if it is not to start.
struct Image<'a>(&'a BootServices, Handle);

impl Image<'_> {
    fn keep(self) -> Handle {
        ManuallyDrop::new(self).1
    }
}

impl Drop for Image<'_> {
    fn drop(&mut self) {
        let _ = unsafe { (self.0.unload_image)(self.1) };
    }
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
        for (pcr, at, what) in &r.archives {
            let archive = r.initrd.as_deref().and_then(|i| i.get(at.clone())).unwrap_or_default();
            all &= tpm::measure(bs, *pcr, archive, &ucs2(what));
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
        let own = r.archives.iter().map(|a| a.0).filter(|p| !pcrs.contains(p));
        all || pcrs.into_iter().chain(own).fold(true, |ok, pcr| tpm::failed(bs, pcr) && ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_gets_a_passphrase() {
        let linux = Entry { linux: "/vmlinuz".into(), ..Default::default() };
        let uki = Entry { efi: Some("/a.efi".into()), ..Default::default() };
        let url = Entry { uki_url: Some("http://a/a.efi".into()), ..Default::default() };
        let program = Entry { program: true, ..uki.clone() };
        let gets = |e: &Entry, edited, sb| trusted(&(Source { edited, ..Default::default() }, e.clone()), sb);
        assert_eq!([&linux, &uki, &url, &program].map(|e| gets(e, false, false)), [true, true, false, false]);
        assert_eq!([&linux, &uki, &url, &program].map(|e| gets(e, false, true)), [false, true, false, false]);
        assert_eq!([&linux, &uki].map(|e| gets(e, true, false)), [false, false]);
    }
}
