//! All there is to boot, for the menu: the entries of every disk the firmware has, where nothing it does not read may
//! have more; or what there is, where the stub is alone.
use super::Why;
use super::find::{Disk, GPT_START, Given, List, Part, Source, besides, on_gpt, pick, start_of};
use super::loaders::{self, Found};
use crate::devpath;
use crate::efi::{self, Handles};
use crate::file::File;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use psboot_chain::load::Starts;
use psboot_formats::bls::{Entry, options, root_of};
use psboot_formats::fs::{Fs, PROBE, fs_in};
use psboot_formats::gpt;
use psboot_formats::loader::{Choice, Want};
use psboot_formats::programs;
use uefi_raw::Handle;
use uefi_raw::protocol::block::BlockIoProtocol;
use uefi_raw::protocol::device_path::{DeviceSubType, DeviceType};
use uefi_raw::protocol::file_system::SimpleFileSystemProtocol;
use uefi_raw::protocol::usb::io::UsbIoProtocol;
use uefi_raw::table::boot::BootServices;

/// Types of partitions that nothing boots from but by a system's own loader: /home, /srv, /var and its tmp, swap,
/// Microsoft's reserved and recovery ones, and a BIOS PC's boot code.
const NOT: [&str; 8] = [
    gpt::HOME,
    gpt::SRV,
    gpt::VAR,
    gpt::VAR_TMP,
    gpt::SWAP,
    gpt::MICROSOFT_RESERVED,
    gpt::WINDOWS_RECOVERY,
    gpt::BIOS_BOOT,
];

/// A partition or a file system, by the names root= may have for it.
#[derive(Default)]
pub(super) struct Volume {
    uuid: String,
    label: String,
    /// Its disk's name, for one without a label.
    disk: String,
    fs: Option<Fs>,
    /// Where the firmware reads it.
    pub(super) root: Option<File>,
}

impl Volume {
    /// Whether `spec`, a root=, is this one.
    fn is(&self, spec: &str) -> bool {
        let by = [
            ("PARTUUID=", "/dev/disk/by-partuuid/", &self.uuid[..]),
            ("PARTLABEL=", "/dev/disk/by-partlabel/", &self.label),
            ("UUID=", "/dev/disk/by-uuid/", self.fs.as_ref().map_or("", |f| &f.uuid)),
            ("LABEL=", "/dev/disk/by-label/", self.fs.as_ref().map_or("", |f| &f.label)),
        ];
        let value = |tag, dir| spec.strip_prefix(tag).or_else(|| spec.strip_prefix(dir));
        by.iter().any(|(tag, dir, is)| !is.is_empty() && value(tag, dir).is_some_and(|v| v.eq_ignore_ascii_case(is)))
    }

    /// What a person knows it by.
    pub(super) fn name(&self) -> &str {
        let label = self.fs.as_ref().map_or("", |f| &f.label);
        [label, &self.label, &self.disk].into_iter().find(|n| !n.is_empty()).unwrap_or_default()
    }
}

/// A partition's entries, and its [`Volume`].
pub(super) struct On {
    pub(super) part: Part,
    pub(super) volume: usize,
    /// The root an entry there without a root= has.
    pub(super) auto: Option<String>,
}

pub(super) struct All {
    /// psboot's disk first, the partitions in order.
    pub(super) on: Vec<On>,
    pub(super) volumes: Vec<Volume>,
    /// The places in `on` as an entry asked for by its name is looked for: the first is the one whose default boots,
    /// and on it `default`.
    pub(super) order: Vec<usize>,
    pub(super) default: usize,
    pub(super) loaders: Vec<Found>,
    /// There is a LUKS volume.
    pub(super) locked: bool,
    /// [`count`]'s file systems before the look: another number then is something it may have missed.
    pub(super) files: usize,
}

impl All {
    /// The volume an entry's root= names.
    pub(super) fn volume(&self, spec: &str) -> Option<usize> {
        self.volumes.iter().position(|v| v.is(spec))
    }

    /// What a person knows the partition `uuid` by, if it has a name.
    pub(super) fn named(&self, uuid: &str) -> &str {
        self.volumes.iter().find(|v| v.uuid == uuid).map_or("", Volume::name)
    }

