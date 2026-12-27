//! `target=free`: the root in one new partition in the free space of the drive the settings name, nothing else on
//! that drive changed (psboot_blk::free says where it may go), and no boot files: psboot finds the root's own, in
//! ostree's /boot, when it scans the partitions. On composefs, which keeps its boot files on an ESP, they go on the
//! ESP psboot was started from, which the settings name (`esp=`) and which keeps psboot's files ([`crate::esp`]): the
//! method is kept to it (the runtime's udev database shows no other, [`devices`]), and every other partition of the
//! drive is read-only while it runs ([`Target::keep`]). `remove` deletes such a partition again, with its entries and
//! kernels on that ESP, and a failed install its own.
use crate::auto::Step;
use crate::platform::names;
use crate::root::Root;
use crate::target::{Target, named_disk};
use crate::{Dev, Res, ask, blkpg, dev_name, esp, log, mounts, open, part_path, runtime, sysfs};
use psboot_blk::free::{self, ALIGN, MARK};
use psboot_blk::gpt::{self, Damaged, Entry};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{FileExt, FileTypeExt};
use std::path::Path;

/// The root's label when the settings name none.
pub const LABEL: &str = "linux";

/// A disk's logical sector size.
pub fn sector_of(disk: &str) -> u64 {
    sysfs(disk, "queue/logical_block_size").and_then(|s| s.parse().ok()).unwrap_or(512)
}

fn is_block(path: &str) -> bool {
    fs::metadata(path).is_ok_and(|m| m.file_type().is_block_device())
}

/// A new random GUID (version 4).
pub fn guid() -> Res<String> {
    let mut g = [0; 16];
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut g)).map_err(|e| format!("/dev/urandom: {e}"))?;
    g[7] = g[7] & 0x0f | 0x40;
    g[8] = g[8] & 0x3f | 0x80;
    Ok(gpt::guid(&g))
}

/// The GPT name of a root labelled `label` that this installer installs.
pub fn part_name(label: &str) -> Res<String> {
    let name = format!("{MARK}{label}");
    match name.encode_utf16().count() {
        ..=36 => Ok(name),
        _ => Err(format!("{name}: longer than a GPT name's 36 characters")),
    }
}

/// The used entries of the GPT on `f`, the one to add for a root labelled `label` in the room psboot_blk::free
/// finds, `bytes` of it or all of it, and where that is, in words. Writes nothing.
pub fn plan(f: &File, sector: u64, bytes: Option<u64>, label: &str) -> Res<(Vec<Entry>, Entry, String)> {
    let (l, was) = gpt::both(f, sector)?;
    let slots = free::Slots::of(&was);
    let room = free::room(sector, (l.first_usable, l.last_usable), l.entries, &was, slots)?;
    let (first_lba, last_lba) = free::sized(&room, sector, bytes)?;
    let name = part_name(label)?;
    let kind = if gpt::ROOT.is_empty() { gpt::LINUX_DATA } else { gpt::ROOT };
    // Another system on the drive that finds its root by type must not take this one: it boots by root=UUID=.
    let e = Entry { n: room.slot, kind: kind.into(), uuid: guid()?, name, first_lba, last_lba, attrs: gpt::NO_AUTO };
    let mut place = format!("in the free space {}", free::place(&room, &was));
    if let Some(r) = free::renumbered(&free::moved(&was, e.n, true, slots), true) {
        place += &format!("; {r}");
    }
    Ok((was, e, place))
}

/// `was` with `e` put in its slot, those that [`free::moved`] names one slot up.
pub fn with(was: &[Entry], e: &Entry) -> Vec<Entry> {
    let moved = free::moved(was, e.n, true, free::Slots::of(was));
    let up = |x: &Entry| Entry { n: if moved.contains(&x) { x.n + 1 } else { x.n }, ..x.clone() };
    let mut now: Vec<Entry> = was.iter().map(up).chain([e.clone()]).collect();
    now.sort_by_key(|x| x.n);
    now
}

