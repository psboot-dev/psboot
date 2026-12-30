//! The entries on psboot's disk, and the one that boots.
use super::Why;
use super::loaders::Found;
use crate::efi::{self, Pages};
use crate::file::{self, File, found, names};
use crate::fs::BTRFS;
use crate::fs::driver::{self, Shared, volume};
use crate::text::Path;
use crate::{addon, devpath, vars, vm};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use psboot_bootcfg::grub;
use psboot_formats::bls::unlisted;
use psboot_formats::bls::walk::{self, Left};
use psboot_formats::bls::{
    ENTRY_DIRS, Entry, TEXTS_MAX, UKI_DIRS, entry_file, entry_files, fits, grub_named, id_by, loader_id_by,
};
use psboot_formats::fs::{PROBE, fs_in};
use psboot_formats::io::{self, ErrorKind};
use psboot_formats::loader::{self, Want};
use psboot_formats::programs::{self, POWEROFF, REBOOT, REMOVABLE, SHELL, TO_SETUP, WINDOWS};
use psboot_formats::{gpt, uki};
use uefi_raw::protocol::block::BlockIoProtocol;
use uefi_raw::protocol::file_system::{FileAttribute, SimpleFileSystemProtocol};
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
    /// Its lines were changed in the menu's editor.
    pub(super) edited: bool,
}

/// The entries of one partition, in boot order.
pub(super) type List = Vec<(Source, Entry)>;

pub(super) const ELSEWHERE: Why = "the entry asked for is not on psboot's disk";
pub(super) const NONE: Why = "no entries on psboot's disk";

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
    if lists.is_empty() { Err(NONE) } else { Ok(None) }
}

const UNREAD: Why = "an unread entry";

/// Profile `n` of the UKI in `f`; none where it is no UKI or has no such profile.
pub(super) fn info(f: &mut impl uki::Source, n: u32) -> Result<Option<uki::Info>, Why> {
    match uki::info_at(f, n) {
        Err(e) if e.kind() == ErrorKind::Other => Err(UNREAD),
        r => Ok(r.ok()),
    }
}