    /// The first entry asked for that is here: its partition's place in `on`, or after them for one [`besides`], and
    /// its own there.
    pub(super) fn pick(&self, auto: &[String], choice: &Choice) -> Option<(usize, usize)> {
        let programs = besides(&self.loaders, auto);
        let lists: Vec<&List> = self.order.iter().map(|&i| &self.on[i].part.list).collect();
        let named = choice.entry.iter().map(|n| Want { name: n.clone(), good: false, once: false });
        named.chain(choice.default.iter().cloned()).find_map(|w| {
            let (n, at) = pick(&lists, &programs, None, core::slice::from_ref(&w)).ok()??;
            Some((self.order.get(n).copied().unwrap_or(self.on.len()), at))
        })
    }
}

/// How LVM's physical volumes start, in one of the first four sectors, and where Linux's RAIDs of version 1.1 and 1.2
/// have their mark.
fn is_member(b: &[u8]) -> bool {
    let raid = |at: usize| efi::le32(b, at) == Some(0xa92b_4efc);
    (0..4).any(|n| b.get(n * 512..).is_some_and(|b| b.starts_with(b"LABELONE"))) || raid(0) || raid(4096)
}

/// What only psboot's Linux can look into, unless an entry's root= names it: that is what it is for then.
struct Doubt {
    volume: usize,
    why: Why,
}

struct Looked<'a> {
    bs: &'a BootServices,
    alone: bool,
    /// psboot's partition.
    own: Handle,
    /// What the firmware's boot options start; none: no boot loaders are to be shown.
    starts: Option<&'a [Starts]>,
    all: All,
    /// Those that boot without entries, unless others' entries boot them.
    bare: Vec<On>,
    doubts: Vec<Doubt>,
    /// There is LVM or a RAID.
    members: bool,
}

const LIVE: Why = "a live image or an installer, which psboot's Linux boots";
const MACOS: Why = "macOS, which psboot's Linux starts";
const MACOS_LOADER: &str = "\\System\\Library\\CoreServices\\boot.efi";
const TWO: Why = "two partitions with one GUID";
const MEMBERS: Why = "LVM or a RAID whose volumes may have entries";
const UNREAD: Why = "a partition that the firmware does not read";
const BARE: Why = "a system without entries on a partition of another type or a disk without a GPT";