/// `was` without partition `n`, those that [`free::moved`] names one slot down.
pub fn without(was: &[Entry], n: u32) -> Vec<Entry> {
    let moved = free::moved(was, n, false, free::Slots::of(was));
    let down = |x: &Entry| Entry { n: if moved.contains(&x) { x.n - 1 } else { x.n }, ..x.clone() };
    was.iter().filter(|x| x.n != n).map(down).collect()
}

fn unchanged(f: &File, sector: u64, was: &[Entry]) -> Res {
    match gpt::both(f, sector)?.1 == was {
        true => Ok(()),
        false => Err("its partitions changed since they were read".into()),
    }
}

/// `e` added to the GPT on `f`, which still has `was`, those from its slot on moved one slot up on an Apple Silicon
/// disk (gpt::shift), none on another (gpt::fill): the first MiB of its partition emptied, then the table, read back.
pub fn add(f: &File, sector: u64, was: &[Entry], e: &Entry) -> Res {
    unchanged(f, sector, was)?;
    let mib = vec![0; ALIGN.min((e.last_lba + 1 - e.first_lba) * sector) as usize];
    f.write_all_at(&mib, e.first_lba * sector).and_then(|_| f.sync_data()).map_err(|e| e.to_string())?;
    write_slot(f, sector, was, e.n, Some(e)).map_err(|e| e.to_string())?;
    read_back(f, sector, &with(was, e))
}

/// Slot `n` of the GPT on `f` filled with `e` or emptied, as psboot_blk::free has it for the disk.
fn write_slot(f: &File, sector: u64, was: &[Entry], n: u32, e: Option<&Entry>) -> std::io::Result<()> {
    match free::Slots::of(was) {
        free::Slots::Ordered => gpt::shift(f, sector, was, n, e),
        free::Slots::FirstUnused => gpt::fill(f, sector, was, n, e),
    }
}

fn read_back(f: &File, sector: u64, want: &[Entry]) -> Res {
    match gpt::both(f, sector) {
        Ok((_, now)) if now == want => Ok(()),
        Ok(_) => Err("its table read back is not the one written".into()),
        Err(e) => Err(format!("its table read back: {e}")),
    }
}

/// The used entries of the GPT on `f` and its partition `n`, when that is one to remove (psboot_blk::free) and, with
/// `name`, still named so. Writes nothing.
pub fn removal(f: &File, sector: u64, n: u32, name: Option<&str>) -> Res<(Vec<Entry>, Entry)> {
    let (l, was) = gpt::both(f, sector)?;
    free::checked((l.first_usable, l.last_usable), &was, free::Slots::of(&was))?;
    let e = free::removable(&was, n)?.clone();
    if let Some(name) = name.filter(|&w| w != e.name) {
        return Err(format!("partition {n} is named {}, not {name}", e.name));
    }
    Ok((was, e))
}

/// Partition `n` taken out of the GPT on `f`, which still has `was`, those after it moved one slot down on an Apple
/// Silicon disk; read back.
pub fn delete(f: &File, sector: u64, was: &[Entry], n: u32) -> Res {
    unchanged(f, sector, was)?;
    write_slot(f, sector, was, n, None).map_err(|e| e.to_string())?;
    read_back(f, sector, &without(was, n))
}

pub fn lbas(v: &[Entry]) -> Vec<(u32, u64, u64)> {
    v.iter().map(|e| (e.n, e.first_lba, e.last_lba)).collect()
}

