//! The OS started from here, as systemd-boot starts it, for a boot that shows no menu and whose entry is a plain one on
//! a partition of psboot's own disk that the firmware reads, but with `psboot.direct=0`. What the files and variables
//! mean is psboot-formats', as in psboot's Linux; whatever only that can do, or a doubt, leaves the boot to it.
use crate::console::{Asks, Key};
use crate::efi::{self, free_pages, pages, pages_of, tables};
use crate::file::{self, File, names};
use crate::text::Path;
use crate::tpm::{self, PCR_KERNEL_IMAGE, PCR_KERNEL_PARAMETERS, PCR_LOADER_CONF, PCR_SMBIOS, bytes};
use crate::vars::{self, LOADER, ucs2};
use crate::{addon, devpath, dt, initrd, measure, security};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::{null, null_mut};
use psboot_bootcfg::grub;
use psboot_formats::bls::{
    ARCH, Entry, counter, entry_file, grub_named, grub_vars, has_grub_vars, id_by, loader_id_by, next, parse_with,
    plain, sort_by, type2, with_uki, words,
};
use psboot_formats::io::ErrorKind;
use psboot_formats::loader::{self, MENU_ASKED, Mode, Want, boolean, passed};
use psboot_formats::psb::{TAIL, unmenued};
use psboot_formats::{cpio, gpt, mkdir, pe, seed, smbios, uki};
use uefi_raw::protocol::block::BlockIoProtocol;
use uefi_raw::protocol::file_system::{FileAttribute, SimpleFileSystemProtocol};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::protocol::rng::RngProtocol;
use uefi_raw::table::boot::{BootServices, MemoryType};
use uefi_raw::table::runtime::ResetType;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Handle, Status, guid};

/// Why psboot's Linux boots; empty where `psboot.direct=0` asks for it.
type Why = &'static str;

/// psboot's options that say nothing of a boot without a menu, or of one on UEFI.
const IDLE: [&str; 13] = [
    "menu",
    "wait",
    "quiet",
    "logo_log",
    "screen_top_offset",
    "theme",
    "ui",
    "rotate",
    "keymap",
    "kexec_device_timeout",
    "disk_first",
    "uefi",
    "direct",
];

/// The word a signed psboot.efi's command line has (psboot-build): under Secure Boot the OS gets it too.
const LOCKDOWN: &str = "lockdown=integrity";

/// What psboot's options say of an entry started from here.
#[derive(Debug, Default, PartialEq)]
struct Options {
    /// psboot.entry=.
    entry: Option<String>,
    /// The arguments for every entry; [`LOCKDOWN`] is one.
    pass: Vec<String>,
    /// psboot.count=always: psboot's Linux names the file it counted in the arguments.
    counted: bool,
}

/// The options in `words`, if they allow it, the last `psboot.direct` counting. `sb`: under Secure Boot.
fn allowed<'a>(words: impl Iterator<Item = &'a str>, sb: bool) -> Result<Options, Why> {
    let (mut on, mut other, mut bundle, mut dashes, mut o) = (true, false, false, false, Options::default());
    for w in words {
        let (k, v) = w.split_once('=').map_or((w, None), |(k, v)| (k, Some(v)));
        dashes |= w == "--";
        match k.strip_prefix("psboot.") {
            Some("entry") => o.entry = v.map(String::from).or(o.entry),
            Some("direct") => on = v.map_or(Some(true), boolean).unwrap_or(on),
            Some("count") => o.counted = v == Some("always"),
            Some("kernel") => bundle = matches!(v, Some("previous" | "bundle")),
            Some(k) => other |= !IDLE.contains(&k),
            None if passed(k, v.is_some(), dashes) => o.pass.push(w.into()),
            None => {}
        }
    }
    match (on, other || bundle) {
        (false, _) => Err(""),
        (_, true) => Err("an option for psboot"),
        // The firmware would start any kernel; psboot's Linux, locked down, only a signed one.
        _ if !sb && o.pass.iter().any(|w| w == LOCKDOWN) => Err("a lockdown without Secure Boot"),
        _ => Ok(o),
    }
}

/// `e`'s arguments as psboot's Linux gives them, with those for every entry (`pass`). `own`: its UKI's command line,
/// which alone counts under Secure Boot (`sb`): nothing is added to it, as psboot's Linux adds nothing.
fn arguments(e: &Entry, implied: bool, pass: &[String], own: Option<&str>, sb: bool) -> Result<String, Why> {
    let given = if implied { String::new() } else { e.options.join(" ") };
    let lockdown = pass.iter().any(|w| w == LOCKDOWN);
    match own {
        Some(own) if sb && !own.trim().is_empty() => return Ok(if lockdown { String::new() } else { given }),
        // psboot's Linux gives it the entry's and the word, which its stub may not take.
        Some(_) if lockdown => return Err("a UKI without a command line of its own"),
        _ => {}
    }
    let mut v: Vec<&str> = words(e).collect();
    let mut more: Vec<&str> = pass.iter().map(|w| &w[..]).filter(|w| !v.contains(w)).collect();
    if more.is_empty() {
        return Ok(given);
    }
    let mut seen = vec![];
    more.retain(|w| {
        !seen.contains(w) && {
            seen.push(*w);
            true
        }
    });
    // After a "--" they are init's.
    let at = v.iter().position(|w| *w == "--").unwrap_or(v.len());
    v.splice(at..at, more);
    Ok(v.join(" "))
}