impl Looked<'_> {
    /// What the start `b` of a partition that has nothing to show says, with its file system in `root` where the firmware
    /// reads it, as `volume`.
    fn other(&mut self, b: &[u8], volume: usize, why: Option<Why>) {
        let v = &self.all.volumes[volume];
        let doubt = match (&v.fs, &v.root) {
            _ if b.starts_with(psboot_luks::MAGIC) => {
                self.all.locked = true;
                None
            }
            _ if is_member(b) => {
                self.members = true;
                None
            }
            (_, Some(root)) if root.has(MACOS_LOADER) => Some(MACOS),
            (_, Some(_)) => why,
            // Blank, or one that psboot's Linux has no driver for either.
            (None, None) => None,
            (Some(fs), None) => (!["ntfs", "exfat"].contains(&fs.kind)).then_some(why.unwrap_or(UNREAD)),
        };
        self.doubts.extend(doubt.map(|why| Doubt { volume, why }));
    }

    /// The disk `d`, called `name`.
    unsafe fn disk(&mut self, d: &Disk, name: &str, given: &Given, texts: &mut usize) -> Result<(), Why> {
        let auto = gpt::newest_root(&d.table).map(|e| format!("PARTUUID={}", e.uuid));
        let from = self.all.on.len();
        let others = d.table.iter().filter(|e| !gpt::TYPES.contains(&&e.kind[..]) && !NOT.contains(&&e.kind[..]));
        for e in d.parts.iter().chain(others) {
            let b = d.first(e, PROBE).unwrap_or_default();
            let volume = self.all.volumes.len();
            let part = unsafe { d.part(e, given, texts) };
            let bare = if let Ok(None) = part { d.bare(e, texts) } else { Ok(None) };
            // After these, which may have gone into a subvolume.
            let (dev, root) = d.root(e).unzip();
            let (uuid, label, disk) = (e.uuid.clone(), e.name.clone(), name.into());
            self.all.volumes.push(Volume { uuid, label, disk, fs: fs_in(&b), root });
            let boot = [gpt::ESP, gpt::XBOOTLDR].contains(&&e.kind[..]);
            match part {
                Ok(Some(part)) if self.alone || gpt::TYPES.contains(&&e.kind[..]) => {
                    if !self.alone && self.all.on.iter().any(|on| on.part.uuid == part.uuid) {
                        return Err(TWO);
                    }
                    self.all.on.push(On { part, volume, auto: auto.clone() });
                }
                // A USB drive's, say, whose type psboot-stub does not look at.
                Ok(Some(_)) => return Err("entries on a partition of another type"),
                Ok(None) => match bare {
                    Ok(Some(part)) if self.alone || gpt::TYPES.contains(&&e.kind[..]) => {
                        self.bare.push(On { part, volume, auto: None })
                    }
                    bare => self.other(&b, volume, bare.map_or_else(Some, |part| part.map(|_| BARE))),
                },
                Err(why) if !self.alone && boot && !b.starts_with(psboot_luks::MAGIC) => return Err(why),
                Err(why) => self.other(&b, volume, Some(why)),
            }
            unsafe { self.loaders(dev, volume, name) };
        }
        // In the order of [`gpt::TYPES`] until now.
        let n = |on: &On| d.table.iter().find(|e| e.uuid == on.part.uuid).map_or(0, |e| e.n);
        let mut at: Vec<usize> = (from..self.all.on.len()).collect();
        at.sort_by_key(|&i| n(&self.all.on[i]));
        self.all.order.extend((from..self.all.on.len()).map(|i| from + at.iter().position(|&a| a == i).unwrap_or(0)));
        self.all.on[from..].sort_by_key(n);
        Ok(())
    }

    /// The boot loaders on `volume`, the partition `dev` of the disk called `disk`.
    unsafe fn loaders(&mut self, dev: Option<Handle>, volume: usize, disk: &str) {
        let All { on, volumes, .. } = &self.all;
        let v = &volumes[volume];
        let (Some(dev), Some(root), Some(starts)) = (dev, &v.root, self.starts) else { return };
        // It starts them without the drivers beside psboot.
        if v.fs.as_ref().is_none_or(|f| f.kind != "vfat") {
            return;
        }
        let list = on.iter().filter(|on| on.volume == volume).flat_map(|on| &on.part.list);
        let found = unsafe { loaders::on(self.bs, (dev, root), dev == self.own, starts, list.map(|(s, _)| s)) };
        self.all.loaders.extend(found.into_iter().map(|loader| Found { dev, disk: disk.into(), loader }));
    }

    /// A device `h` that is no partition of a GPT: a disk without a table, or a partition of an MBR's.
    unsafe fn loose(&mut self, h: Handle, given: &Given, texts: &mut usize) -> Result<(), Why> {
        let Some((b, _)) = (unsafe { start_of(self.bs, PROBE, h) }) else { return Ok(()) };
        let path = unsafe { efi::device_path(self.bs, h) }.unwrap_or_default();
        let d = Disk::with(self.bs, path, vec![], self.alone);
        let (fs, volume, mut why) = (fs_in(&b), self.all.volumes.len(), None);
        let part = |(root, list)| On { part: Part { dev: h, uuid: String::new(), root, list }, volume, auto: None };
        if let Some(found) = d.loose(h, given, texts)? {
            if !self.alone {
                return Err("entries on a disk without a GPT");
            }
            self.all.order.push(self.all.on.len());
            self.all.on.push(part(found));
        } else if let Some(root) = unsafe { File::root(self.bs, h) } {
            match d.bare_on(h, root, fs.as_ref().map_or("", |f| &f.uuid), texts) {
                Ok(Some(found)) if self.alone => self.bare.push(part(found)),
                bare => why = bare.map_or_else(Some, |found| found.map(|_| BARE)),
            }
        }
        let root = unsafe { File::root(self.bs, h) };
        self.all.volumes.push(Volume { fs, root, ..Default::default() });
        self.other(&b, volume, why);
        let name = self.all.volumes[volume].name().to_string();
        unsafe { self.loaders(Some(h), volume, &name) };
        Ok(())
    }

    /// macOS, as an entry of each partition it is on.
    unsafe fn macos(&mut self) {
        for (dev, root) in unsafe { macs(self.bs) } {
            let source = Source { boots: MACOS_LOADER.into(), name: programs::OSX.into(), ..Default::default() };
            let title = programs::shown(programs::OSX).map(|(title, _)| title.into());
            let entry = Entry { title, efi: Some(MACOS_LOADER.into()), program: true, ..Default::default() };
            let part = Part { dev, uuid: String::new(), root, list: vec![(source, entry)] };
            self.all.order.push(self.all.on.len());
            self.all.on.push(On { part, volume: self.all.volumes.len(), auto: None });
            self.all.volumes.push(Volume::default());
        }
    }
}