/// The table of `disk` changed from `was` to `now` by `write`, the kernel's partitions kept the table's: first the
/// partitions of `was` whose number or LBAs change (`out`) are taken out of the kernel's, which is refused, nothing
/// written, while one is in use; after the write, those `now` has and the kernel lacks are added (BLKPG: BLKRRPART
/// fails while any partition of the disk is in use). When the write fails, the kernel is given the table the disk
/// has then as UEFI and Linux read it (the primary, else the backup): the old one or the new one. A disk image
/// (no block device) only has the write. Under [`blkpg::lock`].
fn kernel_kept(
    disk: &str,
    sector: u64,
    was: &[Entry],
    out: &[Entry],
    now: &[Entry],
    write: impl FnOnce() -> Res,
) -> Res {
    if !is_block(disk) {
        return write();
    }
    blkpg::kernel_take(disk, sector, &lbas(out))?;
    let wrote = write();
    let table = match &wrote {
        Ok(()) => now.to_vec(),
        Err(w) => match File::open(disk).ok().and_then(|f| gpt::read(&f, sector)) {
            Some(t) => t,
            None => {
                return Err(format!(
                    "{w}; {disk}'s table cannot be read now, and the kernel is given none; a restart reads it"
                ));
            }
        },
    };
    let told = blkpg::kernel_parts(disk, sector, &lbas(&table));
    let which = if table == was {
        "the old one"
    } else if table == now {
        "the new one"
    } else {
        "neither"
    };
    match (wrote, told) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(e)) => Err(format!("{e}: {disk}'s table is the new one; a restart reads it")),
        (Err(w), Ok(())) => Err(format!("{w}; {disk}'s table read now is {which}, and the kernel has it")),
        (Err(w), Err(e)) => Err(format!("{w}; {disk}'s table read now is {which}; {e}; a restart reads it")),
    }
}

pub fn whole_disk(drive: &str) -> Res<String> {
    let disk = if drive.starts_with('/') { drive.to_string() } else { format!("/dev/{drive}") };
    if sysfs(&disk, "partition").is_some() {
        return Err(format!("{disk} is a partition, not a whole disk"));
    }
    Ok(disk)
}

pub fn open_rw(disk: &str) -> Res<File> {
    OpenOptions::new().read(true).write(true).open(disk).map_err(|e| format!("{disk}: {e}"))
}

/// Which copy of a GPT is damaged, and which it is written again from, in words.
fn copies(d: Damaged) -> (&'static str, &'static str) {
    match d {
        Damaged::Primary => ("the copy of its partition table at its start", "the one at its end"),
        Damaged::Backup => ("the copy of its partition table at its end", "the one at its start"),
    }
}

/// For a GPT that is refused: how to put it right, where `repair` does.
fn repair_hint(f: &File, sector: u64, disk: &str) -> String {
    match gpt::damaged(f, sector) {
        Some(d) => format!(
            ": {} is damaged; {} repair {disk} writes it again from {}",
            copies(d).0,
            names().words.command,
            copies(d).1
        ),
        None => String::new(),
    }
}

/// `repair DRIVE`: the copy of the whole disk DRIVE's GPT that fails its checks, as a write that was cut short
/// leaves one, written again from the copy that passes them, once agreed to (gpt::repair). The partitions are the
/// ones the whole copy has, which psboot reads already; the kernel, which does not read a backup copy, is given
/// them (BLKPG). Nothing else is written.
pub fn repair(drive: &str, yes: bool) -> Res {
    let disk = whole_disk(drive)?;
    let sector = sector_of(&disk);
    let f = File::open(&disk).map_err(|e| format!("{disk}: {e}"))?;
    let Some(d) = gpt::damaged(&f, sector) else {
        return match gpt::both(&f, sector) {
            Ok(_) => Err(format!("{disk}: both copies of its partition table are whole and agree: nothing to repair")),
            Err(e) => Err(format!("{disk}: {e}: not something this repairs; not changing it")),
        };
    };
    drop(f);
    let (bad, good) = copies(d);
    log(&format!("{disk}: {bad} is damaged, out of date or not at its place; {good} passes its checks"));
    let what = format!(
        "This writes {bad} of {disk} again from {good}. Its partitions stay as they are; nothing else on {disk} changes."
    );
    ask(yes, &what, "REPAIR")?;
    let _lock = blkpg::lock(&disk)?;
    let f = open_rw(&disk)?;
    gpt::repair(&f, sector, d).map_err(|e| format!("{disk}: {e}"))?;
    log(&format!("{disk}: its partition table is repaired: both copies are whole and agree"));
    if is_block(&disk) {
        let table = gpt::read(&f, sector).unwrap_or_default();
        blkpg::kernel_parts(&disk, sector, &lbas(&table)).map_err(|e| format!("{disk}: {e}; a restart reads it"))?;
    }
    Ok(())
}