/// An entry's file.
#[derive(Clone, Default, Debug, PartialEq)]
struct Source {
    dir: String,
    name: String,
    /// The kernel or EFI program it boots, by its path on the partition.
    boots: String,
    /// It gives no kernel arguments: those it has are its UKI's own.
    implied: bool,
}

/// The entries of one partition, in boot order.
type List = Vec<(Source, Entry)>;

const ELSEWHERE: Why = "the entry asked for is not on psboot's disk";

/// The entry that boots, by its list's place in `lists` and its own there: the first `named`, else the first that one
/// of `wants` is; of those in `programs`, a list after these, only by its full name. None: the default one of the
/// first list ([`default`]). An error for a name psboot's Linux may know (another disk's entry, Windows).
fn pick(lists: &[&List], programs: &List, named: Option<&str>, wants: &[Want]) -> Result<Option<(usize, usize)>, Why> {
    let once = named.map(|n| Want { name: n.into(), good: false, once: false });
    for w in once.iter().chain(wants) {
        let is = |w: &Want, (s, e): &(Source, Entry)| {
            let dead = e.tries.is_some_and(|(left, _)| left == 0);
            w.is(&id_by(&s.name, e), &loader_id_by(&s.name, e), dead)
        };
        let at = |w: &Want| lists.iter().enumerate().find_map(|(n, l)| Some((n, l.iter().position(|x| is(w, x))?)));
        if let Some(at) = at(w) {
            return Ok(Some(at));
        }
        if let Some(n) = programs.iter().position(|(s, _)| s.name == w.name) {
            return Ok(Some((lists.len(), n)));
        }
        // One out of tries is passed over; else the name is not one of these.
        at(&Want { good: false, ..w.clone() }).ok_or(ELSEWHERE)?;
    }
    if lists.is_empty() { Err("no entries on psboot's disk") } else { Ok(None) }
}

/// The largest of GRUB's files read, as psboot's Linux.
const GRUB_MAX: u64 = 1 << 20;

/// The entry of `list`, those of the partition `root`, that boots when none is asked for, as psboot's Linux has it: the
/// one GRUB there would start, else the first.
fn default(root: &File, list: &[(Source, Entry)]) -> Result<usize, Why> {
    let read = |p: &str| match file::path(p).map(|p| root.find(&p)) {
        Some(Ok(None)) => Ok(None),
        Some(Ok(Some(mut f))) => f.text(GRUB_MAX).map(Some).ok_or("GRUB's configuration does not read"),
        _ => Err("GRUB's configuration does not read"),
    };
    let at = grub::bls_default(read)?.and_then(|want| grub_named(list, |s| s.name.clone(), &want));
    Ok(at.filter(|&i| list[i].1.tries.is_none_or(|(left, _)| left > 0)).unwrap_or(0))
}

/// The largest entry file read, as psboot's Linux.
const ENTRY_MAX: u64 = 64 << 10;
const TYPE1: &str = "\\loader\\entries";
const TYPE2: &str = "\\EFI\\Linux";

const UNREAD: Why = "an unread entry";

/// Profile `n` of the UKI in `f`; none where it is no UKI or has no such profile.
fn info(f: &mut impl uki::Source, n: u32) -> Result<Option<uki::Info>, Why> {
    match uki::info_at(f, n) {
        Err(e) if e.kind() == ErrorKind::Other => Err(UNREAD),
        r => Ok(r.ok()),
    }
}

/// The variables of GRUB's environment block on the partition `root`: none without one, as GRUB has them unset.
fn grubenv(root: &File) -> Result<Vec<(String, String)>, Why> {
    for d in grub::DIRS {
        match file::path(&format!("{d}/grubenv")).map(|p| root.find(&p)) {
            Some(Ok(None)) => {}
            Some(Ok(Some(mut f))) => {
                return f.text(GRUB_MAX).map(|t| grub::env(&t)).ok_or("GRUB's variables do not read");
            }
            _ => return Err("GRUB's variables do not read"),
        }
    }
    Ok(vec![])
}

/// Where a partition has loader/entries and EFI/Linux: in the /boot of a root, or at its top.
const TOPS: [&str; 2] = ["\\boot", ""];

/// The file an entry names `p`, from /boot, which may be a directory of the partition `root`, and its path there.
fn resolve(root: &File, p: &str) -> Result<Option<(String, File)>, Why> {
    for top in TOPS {
        let at = format!("{top}\\{}", p.trim_start_matches(['/', '\\'])).replace('/', "\\");
        match file::path(&at).map(|p| root.find(&p)) {
            Some(Ok(None)) => {}
            Some(Ok(Some(f))) => return Ok(Some((at, f))),
            _ => return Err(UNREAD),
        }
    }
    Ok(None)
}