/// The file systems with macOS that the firmware reads: a Mac's own reads APFS.
pub(super) unsafe fn macs(bs: &BootServices) -> Vec<(Handle, File)> {
    let all = Handles::new(bs, Some(&SimpleFileSystemProtocol::GUID));
    let root = |h| Some((h, unsafe { File::root(bs, h) }.filter(|r| r.has(MACOS_LOADER))?));
    all.iter().filter_map(root).collect()
}

/// How many file systems and USB devices the firmware has now: other numbers are a drive or a pad that came or went.
pub(super) fn count(bs: &BootServices) -> [usize; 2] {
    [&SimpleFileSystemProtocol::GUID, &UsbIoProtocol::GUID].map(|p| Handles::new(bs, Some(p)).iter().count())
}

/// What a person calls the disk at `path`, the first of its kind or a later one of `others`.
fn name_of<'a>(path: &[u8], others: impl Iterator<Item = &'a [u8]>) -> String {
    let kind = |path| {
        let has = |s| devpath::nodes(path).any(|n| n.is(DeviceType::MESSAGING, s));
        match () {
            _ if devpath::on_usb(path) => "USB drive",
            _ if has(DeviceSubType::MESSAGING_NVME_NAMESPACE) => "NVMe",
            _ if has(DeviceSubType::MESSAGING_SATA) => "SATA",
            _ => "Disk",
        }
    };
    let this = kind(path);
    match others.filter(|p| kind(p) == this).count() {
        0 => this.into(),
        n => format!("{this} {}", n + 1),
    }
}