/// `remove DRIVE N`: partition N of the whole disk DRIVE taken out of its table once agreed to, when psboot's
/// installer installed to it, those after it moved one slot down on an Apple Silicon disk; with `name`, only while it
/// is named so; with `esp`, the root's entries and kernels on it deleted first ([`esp::clean`]). Refused, nothing
/// written, while it or one that moves is in use, or `esp` is mounted.
pub fn remove(drive: &str, n: u32, name: Option<&str>, esp: Option<&str>, yes: bool) -> Res {
    let disk = whole_disk(drive)?;
    let sector = sector_of(&disk);
    let f = File::open(&disk).map_err(|e| format!("{disk}: {e}"))?;
    let (was, e) = removal(&f, sector, n, name)
        .map_err(|e| format!("{disk}: {e}; not changing it{}", repair_hint(&f, sector, &disk)))?;
    drop(f);
    let part = part_path(&disk, n);
    let mib = ((e.last_lba + 1 - e.first_lba) * sector) >> 20;
    log(&format!("{part}: {}, {mib} MiB", e.name));
    let owned = esp.map(|esp| esp::owned_on(esp, &part).map(|o| o.map(|o| (esp, o)))).transpose()?.flatten();
    let on_esp = match &owned {
        Some((esp, (_, o))) if !o.entries.is_empty() => {
            log(&format!("{esp}: its {}", [&o.entries[..], &o.files[..]].concat().join(", ")));
            format!(", and its {} boot entries and the kernels only they name on {esp}", o.entries.len())
        }
        _ => String::new(),
    };
    let moved = free::moved(&was, n, false, free::Slots::of(&was));
    for p in [n].into_iter().chain(moved.iter().map(|x| x.n)).map(|k| part_path(&disk, k)) {
        if let Some(m) = mounts::of(&p).first() {
            return Err(format!("{p} is mounted on {}; not changing {disk}", m.display()));
        }
    }
    let then = free::renumbered(&moved, false).map_or(String::new(), |r| format!(" Then {r}."));
    let what = format!("This deletes {part} and all on it{on_esp}.{then} Nothing else on {disk} changes.");
    ask(yes, &what, "DELETE")?;
    if let Some((esp, (uuid, _))) = &owned {
        let out: Vec<Entry> = was.iter().filter(|x| x.n == n || moved.contains(x)).cloned().collect();
        not_in_use(&disk, sector, &out)?;
        esp::clean_on(esp, uuid, None)?;
    }
    take_out(&disk, sector, &was, n)?;
    log(&format!("{part} ({}) deleted{}", e.name, then.trim_end_matches('.').replace(" Then", ";")));
    Ok(())
}

/// Refused while one of `parts` of `disk` is in use, by swap or device-mapper too: the kernel lets go of them and is
/// given them again. The ESP may be one, so this ends before anything is mounted.
fn not_in_use(disk: &str, sector: u64, parts: &[Entry]) -> Res {
    if !is_block(disk) {
        return Ok(());
    }
    let _lock = blkpg::lock(disk)?;
    blkpg::kernel_take(disk, sector, &lbas(parts))?;
    blkpg::kernel_parts(disk, sector, &lbas(parts)).map_err(|e| format!("{disk}: {e}; a restart reads its table"))
}

/// `e` added to `disk` of `bytes`, whose GPT still has `was` (as [`plan`] found them), the kernel's partitions kept
/// the table's ([`kernel_kept`]): refused, nothing written, while a partition that moves is in use.
pub fn put(disk: &str, sector: u64, bytes: u64, was: &[Entry], e: &Entry) -> Res {
    let _lock = blkpg::lock(disk)?;
    let mut f = open_rw(disk)?;
    let size = f.seek(SeekFrom::End(0)).map_err(|e| format!("{disk}: {e}"))?;
    if size != bytes {
        return Err(format!("{disk} has {size} bytes now, not {bytes}; not changing it"));
    }
    unchanged(&f, sector, was).map_err(|e| format!("{disk}: {e}; not changing it"))?;
    log(&format!("{disk}: adding partition {} ({})", e.n, e.name));
    let out: Vec<Entry> = free::moved(was, e.n, true, free::Slots::of(was)).into_iter().cloned().collect();
    kernel_kept(disk, sector, was, &out, &with(was, e), || add(&f, sector, was, e)).map_err(|e| format!("{disk}: {e}"))
}