/// The entries of the partition `root`, not in order. `state`: a UKI's CONDITION_s ([`type2`]). `boot`: it is a boot
/// partition, where systemd-boot leaves out an entry whose kernel is not there; psboot's Linux may find a root's in a
/// subvolume.
fn entries(bs: &BootServices, root: &File, state: &dyn Fn(&str) -> bool, boot: bool) -> Result<List, Why> {
    let mut v = vec![];
    let in_dir = |dir: &str, ext: &str| {
        names(bs, root, dir, |n, is_dir| !is_dir && entry_file(&n.to_lowercase(), ext))
            .ok_or("too many entries, or a directory of them that does not read")
    };
    let of = |top: &str| Ok((in_dir(&format!("{top}{TYPE1}"), "conf")?, in_dir(&format!("{top}{TYPE2}"), "efi")?));
    let mut all = vec![(TOPS[0], of(TOPS[0])?), (TOPS[1], of(TOPS[1])?)];
    // The same at the top: `boot` is a link to it, as ostree makes one.
    if all[0].1 == all[1].1 {
        all.remove(0);
    }
    let open = |p: &str| root.open(&file::path(p)?);
    let first = all.iter().find(|(top, _)| root.has(&format!("{top}{TYPE1}")));
    for (dir, name) in
        first.iter().flat_map(|(top, (confs, _))| confs.iter().map(move |n| (format!("{top}{TYPE1}"), n)))
    {
        let text = open(&format!("{dir}\\{name}")).and_then(|mut f| f.text(ENTRY_MAX)).ok_or(UNREAD)?;
        let Ok(Some(mut e)) = parse_with(&text, || None, |_| {}) else { continue };
        if has_grub_vars(&e) {
            grub_vars(&mut e, &grubenv(root)?);
        }
        e.tries = counter(name).1;
        let mut source = Source { dir, name: name.clone(), implied: e.options.is_empty(), ..Default::default() };
        if e.uki_url.is_none() {
            let Some((at, mut f)) = resolve(root, e.efi.as_ref().filter(|_| e.linux.is_empty()).unwrap_or(&e.linux))?
            else {
                if boot { continue } else { return Err("an entry's kernel that the firmware does not find") }
            };
            source.boots = at;
            if e.linux.is_empty() && !e.program {
                let info = info(&mut f, e.profile)?;
                e.program = info.is_none();
                e = with_uki(e, info);
            }
        }
        v.push((source, e));
    }
    for (dir, name) in all.iter().flat_map(|(top, (_, ukis))| ukis.iter().map(move |n| (format!("{top}{TYPE2}"), n))) {
        let boots = format!("{dir}\\{name}");
        let mut f = open(&boots).ok_or(UNREAD)?;
        let Some(first) = info(&mut f, 0)? else { continue };
        for n in 0..first.profiles {
            let Some(e) = info(&mut f, n)?.and_then(|i| type2(i, n, state)) else { continue };
            let source = Source { dir: dir.clone(), name: name.clone(), boots: boots.clone(), implied: true };
            v.push((source, Entry { efi: Some(boots.clone()), tries: counter(name).1, ..e }));
        }
    }
    Ok(v)
}

/// The disk a partition's device path is on, and the partition's GUID on a GPT.
fn on_gpt(path: &[u8]) -> Option<(&[u8], String)> {
    let last = devpath::nodes(path).last()?;
    let hd = devpath::hard_drive(last).filter(|h| h.signature_type == devpath::SIGNATURE_GUID)?;
    Some((&path[..path.len() - last.bytes.len()], gpt::guid(&hd.partition_signature)))
}

/// The start of the device whose path `is` takes, `len` bytes or a few more, and the size of its blocks.
unsafe fn start(bs: &BootServices, len: usize, is: impl Fn(&[u8]) -> bool) -> Option<(Vec<u8>, u64)> {
    let all = efi::Handles::new(bs, Some(&BlockIoProtocol::GUID));
    let h = all.iter().find(|&h| unsafe { efi::device_path(bs, h) }.is_some_and(&is))?;
    unsafe {
        let io = efi::protocol::<BlockIoProtocol>(bs, h, &BlockIoProtocol::GUID)?;
        let media = &*(*io).media;
        let len = len.next_multiple_of(media.block_size as usize);
        // Pages, for the alignment the device may want.
        let p = pages(bs, len).ok()?;
        let read = ((*io).read_blocks)(io, media.media_id, 0, len, p.cast()) == Status::SUCCESS;
        let start = read.then(|| core::slice::from_raw_parts(p, len).to_vec());
        free_pages(bs, p, len);
        Some((start?, media.block_size.into()))
    }
}

/// The most of a disk's start that a GPT of 128 entries takes: two blocks of 4096 bytes and the entries.
const GPT_START: usize = 2 * 4096 + 128 * 128;