/// `p`, a path from a partition's top, as the firmware writes it.
pub(super) fn from_top(p: &str) -> String {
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

/// The most files of entries in a directory, where the stub is alone.
const ENTRIES: usize = 512;

/// What entries go by that is not on their partition.
pub(super) struct Given {
    /// psboot's partition, and entries there that are no files: their names and texts.
    pub(super) own: Handle,
    pub(super) entries: Vec<(String, String)>,
    /// LoaderDeviceURL.
    pub(super) url: Option<String>,
    pub(super) tpm: bool,
    pub(super) sb: bool,
}

/// A partition as [`walk`] reads its entries: what is not to be had is an error, for psboot's Linux to look at; without
/// that it is passed over.
struct Walked<'a> {
    disk: &'a Disk<'a>,
    root: &'a File,
    /// The partition's GUID, if it has one.
    uuid: &'a str,
    given: &'a Given,
    /// It is psboot's.
    own: bool,
    /// It, where this stub's own driver reads it.
    volume: Option<Shared>,
    /// It is a boot partition, where systemd-boot leaves out an entry whose kernel is not there; psboot's Linux may find
    /// a root's in a subvolume.
    boot: bool,
    /// The names in each of [`ENTRY_DIRS`] and [`UKI_DIRS`].
    dirs: Vec<(&'static str, Vec<String>)>,
}

impl<'a> Walked<'a> {
    fn new(
        disk: &'a Disk,
        on: Option<&'a gpt::Entry>,
        (dev, root): (Handle, &'a File),
        given: &'a Given,
    ) -> Result<Self, Why> {
        let of = |dirs: [&'static str; 2], ext: &str| -> Result<Vec<_>, Why> {
            let entry = |n: &str, is_dir: bool| !is_dir && entry_file(&n.to_lowercase(), ext);
            let list = |d| match disk.alone {
                true => Some((d, found(disk.bs, root, &from_top(d), ENTRIES, entry).0)),
                false => Some((d, names(disk.bs, root, &from_top(d), entry)?)),
            };
            let all = dirs.into_iter().map(list).collect::<Option<_>>();
            all.ok_or("too many entries, or a directory of them that does not read")
        };
        let (mut confs, mut ukis) = (of(ENTRY_DIRS, "conf")?, of(UKI_DIRS, "efi")?);
        // The same at the top: `boot` is a link to it, as ostree makes one.
        if confs[0].1 == confs[1].1 && ukis[0].1 == ukis[1].1 {
            confs.remove(0);
            ukis.remove(0);
        }
        confs.append(&mut ukis);
        let boot = on.is_none_or(|e| [gpt::ESP, gpt::XBOOTLDR].contains(&&e.kind[..]));
        let (uuid, own, volume) = (on.map_or("", |e| &e.uuid[..]), dev == given.own, unsafe { volume(disk.bs, dev) });
        Ok(Walked { disk, root, uuid, given, own, volume, boot, dirs: confs })
    }
}

impl Walked<'_> {
    /// `r`, or where the stub is alone, `other` for an error.
    fn or<T>(&self, r: Result<T, Why>, other: T) -> Result<T, Why> {
        if self.disk.alone { Ok(r.unwrap_or(other)) } else { r }
    }
}

impl walk::Tree for Walked<'_> {
    /// Its path on the partition.
    type At = String;
    type Open = File;
    type Error = Why;

    fn list(&self, dir: &str, _: &str) -> Result<Option<Vec<(String, String)>>, Why> {
        let at = from_top(dir);
        let names = self.dirs.iter().find(|(d, _)| *d == dir).filter(|_| self.root.has(&at));
        Ok(names.map(|(_, names)| names.iter().map(|n| (n.clone(), format!("{at}\\{n}"))).collect()))
    }

    fn text(&self, at: &String, max: u64) -> Result<String, String> {
        match self.given.entries.iter().find(|(n, _)| n == at) {
            Some((_, text)) => Ok(text.clone()),
            None => self.root.open_at(at).and_then(|mut f| f.text(max)).ok_or_else(String::new),
        }
    }

    fn find(&self, path: &str) -> Result<Option<String>, Why> {
        self.or(resolve(self.root, path).map(|f| f.map(|(at, _)| at)), None)
    }

    fn uki(&self, at: &String) -> Option<(String, String)> {
        Some((at.clone(), at.clone()))
    }

    fn open(&self, at: &String) -> io::Result<File> {
        self.root.open_at(at).ok_or_else(|| io::Error::new(ErrorKind::Other, String::new()))
    }

    fn grubenv(&self) -> Result<Vec<(String, String)>, Why> {
        let text = |p: &str| self.disk.grub_text(self.root, self.volume.as_ref(), p);
        self.or(grub::grubenv(text).map(Option::unwrap_or_default), vec![])
    }

    fn state(&self, key: &str) -> bool {
        match key {
            "CONDITION_TPM" => self.given.tpm,
            "CONDITION_SECUREBOOT" => self.given.sb,
            "CONDITION_NETBOOT" => self.given.url.is_some(),
            _ => vm::confidential(),
        }
    }

    fn device_url(&self) -> Option<String> {
        self.given.url.clone()
    }

    /// By a name that is no path from the top.
    fn given(&self) -> Vec<(String, String)> {
        let all = self.given.entries.iter().filter(|_| self.own);
        all.map(|(n, _)| (n.clone(), n.clone())).collect()
    }

    fn is(&self, id: &str) -> bool {
        id.eq_ignore_ascii_case(self.uuid)
    }

    fn left_out(&self, _: &String, left: Left, _: &str) -> Result<(), Why> {
        match left {
            _ if self.disk.alone => Ok(()),
            Left::Bad => Ok(()),
            Left::Unread => Err(UNREAD),
            Left::Texts => Err(walk::TOO_MUCH),
        }
    }

    fn no_uki(&self, why: io::Error) -> Result<(), Why> {
        if why.kind() == ErrorKind::Other { self.or(Err(UNREAD), ()) } else { Ok(()) }
    }

    fn keeps_missing(&self) -> Result<bool, Why> {
        if self.boot { Ok(false) } else { self.or(Err("an entry's kernel that the firmware does not find"), false) }
    }
}

