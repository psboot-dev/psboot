//! The entries on psboot's disk, and the one that boots.
use super::Why;
use crate::efi::{self, free_pages, pages};
use crate::file::{self, File, names};
use crate::text::Path;
use crate::{addon, devpath, vars};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use psboot_bootcfg::grub;
use psboot_formats::bls::{
    ENTRY_DIRS, ENTRY_MAX, Entry, TEXTS_MAX, UKI_DIRS, VARS_MAX, counter, entry_file, fits, grub_named, grub_vars,
    has_grub_vars, id_by, loader_id_by, parse_with, sort_by, type2, with_uki,
};
use psboot_formats::io::ErrorKind;
use psboot_formats::loader::{self, Want};
use psboot_formats::programs::{self, REMOVABLE, SHELL};
use psboot_formats::{gpt, uki};
use uefi_raw::protocol::block::BlockIoProtocol;
use uefi_raw::protocol::file_system::SimpleFileSystemProtocol;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Handle, Status};

/// An entry's file.
#[derive(Clone, Default, Debug, PartialEq)]
pub(super) struct Source {
    pub(super) dir: String,
    pub(super) name: String,
    /// The kernel or EFI program it boots, by its path on the partition.
    pub(super) boots: String,
    /// It gives no kernel arguments: those it has are its UKI's own.
    pub(super) implied: bool,
}

/// The entries of one partition, in boot order.
pub(super) type List = Vec<(Source, Entry)>;

pub(super) const ELSEWHERE: Why = "the entry asked for is not on psboot's disk";

/// The entry that boots, by its list's place in `lists` and its own there: the first `named`, else the first that one
/// of `wants` is; of those in `programs`, a list after these, only by its full name. None: the default one of the
/// first list ([`default`]). An error for a name psboot's Linux may know (another disk's entry, Windows).
pub(super) fn pick(
    lists: &[&List],
    programs: &List,
    named: Option<&str>,
    wants: &[Want],
) -> Result<Option<(usize, usize)>, Why> {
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

/// The entry of `list`, those of the partition `root`, that boots when none is asked for, as psboot's Linux has it: the
/// one GRUB there would start, else the first.
pub(super) fn default(root: &File, list: &[(Source, Entry)]) -> Result<usize, Why> {
    let read = |p: &str| match file::path(p).map(|p| root.find(&p)) {
        Some(Ok(None)) => Ok(None),
        Some(Ok(Some(mut f))) => f.text(grub::MAX).map(Some).ok_or("GRUB's configuration does not read"),
        _ => Err("GRUB's configuration does not read"),
    };
    let at = grub::bls_default(read)?.and_then(|want| grub_named(list, |s| s.name.clone(), &want));
    Ok(at.filter(|&i| list[i].1.tries.is_none_or(|(left, _)| left > 0)).unwrap_or(0))
}

const UNREAD: Why = "an unread entry";
const TEXTS: Why = "UKIs with too much text";

/// Profile `n` of the UKI in `f`; none where it is no UKI or has no such profile.
pub(super) fn info(f: &mut impl uki::Source, n: u32) -> Result<Option<uki::Info>, Why> {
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
                return f.text(grub::MAX).map(|t| grub::env(&t)).ok_or("GRUB's variables do not read");
            }
            _ => return Err("GRUB's variables do not read"),
        }
    }
    Ok(vec![])
}

/// `p`, a path from a partition's top, as the firmware writes it.
fn from_top(p: &str) -> String {
    format!("\\{}", p.replace('/', "\\"))
}

/// Where a partition has what a boot partition has, `loader` for one: in the /boot of a root, or at its top.
pub(super) const TOPS: [&str; 2] = ["\\boot", ""];