/// How a locked LUKS volume starts, which psboot's Linux goes past too.
const LUKS: &[u8] = b"LUKS\xba\xbe";
/// Where a btrfs has its mark: its entries may be in a subvolume, which only psboot's Linux looks into.
const BTRFS: (usize, &[u8]) = (0x10040, b"_BHRfS_M");

/// Up to here an ext4's superblock says that its journal is still to be replayed.
const EXT4: usize = 1024 + 0x64;

/// Whether `b`, the [`EXT4`] first bytes of a file system or more, are of one written to when the machine stopped: a
/// firmware driver shows it without what its journal holds, which psboot's Linux replays.
fn needs_recovery(b: &[u8]) -> bool {
    const RECOVER: u32 = 4;
    let at = |n: usize| 1024 + n;
    efi::le16(b, at(0x38)) == Some(0xef53) && efi::le32(b, at(0x60)).is_some_and(|f| f & RECOVER != 0)
}

/// psboot's disk.
struct Disk<'a> {
    bs: &'a BootServices,
    path: &'a [u8],
    /// The partitions that may have entries, in the order psboot's Linux looks at them.
    parts: Vec<gpt::Entry>,
    /// The file systems the firmware reads.
    files: efi::Handles<'a>,
}

/// A partition with entries.
struct Part {
    dev: Handle,
    root: File,
    list: List,
}