/// A partition as [`unlisted`] reads it.
struct Bare<'a> {
    disk: &'a Disk<'a>,
    root: &'a File,
    own: Option<Shared>,
}

impl Bare<'_> {
    /// What tells the file at `path` from another: where links lead, which only this stub's own driver says.
    fn id(&self, path: &str) -> Option<String> {
        let path = path.replace('\\', "/");
        match &self.own {
            Some(v) => v.borrow_mut().find(&path).ok().map(|(at, _)| at),
            None => Some(path),
        }
    }
}

impl unlisted::Root for Bare<'_> {
    type Id = String;
    type Error = Why;

    fn text(&self, path: &str) -> Result<Option<String>, Why> {
        let r = self.disk.grub_text(self.root, self.own.as_ref(), path);
        if self.disk.alone { Ok(r.unwrap_or_default()) } else { r }
    }

    fn boot(&self, keep: &dyn Fn(&str) -> bool) -> Result<Vec<String>, Why> {
        let (names, all) = found(self.disk.bs, self.root, TOPS[0], ENTRIES, |n, is_dir| !is_dir && keep(n));
        if all || self.disk.alone { Ok(names) } else { Err("a /boot that does not read") }
    }

    fn file(&self, path: &str) -> Result<Option<String>, Why> {
        let f = self.root.open_at(&from_top(path)).and_then(|f| f.info());
        Ok(f.filter(|(_, a)| !a.contains(FileAttribute::DIRECTORY)).and_then(|_| self.id(&format!("/{path}"))))
    }

    fn find(&self, path: &str) -> Result<Option<String>, Why> {
        match resolve(self.root, path) {
            Err(_) if self.disk.alone => Ok(None),
            f => Ok(f?.and_then(|(at, _)| self.id(&at))),
        }
    }
}

/// The entry `e` as the stub starts it.
fn started((f, e): (walk::Found<String>, Entry)) -> (Source, Entry) {
    let dir = f.at.rsplit_once('\\').map(|(dir, _)| dir.into()).unwrap_or_default();
    (Source { dir, name: f.name, boots: f.boots.unwrap_or_default(), implied: f.implied, edited: false }, e)
}

/// The disk a partition's device path is on, and the partition's GUID on a GPT.
pub(super) fn on_gpt(path: &[u8]) -> Option<(&[u8], String)> {
    let last = devpath::nodes(path).last()?;
    let hd = devpath::hard_drive(last).filter(|h| h.signature_type == devpath::SIGNATURE_GUID)?;
    Some((devpath::disk(path), gpt::guid(&hd.partition_signature)))
}

/// The start of the device whose path `is` takes, `len` bytes or a few more, and the size of its blocks.
unsafe fn start(bs: &BootServices, len: usize, is: impl Fn(&[u8]) -> bool) -> Option<(Vec<u8>, u64)> {
    let all = efi::Handles::new(bs, Some(&BlockIoProtocol::GUID));
    let h = all.iter().find(|&h| unsafe { efi::device_path(bs, h) }.is_some_and(&is))?;
    unsafe { start_of(bs, len, h) }
}