/// Partition `n` taken out of the GPT of `disk`, which still has `was`, those after it moved one slot down on an
/// Apple Silicon disk, the kernel's partitions kept the table's ([`kernel_kept`]): refused, nothing written, while
/// one that moves is in use.
fn take_out(disk: &str, sector: u64, was: &[Entry], n: u32) -> Res {
    let moved = free::moved(was, n, false, free::Slots::of(was));
    let out: Vec<Entry> = was.iter().filter(|x| x.n == n || moved.contains(x)).cloned().collect();
    let _lock = blkpg::lock(disk)?;
    kernel_kept(disk, sector, was, &out, &without(was, n), || delete(&open_rw(disk)?, sector, was, n))
        .map_err(|e| format!("{disk}: {e}"))
}

/// `e`, which [`put`] added to `disk` whose GPT had `was`, taken out again as `remove` takes one out, unasked: the
/// table `was` again. Refused, nothing written, when the table is no longer the one put wrote (`e` in its slot, its
/// GUID, name and LBAs, the others as they were) or as `remove` refuses; and while `e` is mounted, once the runtime's
/// mounts, where the method mounts it, are undone.
pub fn take_back(disk: &str, sector: u64, was: &[Entry], e: &Entry) -> Res {
    let part = part_path(disk, e.n);
    if mounts::of(&part).iter().any(|m| m.starts_with(runtime::DIR)) {
        runtime::unmount(Path::new(runtime::DIR))?;
    }
    if let Some(m) = mounts::of(&part).first() {
        return Err(format!("{part} is mounted on {}; not changing {disk}", m.display()));
    }
    let f = File::open(disk).map_err(|x| format!("{disk}: {x}"))?;
    let (now, found) = removal(&f, sector, e.n, None).map_err(|x| format!("{disk}: {x}; not changing it"))?;
    drop(f);
    if found != *e {
        return Err(format!(
            "{disk}: partition {} is {} (GUID {}, LBA {}..{}), not the one made for this install; not changing it",
            e.n, found.name, found.uuid, found.first_lba, found.last_lba
        ));
    }
    if now != with(was, e) {
        return Err(format!("{disk}: its other partitions changed since one was added; not changing it"));
    }
    take_out(disk, sector, &now, e.n)
}

/// `devices DEV ESP`, which the method asks for before bootc looks for an ESP to share: udev's database for the disk
/// of DEV in the runtime (where no udev writes one), in which ESP, a partition of that disk with an ESP's type, is
/// the only one with an ESP's type. bootc takes the first ESP lsblk lists on the root's disk, and lsblk reads that
/// database; the method checks what lsblk lists before bootc runs.
pub fn devices(dev: &str, esp: &str) -> Res {
    let name = dev_name(dev).ok_or_else(|| format!("{dev}: not a device"))?;
    let disk = format!("/dev/{}", psboot_blk::root::disk_of(&name));
    let n = esp::number_on(esp, &disk).ok_or_else(|| format!("{esp} is not a partition of {disk}, where {dev} is"))?;
    let is = |t: &[Entry], _| t.iter().any(|e| e.n == n && e.kind.eq_ignore_ascii_case(gpt::ESP)).then_some(n);
    match crate::udev::write_db_one_esp(Path::new("/"), &name, is) {
        Ok(Some(_)) => {
            log(&format!("udev database: {esp} is the only ESP of {disk}"));
            Ok(())
        }
        Ok(None) => Err(format!("udev database: none written: {esp} is no ESP in {disk}'s GPT")),
        Err(e) => Err(format!("udev database: {e}")),
    }
}