impl<'a> Disk<'a> {
    /// The one with the partition `own`.
    unsafe fn of(bs: &'a BootServices, own: Handle) -> Result<Disk<'a>, Why> {
        let (path, _) = unsafe { efi::device_path(bs, own) }.and_then(on_gpt).ok_or("psboot is on no GPT partition")?;
        let start = unsafe { start(bs, GPT_START, |p| p == path) };
        let table = start.and_then(|(b, sector)| gpt::at_start(&b, sector)).ok_or("the disk's GPT does not read")?;
        let parts = gpt::TYPES.iter().flat_map(|t| table.iter().filter(move |e| e.kind == *t)).cloned().collect();
        Ok(Disk { bs, path, parts, files: efi::Handles::new(bs, Some(&SimpleFileSystemProtocol::GUID)) })
    }

    /// Those with entries, read one by one.
    fn read(&self, state: &dyn Fn(&str) -> bool) -> impl Iterator<Item = Result<Part, Why>> {
        self.parts.iter().filter_map(move |e| unsafe { self.part(e, state) }.transpose())
    }

    /// Partition `e`, if it has entries: where psboot's Linux may find some and the firmware none, an error.
    unsafe fn part(&self, e: &gpt::Entry, state: &dyn Fn(&str) -> bool) -> Result<Option<Part>, Why> {
        let is = |path: &[u8]| on_gpt(path).is_some_and(|(disk, uuid)| disk == self.path && uuid == e.uuid);
        let first = |len| unsafe { start(self.bs, len, is) }.map(|(b, _)| b);
        let starts = |at: usize, with: &[u8]| first(at + with.len()).is_some_and(|b| b[at..].starts_with(with));
        let dev = self.files.iter().find(|&h| unsafe { efi::device_path(self.bs, h) }.is_some_and(is));
        let Some((dev, root)) = dev.and_then(|h| Some((h, unsafe { File::root(self.bs, h) }?))) else {
            return if starts(0, LUKS) {
                Ok(None)
            } else {
                Err("a partition that may have entries, which the firmware does not read")
            };
        };
        if first(EXT4).is_some_and(|b| needs_recovery(&b)) {
            return Err("an ext4 that was not unmounted, whose journal the firmware does not read");
        }
        let boot = [gpt::ESP, gpt::XBOOTLDR].contains(&&e.kind[..]);
        let mut list = entries(self.bs, &root, state, boot)?;
        if list.is_empty() {
            return if !boot && starts(BTRFS.0, BTRFS.1) {
                Err("a btrfs whose subvolumes may have entries")
            } else {
                Ok(None)
            };
        }
        sort_by(&mut list, |s| s.name.clone());
        Ok(Some(Part { dev, root, list }))
    }
}

const SMBIOS: Guid = guid!("eb9d2d31-2d88-11d3-9a16-0090273fc14d");
const SMBIOS3: Guid = guid!("f2fd1544-9794-4a2c-992e-e5bbcf20e394");

/// The SMBIOS structures systemd-boot measures.
fn machine(st: &SystemTable) -> Vec<Vec<u8>> {
    // The entry point's size, and in it the table's size and address, each with its own size.
    let entry = |g, size, (len, len_n), (at, at_n)| {
        let p = tables(st).iter().find(|t| t.vendor_guid == g)?.vendor_table as *const u8;
        let e = unsafe { core::slice::from_raw_parts(p, size) };
        Some((gpt::le(e, at, at_n) as *const u8, gpt::le(e, len, len_n) as usize))
    };
    let table = entry(SMBIOS3, 0x18, (0x0c, 4), (0x10, 8)).or_else(|| entry(SMBIOS, 0x1f, (0x16, 2), (0x18, 4)));
    let table = table.filter(|(p, _)| !p.is_null()).map(|(p, len)| unsafe { core::slice::from_raw_parts(p, len) });
    table.map(smbios::measured).unwrap_or_default()
}

/// An entry read into memory and taken by the firmware, nothing on the disk or in the variables changed yet.
struct Ready<'a> {
    kernel: Handle,
    /// A `linux` entry's kernel and initrd: a UKI's stub measures its own.
    parts: Option<[&'static [u8]; 2]>,
    /// Its DeviceTree.
    tree: Option<&'static [u8]>,
    /// Its arguments with a NUL, or empty.
    options: Vec<u16>,
    source: &'a Source,
    /// The name that counts this boot.
    counts: Option<String>,
}

/// Linux's EFI stub asks LoadFile2 for its initrd from this image version on (LINUX_EFISTUB_MAJOR_VERSION).
const TAKES_INITRD: u16 = 1;

unsafe fn load<'a>(
    bs: &BootServices,
    image: Handle,
    sb: bool,
    options: &Options,
    (dev, root): (Handle, &File),
    (source, e): &'a (Source, Entry),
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
    let version = pe::Headers::read(data).and_then(|h| efi::le16(data, h.opt + 44)).unwrap_or(0);
    if is_linux && !e.initrd.is_empty() && version < TAKES_INITRD {
        return Err("a kernel too old to take an initrd from here");
    }
    // The image is named as its file is once the boot is counted.
    if let Some(to) = counts.as_ref().filter(|_| *boots == own) {
        at = file::path(&format!("{}\\{to}", source.dir)).ok_or("a path the firmware cannot take")?;
    }
    let device = unsafe { efi::device_path(bs, dev) }.unwrap_or_default();
    let path = unsafe { devpath::with_file(bs, device, at.chars().iter().copied()) }.map_err(|_| "no memory")?;
    let mut initrds = vec![];
    for p in e.initrd.iter().filter(|_| is_linux) {
        initrds.push(resolve(root, p)?.and_then(|(at, _)| read(&at)).ok_or("an initrd does not read")?);
    }
    // As psboot's Linux does; [`plain`] left no other option of psboot's.
    if let Some(v) = words(e).filter_map(|w| w.strip_prefix(mkdir::KEY)).last() {
        let more = mkdir::names(v).ok().and_then(|n| mkdir::archive(&n).ok()).ok_or("directories it cannot name")?;
        initrds.push(more.leak());
    }
    // As psboot's Linux: only arm64 kernels take one, and under Secure Boot none, as nothing signs it.
    let tree = match e.devicetree.as_ref().filter(|_| cfg!(target_arch = "aarch64") && !sb) {
        Some(p) => {
            let file = resolve(root, p)?.filter(|(_, f)| f.info().is_some_and(|(len, _)| len <= dt::MAX));
            let tree = file.and_then(|(at, _)| read(&at)).filter(|d| dt::whole(d));
            Some(tree.ok_or("the entry's DeviceTree does not read")?)
        }
        None => None,
    };
    let kernel = unsafe { security::load(bs, image, path, data, sb, false) };
    let kernel = kernel.map_err(|_| "the firmware does not take the kernel")?;
    if unsafe { initrd::install(bs, &initrds, true) }.is_err() {
        let _ = unsafe { (bs.unload_image)(kernel) };
        return Err("no memory for the initrd");
    }
    if e.profile > 0 {
        options = format!("@{} {options}", e.profile).trim_end().to_string();
    }
    let options = if options.is_empty() { vec![] } else { ucs2(&options) };
    // For none psboot's Linux has an empty archive.
    let joined = if initrds.is_empty() { cpio::EMPTY } else { initrd::get() };
    Ok(Ready { kernel, parts: is_linux.then_some([data, joined]), tree, options, source, counts })
}

const SEED_TABLE: Guid = guid!("1ce1e5bc-7ceb-42f2-81e5-8aadf180f57b");