/// The start of the device `h`, as [`start`]'s.
pub(super) unsafe fn start_of(bs: &BootServices, len: usize, h: Handle) -> Option<(Vec<u8>, u64)> {
    unsafe {
        // In a LUKS volume that is open what is in there.
        if let Some(b) = driver::start_of(bs, h, len) {
            return Some((b, 512));
        }
        let io = efi::protocol::<BlockIoProtocol>(bs, h, &BlockIoProtocol::GUID)?;
        let media = &*(*io).media;
        let len = len.next_multiple_of(media.block_size as usize);
        // Pages, for the alignment the device may want.
        let mut p = Pages::new(bs, len).ok()?;
        let read = ((*io).read_blocks)(io, media.media_id, 0, len, p.as_mut_ptr().cast()) == Status::SUCCESS;
        Some((read.then(|| p.to_vec())?, media.block_size.into()))
    }
}

/// The most of a disk's start that a GPT of 128 entries takes: two blocks of 4096 bytes and the entries.
pub(super) const GPT_START: usize = 2 * 4096 + 128 * 128;

/// Up to here an ext4's superblock says that its journal is still to be replayed.
const EXT4: usize = 1024 + 0x64;

/// Whether `b`, the [`EXT4`] first bytes of a file system or more, are of one written to when the machine stopped: a
/// firmware driver shows it without what its journal holds, which psboot's Linux replays.
fn needs_recovery(b: &[u8]) -> bool {
    const RECOVER: u32 = 4;
    let at = |n: usize| 1024 + n;
    efi::le16(b, at(0x38)) == Some(0xef53) && efi::le32(b, at(0x60)).is_some_and(|f| f & RECOVER != 0)
}

/// A disk with a GPT: psboot's, but for the menu.
pub(super) struct Disk<'a> {
    bs: &'a BootServices,
    pub(super) path: &'a [u8],
    pub(super) table: Vec<gpt::Entry>,
    /// The partitions that may have entries, in the order psboot's Linux looks at them.
    pub(super) parts: Vec<gpt::Entry>,
    /// The file systems the firmware reads.
    files: efi::Handles<'a>,
    /// There is no psboot's Linux to leave a doubt to.
    alone: bool,
}

/// A partition with entries.
pub(super) struct Part {
    pub(super) dev: Handle,
    /// Its GUID.
    pub(super) uuid: String,
    pub(super) root: File,
    pub(super) list: List,
}

impl<'a> Disk<'a> {
    /// The one with the partition `own`.
    pub(super) unsafe fn of(bs: &'a BootServices, own: Handle, alone: bool) -> Result<Disk<'a>, Why> {
        let (path, _) = unsafe { efi::device_path(bs, own) }.and_then(on_gpt).ok_or("psboot is on no GPT partition")?;
        let start = unsafe { start(bs, GPT_START, |p| p == path) };
        let table = start.and_then(|(b, sector)| gpt::at_start(&b, sector)).ok_or("the disk's GPT does not read")?;
        Ok(Disk::with(bs, path, table, alone))
    }

    /// The one at `path`, whose GPT has `table`.
    pub(super) fn with(bs: &'a BootServices, path: &'a [u8], table: Vec<gpt::Entry>, alone: bool) -> Disk<'a> {
        let parts = gpt::TYPES.iter().flat_map(|t| table.iter().filter(move |e| e.kind == *t)).cloned().collect();
        Disk { bs, path, table, parts, files: efi::Handles::new(bs, Some(&SimpleFileSystemProtocol::GUID)), alone }
    }

    /// Those with entries, read one by one.
    pub(super) fn read(&self, given: &Given) -> impl Iterator<Item = Result<Part, Why>> {
        let mut texts = TEXTS_MAX;
        let all = self.parts.iter().filter_map(move |e| unsafe { self.part(e, given, &mut texts) }.transpose());
        all.filter(|p| !self.alone || p.is_ok())
    }