/// What the method put on `esp` for the root on `part` deleted ([`esp::clean`]), after a failed install: nothing
/// where `part` has no root's file system yet. `before`: bootc's directories of kernels that were there.
pub fn clean_after(esp: &str, part: &str, before: &[String]) -> Res {
    if mounts::of(esp).iter().any(|m| m.starts_with(runtime::DIR)) {
        runtime::unmount(Path::new(runtime::DIR))?;
    }
    match esp::root_uuid(part) {
        Some(uuid) => esp::clean_on(esp, &uuid, Some(before)),
        None => Ok(()),
    }
}

/// For a backend that keeps its boot files on an ESP: the number on `disk`, whose GPT has `was`, of `esp`, the one
/// psboot was started from, when it can take them beside psboot's; and bootc's directories of kernels there now.
pub fn shared_with_psboot(
    root: &Root,
    esp: Option<&str>,
    disk: &str,
    was: &[Entry],
) -> Res<Option<(u32, Vec<String>)>> {
    match (root.backend.uses_esp(), esp) {
        (false, _) => Ok(None),
        (true, None) => Err(format!(
            "{} in free space keeps its boot files on the ESP psboot was started from, and the settings name \
             none (esp=); not changing {disk}",
            root.backend.name()
        )),
        (true, Some(esp)) => {
            let (s, kernels) = esp::found(esp, disk, was).map_err(|e| format!("{e}; not changing {disk}"))?;
            s.refused().map_err(|e| format!("{esp}: {e}; not changing {disk}"))?;
            log(&format!(
                "{esp}: {} on its ESP beside psboot's files, which stay as they are; {} MiB free there",
                root.backend.name(),
                s.free >> 20
            ));
            Ok(esp::number_on(esp, disk).map(|n| (n, kernels)))
        }
    }
}

/// Where [`Free::find`] puts the root, and the ESP it shares with psboot ([`shared_with_psboot`]): its number now, and
/// once the root is in.
struct At {
    disk: String,
    sector: u64,
    was: Vec<Entry>,
    entry: Entry,
    esp: Option<(u32, Vec<String>)>,
}

impl At {
    /// The shared ESP's device, once the root is added.
    fn esp(&self) -> Option<String> {
        let moves =
            |n: u32| free::moved(&self.was, self.entry.n, true, free::Slots::of(&self.was)).iter().any(|x| x.n == n);
        self.esp.as_ref().map(|&(n, _)| part_path(&self.disk, if moves(n) { n + 1 } else { n }))
    }
}

/// The drive a menu named by its kernel name and size, a new partition of `size` bytes (all of the room without)
/// added to it once the image and the runtime are found; for composefs, the ESP psboot was started from, `esp`.
pub struct Free {
    name: String,
    bytes: u64,
    size: Option<u64>,
    esp: Option<String>,
    at: Option<At>,
    /// Whether [`Target::prepare`] added the partition in this run.
    made: bool,
}

impl Free {
    pub fn new(name: &str, bytes: u64, size: Option<u64>, esp: Option<&str>) -> Free {
        Free { name: name.into(), bytes, size, esp: esp.map(String::from), at: None, made: false }
    }

    fn at(&self) -> Res<&At> {
        self.at.as_ref().ok_or_else(|| "no drive found yet".into())
    }
}