/// The entries of all disks, that of psboot's partition first; an error where psboot's Linux may find more, unless
/// the stub is `alone`. `starts` as in [`Looked`].
pub(super) unsafe fn all(bs: &BootServices, given: &Given, starts: Option<&[Starts]>, alone: bool) -> Result<All, Why> {
    efi::connect_all(bs);
    let own = given.own;
    let disk = match unsafe { Disk::of(bs, own, alone) } {
        Err(_) if alone => None,
        disk => Some(disk?),
    };
    let (on, volumes, order, loaders) = (vec![], vec![], vec![], vec![]);
    let none = All { on, volumes, order, default: 0, loaders, locked: false, files: count(bs)[0] };
    let mut l = Looked { bs, alone, own, starts, all: none, bare: vec![], doubts: vec![], members: false };
    let mut texts = psboot_formats::bls::TEXTS_MAX;
    match &disk {
        Some(disk) => unsafe { l.disk(disk, &name_of(disk.path, [].into_iter()), given, &mut texts) }?,
        None => unsafe { l.loose(own, given, &mut texts) }?,
    }
    let loose = disk.is_none();
    let mut disks: Vec<Disk> = disk.into_iter().collect();
    let devices = Handles::new(bs, Some(&BlockIoProtocol::GUID));
    // Asked for each time: the firmware frees both when a drive goes.
    let device = |h| unsafe {
        let io = efi::protocol::<BlockIoProtocol>(bs, h, &BlockIoProtocol::GUID)?;
        Some((efi::device_path(bs, h)?, &*(*io).media))
    };
    let mut devices: Vec<Handle> = devices.iter().collect();
    // As psboot's Linux: what was plugged in to boot from first.
    devices.sort_by_cached_key(|&h| {
        !device(h).is_some_and(|(path, media)| media.removable_media.is_true() || devpath::on_usb(path))
    });
    for h in devices {
        let Some((path, media)) = device(h) else { continue };
        if !media.media_present.is_true() || on_gpt(path).is_some() || loose && h == own {
            continue;
        }
        if media.logical_partition.is_true() {
            // A CD's boot image is one too.
            unsafe { l.loose(h, given, &mut texts) }?;
            continue;
        }
        if unsafe { start_of(bs, PROBE, h) }.and_then(|(b, _)| fs_in(&b)).is_some_and(|f| f.kind == "iso9660") {
            if alone {
                continue;
            }
            return Err(LIVE);
        }
        if disks.iter().any(|d| d.path == path) {
            continue;
        }
        let table = unsafe { start_of(bs, GPT_START, h) }.and_then(|(b, sector)| gpt::at_start(&b, sector));
        match table {
            Some(table) => {
                let d = Disk::with(bs, path, table, alone);
                let name = name_of(path, disks.iter().map(|d| d.path));
                unsafe { l.disk(&d, &name, given, &mut texts) }?;
                disks.push(d);
            }
            None => unsafe { l.loose(h, given, &mut texts) }?,
        }
    }
    if alone && starts.is_some() {
        unsafe { l.macos() };
    }
    let Looked { mut all, mut bare, doubts, members, .. } = l;
    programs::number(all.loaders.iter_mut().map(|f| &mut f.loader.id));
    let roots_of = |on: &[On]| -> Vec<String> {
        let of = |on: &On, e| root_of(&options(e)).map(String::from).or(on.auto.clone());
        on.iter().flat_map(|on| on.part.list.iter().filter_map(move |(_, e)| of(on, e))).collect()
    };
    let mut roots = roots_of(&all.on);
    bare.retain(|on| !roots.iter().any(|r| all.volumes[on.volume].is(r)));
    roots.extend(roots_of(&bare));
    for on in bare {
        if !alone && all.on.iter().any(|o| o.part.uuid == on.part.uuid) {
            return Err(TWO);
        }
        all.order.push(all.on.len());
        all.on.push(on);
    }
    // A root= that names nothing here is on a volume in LVM, a RAID or LUKS.
    if !alone && members && !roots.iter().any(|r| all.volume(r).is_none()) {
        return Err(MEMBERS);
    }
    let named = |v: &Volume| roots.iter().any(|r| v.is(r));
    if let Some(d) = doubts.iter().find(|d| !alone && !named(&all.volumes[d.volume])) {
        return Err(d.why);
    }
    if let Some(&first) = all.order.first() {
        let on = &all.on[first];
        let disk = disks.iter().find(|d| d.table.iter().any(|e| e.uuid == on.part.uuid));
        // A partition of no GPT, without psboot's Linux.
        let loose = || Disk::with(bs, &[], vec![], alone);
        all.default = disk.map_or_else(|| loose().default(&on.part), |d| d.default(&on.part))?;
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volume_by_its_names() {
        let fs = Fs { kind: "ext4", label: "root".into(), uuid: "abcd-1".into(), devices: 1 };
        let mut v = Volume { uuid: "1234".into(), disk: "NVMe".into(), fs: Some(fs), ..Default::default() };
        for spec in ["PARTUUID=1234", "UUID=ABCD-1", "LABEL=root", "/dev/disk/by-uuid/abcd-1"] {
            assert!(v.is(spec), "{spec}");
        }
        assert!(!["PARTLABEL=", "UUID=1234", "/dev/sda1", "1234"].iter().any(|s| v.is(s)));
        assert_eq!(v.name(), "root");
        (v.label, v.fs) = ("System".into(), None);
        assert_eq!(v.name(), "System");
        v.label.clear();
        assert_eq!(v.name(), "NVMe");
    }

    #[test]
    fn disks_by_their_kind() {
        let path = |sub| [1, 1, 6, 0, 0, 5, 3, sub, 4, 0];
        let (nvme, usb) = (path(23), path(5));
        assert_eq!(name_of(&nvme, [].into_iter()), "NVMe");
        assert_eq!(name_of(&nvme, [&usb[..], &nvme].into_iter()), "NVMe 2");
        assert_eq!(name_of(&usb, [&nvme[..]].into_iter()), "USB drive");
    }

    #[test]
    fn members_of_a_volume() {
        let mut b = vec![0; PROBE];
        assert!(!is_member(&b));
        b[512..520].copy_from_slice(b"LABELONE");
        assert!(is_member(&b) && !is_member(&b[..512]));
        b[512] = 0;
        b[4096..4100].copy_from_slice(&0xa92b_4efcu32.to_le_bytes());
        assert!(is_member(&b));
    }
}