/// The random seed of the ESP `root` replaced and, on the disk, given to the kernel, with the one a boot loader before
/// gave it. As systemd-boot, only with random bytes of the firmware's, or without Secure Boot a system token.
unsafe fn random(st: &SystemTable, bs: &BootServices, root: &File, sb: bool) -> Option<()> {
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
unsafe fn measured(bs: &BootServices, machine: &[Vec<u8>], conf: Option<&[u8]>, r: &Ready) -> bool {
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
        for (name, data) in ["linux", "initrd"].into_iter().zip(r.parts.into_iter().flatten()) {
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

/// Whether the ESP `root` has a loader for removable media that is not psboot, nor shim before it.
fn other_default(root: &File, li: &LoadedImageProtocol) -> bool {
    let default = format!("\\EFI\\BOOT\\BOOT{ARCH}.efi");
    let mut this = Path::new();
    let started = unsafe { addon::file_path(li.file_path, &mut this) }
        && String::from_utf16_lossy(this.chars()).eq_ignore_ascii_case(&default);
    let psboot = |p: &str| {
        let mut f = root.open(&file::path(p)?)?;
        let all = uki::sections(&mut f).ok()?;
        let magic = uki::text(&mut f, all.iter().find(|s| s.name == ".sdmagic")?).ok()?;
        Some(magic.as_bytes().starts_with(crate::magic_of_psboot()))
    };
    let is_psboot = |p: &str| psboot(p) == Some(true);
    root.has(&default) && !started && !is_psboot(&default) && !is_psboot(&format!("\\EFI\\BOOT\\grub{ARCH}.efi"))
}

const SHELL: &str = "auto-efi-shell";
const REMOVABLE: &str = "auto-efi-default";

/// systemd-boot's own entry `id` for an EFI program on the ESP, which starts from here; none for its others.
fn program(id: &str) -> Option<(Source, Entry)> {
    let boots = match id {
        SHELL => format!("\\shell{ARCH}.efi"),
        REMOVABLE => format!("\\EFI\\BOOT\\BOOT{ARCH}.efi"),
        _ => return None,
    };
    let e = Entry { efi: Some(boots.clone()), id: Some(id.into()), program: true, ..Default::default() };
    Some((Source { name: id.into(), boots, ..Default::default() }, e))
}

const WINDOWS: &str = "\\EFI\\Microsoft\\Boot\\bootmgfw.efi";

/// Whether the program `boots` is Windows' loader by another name, as its setup makes it the one for removable media: it
/// has the size of the one that is there.
fn windows(root: &File, boots: &str) -> bool {
    let size = |p: &str| Some(root.open(&file::path(p)?)?.info()?.0);
    size(WINDOWS).is_some_and(|n| size(boots) == Some(n))
}

/// The ids of systemd-boot's own entries that psboot boots too, asked for once.
fn auto(st: &SystemTable, root: &File, li: &LoadedImageProtocol, conf: &loader::Conf) -> Vec<String> {
    const TO_FIRMWARE: u8 = 1;
    let global = uefi_raw::table::runtime::VariableVendor::GLOBAL_VARIABLE.0;
    let indications = unsafe { vars::read(st, &global, "OsIndicationsSupported") };
    let firmware = indications.is_some_and(|v| v.first().is_some_and(|b| b & TO_FIRMWARE != 0));
    let [entries, to_firmware, restart, off] = conf.auto.map(|a| a != Some(false));
    let all = [
        ("auto-windows", entries && root.has(WINDOWS)),
        (SHELL, entries && root.has(&format!("\\shell{ARCH}.efi"))),
        (REMOVABLE, entries && other_default(root, li)),
        ("auto-reboot-to-firmware-setup", to_firmware && firmware),
        ("auto-poweroff", off),
        ("auto-reboot", restart),
    ];
    all.into_iter().filter(|(_, there)| *there).map(|(id, _)| id.into()).collect()
}

/// Directories in psboot's own that say nothing of a boot without a menu, but for a plugin in one.
const FOR_MENU: [&str; 5] = ["plugins", "themes", "icons", "fonts", "pads"];

/// psboot's directory holds a plugin that a boot without a menu may need ([`unmenued`]) or a kernel bundle, or may.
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
/// partition has another. `own`: the words of the stub's own command line.
pub unsafe fn boot(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    sb: bool,
    own: &str,
    key: &mut Key,
) -> bool {
    match unsafe { try_boot(st, bs, image, li, sb, own, key) } {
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
    sb: bool,
    own: &str,
    key: &mut Key,
) -> Result<(), Why> {
    let asks = unsafe { Asks::read(st, bs, li) };
    let words = asks.words(own, sb);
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
    if key.asked {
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
        None => (0, default(&parts[0].root, &parts[0].list)?),
    };
    let ids = |list: &List| list.iter().map(|(s, e)| loader_id_by(&s.name, e)).collect::<Vec<_>>();
    let mut ids = parts.get(n).or(parts.first()).map(|p| ids(&p.list)).unwrap_or_default();
    ids.extend(auto);
    if n == parts.len() {
        let root = unsafe { File::root(bs, li.device_handle) }.ok_or("psboot's partition does not read")?;
        parts.push(Part { dev: li.device_handle, root, list: programs });
    }
    let Part { dev, root, list } = parts.swap_remove(n);
    let picked = &list[at];
    plain(&picked.1)?;
    if picked.1.program && windows(&root, &picked.0.boots) {
        return Err("the entry starts Windows");
    }
    let ready = unsafe { load(bs, image, sb, &options, (dev, &root), picked) }?;
    let firmware = dt::firmware(st).map_or(null(), <[u8]>::as_ptr);
    let withdraw = || unsafe {
        initrd::withdraw(bs);
        if ready.tree.is_some() {
            dt::restore(bs, firmware);
        }
    };
    let forget = || unsafe {
        withdraw();
        let _ = (bs.unload_image)(ready.kernel);
    };
    if unsafe { key.waited(st, bs) } {
        forget();
        unsafe { vars::not_direct(st, MENU_ASKED) };
        return Ok(());
    }

    if ready.tree.is_some_and(|d| unsafe { dt::install(bs, d) }.is_err()) {
        forget();
        return Err("the firmware does not take the entry's DeviceTree");
    }

    // From here on the disk and the variables change.
    let Source { dir, name, .. } = ready.source;
    let mut counted = None;
    if let Some(to) = &ready.counts {
        let f = file::path(&format!("{dir}\\{name}")).and_then(|p| root.open_to_write(&p));
        counted = f.and_then(|mut f| f.rename(to).then_some(f));
        if counted.is_none() {
            forget();
            return Err("the boot could not be counted");
        }
    }
    let _ = unsafe { random(st, bs, &esp, sb) };
    if !unsafe { measured(bs, &machine, asks.text.as_deref(), &ready) } {
        // psboot's Linux counts it.
        if let Some(f) = &mut counted {
            f.rename(name);
        }
        forget();
        return Err("the TPM neither measures what boots nor marks that as failed");
    }
    let id = loader_id_by(name, &picked.1);
    if asks.asked.entry.is_some() {
        unsafe { vars::forget_one_shot(st) };
    } else if loader::saving(&asks.asked, &asks.conf) && asks.asked.last.as_ref() != Some(&id) {
        unsafe { vars::save_last(st, &id) };
    }
    // From the top of the boot partition, which a root's /boot is.
    let top = dir.strip_prefix(TOPS[0]).filter(|_| !["\\EFI", "\\loader"].iter().any(|d| root.has(d))).unwrap_or(dir);
    drop(counted);
    let counted = ready.counts.as_ref().map(|to| format!("{top}\\{to}"));
    drop((root, esp, parts));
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
    let left = ready.counts.as_ref().and(picked.1.tries).map(|(left, _)| left);
    unsafe {
        if !ended {
            efi::print(st, &ucs2(&format!("psboot-stub: {why}\r\n")));
            if asks.conf.on_error.restarts(left) {
                let _ = (bs.stall)(5_000_000);
                ((*st.runtime_services).reset_system)(ResetType::COLD, Status::SUCCESS, 0, null());
            }
        }
        withdraw();
        vars::undo_direct(st);
        vars::not_direct(st, &why);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entry and the arguments for every one.
    fn of(words: &str, sb: bool) -> Result<(String, String), Why> {
        allowed(words.split_whitespace(), sb).map(|o| (o.entry.unwrap_or_default(), o.pass.join(" ")))
    }

    #[test]
    fn options_that_allow_it() {
        let a = |s: &str| of(s, false);
        let ok = |entry: &str, pass: &str| Ok((entry.into(), pass.into()));
        assert_eq!([a(""), a("quiet loglevel=3 psboot.menu=0 psboot.theme=x")], [ok("", ""), ok("", "")]);
        assert_eq!(a("psboot.direct=0 psboot.direct psboot.entry=a psboot.entry=b"), ok("b", ""));
        assert_eq!(a("psboot.kernel=bundle psboot.kernel=entry psboot.uefi=0 psboot.count=always"), ok("", ""));
        // Arguments for every entry, but what is psboot's own start's.
        assert_eq!(a("root=/dev/x rw nomodeset quiet a=1 psboot.wait=3 -- x"), ok("", "nomodeset a=1 x"));
        // Taken back: nothing to say.
        assert_eq!(a("psboot.direct=1 psboot.direct=0 x"), Err(""));
        // Another option of psboot's.
        let not = ["psboot.root=a", "psboot.plugin=1", "psboot.kernel=bundle", "psboot.uefi.entry=a"];
        assert!(not.iter().all(|w| a(w).is_err_and(|e| !e.is_empty())));
        assert!(allowed(["psboot.count=always"].into_iter(), false).is_ok_and(|o| o.counted));
    }

    fn pass(words: &str) -> Vec<String> {
        words.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn arguments_for_every_entry() {
        let e =
            |options: &[&str]| Entry { options: options.iter().map(|o| o.to_string()).collect(), ..Default::default() };
        let of =
            |options: &[&str], own| arguments(&e(options), options.is_empty(), &pass("x y x a"), own, false).unwrap();
        // As psboot's Linux: each once, and the kernel's, not init's.
        assert_eq!(of(&["a  b", "c"], None), "a b c x y");
        assert_eq!(of(&["a -- b"], None), "a x y -- b");
        assert_eq!(of(&[], None), "x y a");
        // A UKI gets them after its own, which given ones replace; under Secure Boot its own are all it takes.
        let uki = |pass: &[String], sb| arguments(&e(&["own line"]), true, pass, Some("own line"), sb).unwrap();
        assert_eq!([uki(&pass("x"), false), uki(&[], false), uki(&pass("x"), true)], ["own line x", "", ""]);
    }

    #[test]
    fn a_signed_psboots_lockdown() {
        assert_eq!(of("quiet loglevel=3 lockdown=integrity", true), Ok((String::new(), LOCKDOWN.into())));
        assert!(of("lockdown=integrity", false).is_err());

        let lockdown = |on| if on { pass(LOCKDOWN) } else { vec![] };
        // As psboot's Linux: once, and the kernel's, not init's.
        let linux = |options: &str, on| {
            let e = parse_with(&format!("linux /k\n{options}"), || None, |_| {}).unwrap().unwrap();
            arguments(&e, e.options.is_empty(), &lockdown(on), None, true).unwrap()
        };
        assert_eq!(linux("options a  b\noptions c", true), "a b c lockdown=integrity");
        assert_eq!(linux("options a -- b", true), "a lockdown=integrity -- b");
        assert_eq!(linux("options lockdown=integrity a", true), "lockdown=integrity a");
        assert_eq!([linux("", true), linux("", false)], ["lockdown=integrity", ""]);
        assert_eq!(linux("options a  b", false), "a  b");

        // A UKI's own line is all it gets, with the word or not; one without a line is for psboot's Linux.
        let e = Entry { options: vec!["a".into()], ..Default::default() };
        let uki = |own, on| arguments(&e, false, &lockdown(on), Some(own), true);
        assert!(["x lockdown=integrity", "x", "x -- y"].iter().all(|own| uki(own, true).as_deref() == Ok("")));
        assert!(uki("", true).is_err() && uki(" ", true).is_err());
        assert_eq!(uki("x", false).as_deref(), Ok("a"));
    }

    #[test]
    fn a_uki_that_does_not_read() {
        struct Bad(ErrorKind);
        impl uki::Source for Bad {
            fn read_at(&mut self, _: u64, _: &mut [u8]) -> psboot_formats::io::Result<()> {
                Err(psboot_formats::io::Error::new(self.0, String::new()))
            }
        }
        assert_eq!(info(&mut Bad(ErrorKind::Other), 0).err(), Some(UNREAD));
        assert!(info(&mut Bad(ErrorKind::InvalidData), 0).is_ok_and(|i| i.is_none()));
    }

    #[test]
    fn the_entry_asked_for() {
        let e = |name: &str| {
            let e = Entry { tries: counter(name).1, ..Default::default() };
            (Source { name: name.into(), ..Default::default() }, e)
        };
        let list = vec![e("b.conf"), e("a+1.conf"), e("dead+0-3.conf")];
        let programs = vec![program(SHELL).unwrap()];
        let pick = |named, wants: &[Want]| pick(&[&list, &vec![e("a.conf"), e("c.conf")]], &programs, named, wants);
        let want = |name: &str, good| Want { name: name.into(), good, once: false };
        assert_eq!(pick(None, &[]), Ok(None));
        assert_eq!(pick(None, &[want("a.conf", false)]), Ok(Some((0, 1))));
        assert_eq!(pick(Some("dead"), &[want("a.conf", false)]), Ok(Some((0, 2))));
        // On the disk's next partition.
        assert_eq!(pick(None, &[want("c*", false), want("a.conf", false)]), Ok(Some((1, 1))));
        // The preferred one is out of tries: the default.
        assert_eq!(pick(None, &[want("dead.conf", true), want("a*", false)]), Ok(Some((0, 1))));
        assert_eq!(pick(None, &[want("auto-windows", false), want("a*", false)]), Err(ELSEWHERE));
        // A program of systemd-boot's own list, by its full name only.
        assert_eq!([pick(Some(SHELL), &[]), pick(Some("auto-*"), &[])], [Ok(Some((2, 0))), Err(ELSEWHERE)]);
        assert!(
            pick(Some("x"), &[]) == Err(ELSEWHERE)
                && super::pick(&[], &vec![], None, &[]).is_err_and(|e| e != ELSEWHERE)
        );
    }

    #[test]
    fn an_ext4_with_a_journal_to_replay() {
        let mut b = [0; EXT4];
        b[1024 + 0x60] = 0xc6;
        assert!(!needs_recovery(&b));
        b[1024 + 0x38..][..2].copy_from_slice(&[0x53, 0xef]);
        assert!(needs_recovery(&b) && !needs_recovery(&b[..1024]));
        b[1024 + 0x60] = 0xc2;
        assert!(!needs_recovery(&b));
    }

    #[test]
    fn a_partition_and_its_disk() {
        let disk = [1, 1, 6, 0, 0, 5, 3, 23, 4, 0];
        let mut hd = vec![4, 1, 42, 0, 1, 0, 0, 0];
        hd.extend([0; 16]);
        hd.extend(gpt::guid_bytes(gpt::ESP));
        hd.extend([2, 2]);
        let path = [&disk[..], &hd].concat();
        assert_eq!(on_gpt(&path), Some((&disk[..], gpt::ESP.to_string())));
        assert_eq!(on_gpt(&disk), None);
        *hd.last_mut().unwrap() = 1;
        assert_eq!(on_gpt(&[&disk[..], &hd].concat()), None, "an MBR's");
    }
}