impl Target for Free {
    fn name(&self) -> &'static str {
        LABEL
    }

    fn find(&mut self, _image: &str, root: &Root) -> Res {
        let disk = named_disk(&self.name, self.bytes)?;
        let sector = sector_of(&disk);
        let f = File::open(&disk).map_err(|e| format!("{disk}: {e}"))?;
        let (was, entry, place) = plan(&f, sector, self.size, &root.label)
            .map_err(|e| format!("{disk}: {e}; not changing it{}", repair_hint(&f, sector, &disk)))?;
        let esp = shared_with_psboot(root, self.esp.as_deref(), &disk, &was)?;
        log(&format!(
            "{disk}: partition {} ({}), {} MiB {place}, once the image and the runtime are found; nothing on any \
             other partition changes",
            entry.n,
            entry.name,
            ((entry.last_lba + 1 - entry.first_lba) * sector) >> 20
        ));
        if let Some((n, _)) = esp {
            let others: Vec<String> = was.iter().filter(|x| x.n != n).map(|x| part_path(&disk, x.n)).collect();
            crate::target::none_writable(&others).map_err(|e| format!("{e}; not changing {disk}"))?;
        }
        self.at = Some(At { disk, sector, was, entry, esp });
        Ok(())
    }

    fn prepare(&mut self, _image: &str, root: &Root) -> Res {
        let a = self.at()?;
        let (disk, e) = (&a.disk, &a.entry);
        let canon = |p: &str| fs::canonicalize(p).unwrap_or_else(|_| p.into());
        let stores =
            [&root.stored.image, &root.stored.runtime, &root.stored.kernel].map(|l| l.as_ref().map(|l| canon(l.dev())));
        if let Some(p) = free::moved(&a.was, e.n, true, free::Slots::of(&a.was))
            .iter()
            .map(|x| part_path(disk, x.n))
            .find(|p| stores.contains(&Some(canon(p))))
        {
            return Err(format!(
                "the image store is on {p}, which this install renumbers: put it on another drive; not changing {disk}"
            ));
        }
        let step = Step::start("adding the partition")?;
        put(disk, a.sector, self.bytes, &a.was, e)?;
        drop(step);
        log(&format!("installing to {}", part_path(disk, e.n)));
        self.made = true;
        Ok(())
    }

    /// The partition prepare added in this run, taken out again ([`take_back`]); first, with a shared ESP, what the
    /// method put there for its root ([`esp::clean`]).
    fn undo(&mut self, _root: &Root) -> Res<Option<String>> {
        if !std::mem::take(&mut self.made) {
            return Ok(None);
        }
        let a = self.at()?;
        let (disk, e) = (&a.disk, &a.entry);
        let part = format!("{} ({})", part_path(disk, e.n), e.name);
        if let Some(esp) = a.esp()
            && let Err(x) = clean_after(&esp, &part_path(disk, e.n), a.esp.as_ref().map_or(&[], |(_, k)| k))
        {
            return Err(format!(
                "{part}, made for it, not removed: {x}; remove it with {} remove {disk} {} --name {} --esp {esp}",
                names().words.command,
                e.n,
                e.name
            ));
        }
        log(&format!("removing {part} again"));
        match take_back(disk, a.sector, &a.was, e) {
            Ok(()) => Ok(Some(format!("{part}, made for it, removed again: {disk}'s partitions are as before"))),
            Err(x) => Err(format!(
                "{part}, made for it, not removed: {x}; remove it with {} remove {disk} {} --name {}",
                names().words.command,
                e.n,
                e.name
            )),
        }
    }

    fn open_root(&self, _root: &Root) -> Res<(String, Dev, Option<String>)> {
        let a = self.at()?;
        let part = part_path(&a.disk, a.entry.n);
        Ok((part.clone(), open(&part, "was the drive unplugged?", true)?, None))
    }

    fn boot_files(&mut self, _dir: &Path, _root: &Root) -> Res {
        match self.at()?.esp() {
            Some(esp) => log(&format!("no boot files: psboot finds the root's entries on {esp}, its own ESP")),
            None => log("no boot files: psboot finds the root's own in its /boot"),
        }
        Ok(())
    }

    fn shared_esp(&self) -> Option<String> {
        self.at().ok()?.esp()
    }

    /// With a shared ESP: every partition of the drive but it and the root, which bootc must not take for its ESP.
    fn keep(&self) -> Vec<String> {
        let Ok(a) = self.at() else { return vec![] };
        let Some(esp) = a.esp() else { return vec![] };
        let others = with(&a.was, &a.entry).into_iter().filter(|x| x.n != a.entry.n);
        others.map(|x| part_path(&a.disk, x.n)).filter(|p| *p != esp).collect()
    }

    /// Nothing an image store may be on: the partition does not exist yet.
    fn parts(&self) -> Vec<String> {
        vec![]
    }
}

#[cfg(test)]
pub(crate) mod tests;