    /// The entry of `part` that boots when none is asked for, as psboot's Linux has it: the one Limine or GRUB there would
    /// start, else the first.
    pub(super) fn default(&self, part: &Part) -> Result<usize, Why> {
        let (list, own) = (&part.list, unsafe { volume(self.bs, part.dev) });
        if let Some(at) = list.iter().position(|(_, e)| e.default) {
            return Ok(at);
        }
        if list.first().is_some_and(|(s, _)| s.name == unlisted::CFG) {
            let cfg = format!("{}\\{}", list[0].0.dir, unlisted::CFG).replace('\\', "/");
            let root = Bare { disk: self, root: &part.root, own };
            let uuid = self.table.iter().find(|e| e.uuid == part.uuid).map(|e| self.fs_uuid(e)).unwrap_or_default();
            let all = list.iter().map(|(_, e)| e);
            let default = unlisted::default(&root, cfg.trim_start_matches('/'), &uuid, all)?;
            return Ok(default.and_then(|(_, at)| at).unwrap_or(0));
        }
        let want = match grub::bls_default(|p| self.grub_text(&part.root, own.as_ref(), p)) {
            Err(_) if self.alone => None,
            want => want?,
        };
        let at = want.and_then(|want| grub_named(list, |s| s.name.clone(), &want));
        Ok(at.filter(|&i| list[i].1.tries.is_none_or(|(left, _)| left > 0)).unwrap_or(0))
    }

    /// GRUB's file `p` on the partition `root`, `own` where this stub's own driver reads it; None where it is not there. A
    /// grubenv that is a link to the ESP, as EL 8 has it with UEFI, is one that is listed and not found.
    fn grub_text(&self, root: &File, own: Option<&Shared>, p: &str) -> Result<Option<String>, Why> {
        const WHY: Why = "GRUB's configuration does not read";
        let at = from_top(p);
        if let Some(mut f) = file::path(&at).and_then(|p| root.find(&p).ok()).ok_or(WHY)? {
            return f.text(grub::MAX).map(Some).ok_or(WHY);
        }
        let Some(dir) = at.strip_suffix("\\grubenv") else { return Ok(None) };
        if names(self.bs, root, dir, |n, _| n == "grubenv").ok_or(WHY)?.is_empty() {
            return Ok(None);
        }
        let link = own.and_then(|v| v.borrow_mut().leads(&at.replace('\\', "/")));
        self.env_on_esp(link.as_deref().and_then(grub::on_esp)).map(Some)
    }

    /// The grubenv at `path` on the first of the disk's ESPs that has it; without one, as a firmware's driver does not say
    /// where a link leads, the only one there is in a directory of `\EFI`.
    fn env_on_esp(&self, path: Option<&str>) -> Result<String, Why> {
        const WHY: Why = "GRUB's variables are on an ESP, where is not clear";
        let mut found = vec![];
        for e in self.parts.iter().filter(|e| e.kind == gpt::ESP) {
            let (_, root) = self.root(e).ok_or(WHY)?;
            if let Some(p) = path {
                found.extend(root.open_at(&from_top(p)));
                continue;
            }
            for d in names(self.bs, &root, "\\EFI", |_, is_dir| is_dir).ok_or(WHY)? {
                found.extend(root.open_at(&format!("\\EFI\\{d}\\grubenv")));
            }
        }
        match &mut found[..] {
            [f, more @ ..] if more.is_empty() || path.is_some() => f.text(grub::MAX).ok_or(WHY),
            _ => Err(WHY),
        }
    }

    /// Whether the device path `path` is that of its partition `e`.
    fn has(&self, path: &[u8], e: &gpt::Entry) -> bool {
        on_gpt(path).is_some_and(|(disk, uuid)| disk == self.path && uuid == e.uuid)
    }

    /// The file system on partition `e`, where the firmware reads it.
    pub(super) fn root(&self, e: &gpt::Entry) -> Option<(Handle, File)> {
        let is = |&h: &Handle| unsafe { efi::device_path(self.bs, h) }.is_some_and(|p| self.has(p, e));
        let dev = self.files.iter().find(is)?;
        Some((dev, unsafe { File::root(self.bs, dev) }?))
    }