/// The file an entry names `p`, from /boot, which may be a directory of the partition `root`, and its path there.
pub(super) fn resolve(root: &File, p: &str) -> Result<Option<(String, File)>, Why> {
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
/// subvolume. `texts`: what is left of [`TEXTS_MAX`].
fn entries(
    bs: &BootServices,
    root: &File,
    state: &dyn Fn(&str) -> bool,
    boot: bool,
    texts: &mut usize,
) -> Result<List, Why> {
    let mut v = vec![];
    let in_dir = |dir: &str, ext: &str| {
        names(bs, root, dir, |n, is_dir| !is_dir && entry_file(&n.to_lowercase(), ext))
            .ok_or("too many entries, or a directory of them that does not read")
    };
    let of = |dirs: [&str; 2], ext| -> Result<Vec<_>, Why> {
        dirs.iter().map(|d| from_top(d)).map(|d| in_dir(&d, ext).map(|names| (d, names))).collect()
    };
    let (mut confs, mut ukis) = (of(ENTRY_DIRS, "conf")?, of(UKI_DIRS, "efi")?);
    // The same at the top: `boot` is a link to it, as ostree makes one.
    if confs[0].1 == confs[1].1 && ukis[0].1 == ukis[1].1 {
        confs.remove(0);
        ukis.remove(0);
    }
    let open = |p: &str| root.open(&file::path(p)?);
    let mut room = VARS_MAX;
    let first = confs.iter().find(|(d, _)| root.has(d));
    for (dir, name) in first.iter().flat_map(|(d, names)| names.iter().map(move |n| (d.clone(), n))) {
        let text = open(&format!("{dir}\\{name}")).and_then(|mut f| f.text(ENTRY_MAX)).ok_or(UNREAD)?;
        let Ok(Some(mut e)) = parse_with(&text, || None, |_| {}) else { continue };
        if has_grub_vars(&e) {
            grub_vars(&mut e, &grubenv(root)?, &mut room).map_err(|_| UNREAD)?;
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
                if info.as_ref().is_some_and(|i| !fits(i, texts)) {
                    return Err(TEXTS);
                }
                e.program = info.is_none();
                e = with_uki(e, info);
            }
        }
        v.push((source, e));
    }
    for (dir, name) in ukis.iter().flat_map(|(d, names)| names.iter().map(move |n| (d.clone(), n))) {
        let boots = format!("{dir}\\{name}");
        let mut f = open(&boots).ok_or(UNREAD)?;
        let Some(first) = info(&mut f, 0)? else { continue };
        for n in 0..first.profiles {
            let Some(info) = info(&mut f, n)? else { continue };
            if !fits(&info, texts) {
                return Err(TEXTS);
            }
            let Some(e) = type2(info, n, state) else { continue };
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
pub(super) struct Disk<'a> {
    bs: &'a BootServices,
    path: &'a [u8],
    /// The partitions that may have entries, in the order psboot's Linux looks at them.
    parts: Vec<gpt::Entry>,
    /// The file systems the firmware reads.
    files: efi::Handles<'a>,
}

/// A partition with entries.
pub(super) struct Part {
    pub(super) dev: Handle,
    pub(super) root: File,
    pub(super) list: List,
}

impl<'a> Disk<'a> {
    /// The one with the partition `own`.
    pub(super) unsafe fn of(bs: &'a BootServices, own: Handle) -> Result<Disk<'a>, Why> {
        let (path, _) = unsafe { efi::device_path(bs, own) }.and_then(on_gpt).ok_or("psboot is on no GPT partition")?;
        let start = unsafe { start(bs, GPT_START, |p| p == path) };
        let table = start.and_then(|(b, sector)| gpt::at_start(&b, sector)).ok_or("the disk's GPT does not read")?;
        let parts = gpt::TYPES.iter().flat_map(|t| table.iter().filter(move |e| e.kind == *t)).cloned().collect();
        Ok(Disk { bs, path, parts, files: efi::Handles::new(bs, Some(&SimpleFileSystemProtocol::GUID)) })
    }

    /// Those with entries, read one by one.
    pub(super) fn read(&self, state: &dyn Fn(&str) -> bool) -> impl Iterator<Item = Result<Part, Why>> {
        let mut texts = TEXTS_MAX;
        self.parts.iter().filter_map(move |e| unsafe { self.part(e, state, &mut texts) }.transpose())
    }

    /// Partition `e`, if it has entries: where psboot's Linux may find some and the firmware none, an error.
    unsafe fn part(
        &self,
        e: &gpt::Entry,
        state: &dyn Fn(&str) -> bool,
        texts: &mut usize,
    ) -> Result<Option<Part>, Why> {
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
        let mut list = entries(self.bs, &root, state, boot, texts)?;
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
/// Whether the ESP `root` has a loader for removable media that is not psboot, nor shim before it.
fn other_default(root: &File, li: &LoadedImageProtocol) -> bool {
    let mut this = Path::new();
    let started = unsafe { addon::file_path(li.file_path, &mut this) }.then(|| String::from_utf16_lossy(this.chars()));
    let psboot = |p: &str| {
        let mut f = root.open(&file::path(p)?)?;
        let all = uki::sections(&mut f).ok()?;
        let magic = uki::text(&mut f, all.iter().find(|s| s.name == ".sdmagic")?).ok()?;
        Some(magic.as_bytes().starts_with(crate::magic_of_psboot()))
    };
    root.has(&from_top(&programs::removable()))
        && programs::another(started.as_deref(), |p| psboot(&from_top(p)) == Some(true))
}

/// systemd-boot's own entry `id` for an EFI program on the ESP, which starts from here; none for its others.
pub(super) fn program(id: &str) -> Option<(Source, Entry)> {
    let boots = match id {
        SHELL => from_top(&programs::shell()),
        REMOVABLE => from_top(&programs::removable()),
        _ => return None,
    };
    let e = Entry { efi: Some(boots.clone()), id: Some(id.into()), program: true, ..Default::default() };
    Some((Source { name: id.into(), boots, ..Default::default() }, e))
}

const WINDOWS: &str = "\\EFI\\Microsoft\\Boot\\bootmgfw.efi";

/// Whether the program `boots` is Windows' loader by another name, as its setup makes it the one for removable media: it
/// has the size of the one that is there.
pub(super) fn windows(root: &File, boots: &str) -> bool {
    let size = |p: &str| Some(root.open(&file::path(p)?)?.info()?.0);
    size(WINDOWS).is_some_and(|n| size(boots) == Some(n))
}

/// The ids of systemd-boot's own entries that psboot boots too, asked for once.
pub(super) fn auto(st: &SystemTable, root: &File, li: &LoadedImageProtocol, conf: &loader::Conf) -> Vec<String> {
    const TO_FIRMWARE: u8 = 1;
    let global = uefi_raw::table::runtime::VariableVendor::GLOBAL_VARIABLE.0;
    let indications = unsafe { vars::read(st, &global, "OsIndicationsSupported") };
    let firmware = indications.is_some_and(|v| v.first().is_some_and(|b| b & TO_FIRMWARE != 0));
    let [entries, to_firmware, restart, off] = conf.auto.map(|a| a != Some(false));
    let all = [
        ("auto-windows", entries && root.has(WINDOWS)),
        (SHELL, entries && root.has(&from_top(&programs::shell()))),
        (REMOVABLE, entries && other_default(root, li)),
        ("auto-reboot-to-firmware-setup", to_firmware && firmware),
        ("auto-poweroff", off),
        ("auto-reboot", restart),
    ];
    all.into_iter().filter(|(_, there)| *there).map(|(id, _)| id.into()).collect()
}
#[cfg(test)]
mod tests {
    use super::*;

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