    /// The first `len` bytes of partition `e`, or a few more.
    pub(super) fn first(&self, e: &gpt::Entry, len: usize) -> Option<Vec<u8>> {
        unsafe { start(self.bs, len, |path| self.has(path, e)) }.map(|(b, _)| b)
    }

    /// Partition `e`, if it has entries: where psboot's Linux may find some and the firmware none, an error.
    pub(super) unsafe fn part(&self, e: &gpt::Entry, given: &Given, texts: &mut usize) -> Result<Option<Part>, Why> {
        let first = |len| self.first(e, len);
        let starts = |at: usize, with: &[u8]| first(at + with.len()).is_some_and(|b| b[at..].starts_with(with));
        let Some((dev, root)) = self.root(e) else {
            return if starts(0, psboot_luks::MAGIC) {
                Ok(None)
            } else {
                Err("a partition that may have entries, which the firmware does not read")
            };
        };
        let own = unsafe { volume(self.bs, dev) };
        if !self.alone && own.is_none() && first(EXT4).is_some_and(|b| needs_recovery(&b)) {
            return Err("an ext4 that was not unmounted, whose journal the firmware does not read");
        }
        let boot = [gpt::ESP, gpt::XBOOTLDR].contains(&&e.kind[..]);
        let found = self.inside(dev, root, own.as_ref(), |root, _| self.list((dev, root), Some(e), given, texts))?;
        // A firmware's driver does not show its subvolumes.
        if found.is_none() && !boot && own.is_none() && starts(BTRFS.0 as usize, BTRFS.1) {
            return Err("a btrfs whose subvolumes may have entries");
        }
        Ok(found.map(|(root, list)| Part { dev, uuid: e.uuid.clone(), root, list }))
    }

    /// The entries of the device `h`, no partition of a GPT, and its file system.
    pub(super) fn loose(&self, h: Handle, given: &Given, texts: &mut usize) -> Result<Option<(File, List)>, Why> {
        let Some(root) = (unsafe { File::root(self.bs, h) }) else { return Ok(None) };
        let own = unsafe { volume(self.bs, h) };
        self.inside(h, root, own.as_ref(), |root, _| self.list((h, root), None, given, texts))
    }

    /// What `get` finds in the file system `root` of `dev`, or as psboot's Linux in the first subvolume of a btrfs, `own`,
    /// that has any; its driver shows that one from then on.
    fn inside(
        &self,
        dev: Handle,
        root: File,
        own: Option<&Shared>,
        mut get: impl FnMut(&File, Option<&str>) -> Result<List, Why>,
    ) -> Result<Option<(File, List)>, Why> {
        let list = get(&root, None)?;
        if !list.is_empty() {
            return Ok(Some((root, list)));
        }
        let Some(own) = own else { return Ok(None) };
        let subvolumes = own.borrow().subvolumes();
        for name in &subvolumes {
            let entered = own.borrow_mut().enter(Some(name)).is_ok();
            let Some(root) = entered.then(|| unsafe { File::root(self.bs, dev) }).flatten() else { continue };
            let list = get(&root, Some(name))?;
            if !list.is_empty() {
                return Ok(Some((root, list)));
            }
        }
        if !subvolumes.is_empty() {
            let _ = own.borrow_mut().enter(None);
        }
        Ok(None)
    }

    /// The UUID of the file system on partition `e`, as root= names it.
    fn fs_uuid(&self, e: &gpt::Entry) -> String {
        self.first(e, PROBE).and_then(|b| fs_in(&b)).map(|f| f.uuid).unwrap_or_default()
    }

    /// Partition `e`, which has no entries, if it boots without them ([`unlisted`]).
    pub(super) fn bare(&self, e: &gpt::Entry, texts: &mut usize) -> Result<Option<Part>, Why> {
        let Some((dev, root)) = self.root(e) else { return Ok(None) };
        let found = self.bare_on(dev, root, &self.fs_uuid(e), texts)?;
        Ok(found.map(|(root, list)| Part { dev, uuid: e.uuid.clone(), root, list }))
    }

    /// The same of the file system `uuid`, `root` of `dev`.
    pub(super) fn bare_on(
        &self,
        dev: Handle,
        root: File,
        uuid: &str,
        texts: &mut usize,
    ) -> Result<Option<(File, List)>, Why> {
        let own = unsafe { volume(self.bs, dev) };
        self.inside(dev, root, own.as_ref(), |root, subvolume| {
            let all = unlisted::entries(&Bare { disk: self, root, own: own.clone() }, uuid, subvolume)?;
            let mut list = vec![];
            for (at, e) in all {
                let len = entry_files(&e).iter().chain(&e.options).chain(&e.title).map(String::len).sum();
                if !fits(len, texts) {
                    if self.alone { break } else { return Err(walk::TOO_MUCH) }
                }
                let boots = resolve(root, &e.linux)?.map(|(at, _)| at).unwrap_or_default();
                let at = from_top(&at);
                let (dir, name) = at.rsplit_once('\\').unwrap_or_default();
                list.push((Source { dir: dir.into(), name: name.into(), boots, ..Default::default() }, e));
            }
            Ok(list)
        })
    }

    /// The entries of the file system `root`, on the partition `on`, or on none of a GPT's.
    fn list(
        &self,
        at: (Handle, &File),
        on: Option<&gpt::Entry>,
        given: &Given,
        texts: &mut usize,
    ) -> Result<List, Why> {
        let list = walk::entries(&Walked::new(self, on, at, given)?, texts)?;
        Ok(list.into_iter().map(started).collect())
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

/// The boot loaders `loaders`, then those of the ids `auto` that are a [`program`], as a partition's entries.
pub(super) fn besides(loaders: &[Found], auto: &[String]) -> List {
    let of = |Found { loader: l, .. }: &Found| {
        let e = Entry { efi: Some(l.file.clone()), id: Some(l.id.clone()), program: true, ..Default::default() };
        (Source { name: l.id.clone(), boots: from_top(&l.file), ..Default::default() }, e)
    };
    loaders.iter().map(of).chain(auto.iter().filter_map(|id| program(id))).collect()
}

/// Whether the program `boots` is Windows' loader by another name, as its setup makes it the one for removable media: it
/// has the size of the one that is there.
pub(super) fn windows(root: &File, boots: &str) -> bool {
    let size = |p: &str| Some(root.open_at(p)?.info()?.0);
    size(&from_top(WINDOWS)).is_some_and(|n| size(boots) == Some(n))
}

/// The ids of systemd-boot's own entries that psboot boots too, asked for once.
pub(super) fn auto(st: &SystemTable, root: &File, li: &LoadedImageProtocol, conf: &loader::Conf) -> Vec<String> {
    const TO_FIRMWARE: u8 = 1;
    let global = uefi_raw::table::runtime::VariableVendor::GLOBAL_VARIABLE.0;
    let indications = unsafe { vars::read(st, &global, "OsIndicationsSupported") };
    let firmware = indications.is_some_and(|v| v.first().is_some_and(|b| b & TO_FIRMWARE != 0));
    let [entries, to_firmware, restart, off] = conf.auto.map(|a| a != Some(false));
    let all = [
        (SHELL, entries && root.has(&from_top(&programs::shell()))),
        (REMOVABLE, entries && other_default(root, li) && !windows(root, &from_top(&programs::removable()))),
        (TO_SETUP, to_firmware && firmware),
        (POWEROFF, off),
        (REBOOT, restart),
    ];
    all.into_iter().filter(|(_, there)| *there).map(|(id, _)| id.into()).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use psboot_formats::bls::counter;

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
