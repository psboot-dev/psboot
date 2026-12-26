//! `partition DRIVE`: a partitioning tool, psboot's or another, run on what a person may divide of a drive, as a disk
//! of its own ([`crate::nbd`]). What it formats is written at once, as on any disk; the partitions it made or deleted
//! are changed in the drive's table once it ends. Those that are not Linux's (macOS, an ESP) can be deleted, no more,
//! and none is made; psboot's tool says first what is lost.
use crate::blkpg::{self, kernel_parts, kernel_take};
use crate::free::{guid, lbas, open_rw, part_name, sector_of, whole_disk};
use crate::nbd::{Nbd, Shown};
use crate::root::Root;
use crate::{Res, log, runtime};
use psboot_blk::free::{APFS, Slots, kind_name};
use psboot_blk::gpt::{self, ESP, Entry, Layout};
use psboot_blk::view::{View, linux, merged, view};
use std::fs::File;
use std::path::Path;
use std::process::Command;

/// The tool's environment: its disk's node.
const DISKS: &str = "PSBOOT_DISKS";
/// And a line for each partition there that is not Linux's: its GUID, a space, and what to say before it is deleted;
/// nothing for one that has to stay.
const OTHERS: &str = "PSBOOT_OTHERS";

/// What a drive that a person divides keeps where: the defaults are a drive's whose GPT is where UEFI has it.
pub trait Divided: Sync {
    /// Its table's layout and used entries, checked.
    fn read(&self, f: &File, sector: u64) -> Res<(Layout, Vec<Entry>)> {
        gpt::both(f, sector)
    }

    /// The table that has the used entries `was` changed to `now`.
    fn write(&self, f: &File, sector: u64, was: &[Entry], now: &[Entry]) -> Res {
        gpt::replace(f, sector, was, now).map_err(|e| e.to_string())
    }

    /// The GPT name of the partition of a root labelled `label`.
    fn name(&self, label: &str) -> Res<String> {
        part_name(label)
    }

    /// The ESP of `disk`, whose table has `was`, that a backend's boot files go on beside the ones there; `named` is
    /// the settings' (esp=).
    fn esp(&self, disk: &str, was: &[Entry], named: Option<&str>) -> Option<String> {
        let _ = (disk, was);
        named.map(String::from)
    }

    /// The platform's boot files for the root now on `disk`, whose tree is mounted at `tree`.
    fn boot_files(&self, disk: &str, tree: &Path, root: &Root) -> Res {
        let _ = (disk, tree, root);
        Ok(())
    }
}

pub struct Ordinary;

impl Divided for Ordinary {}

/// `partition DRIVE [-- PROGRAM ARGS...]`: `program`, or psboot's partitioner where it is empty, run on the view of
/// `drive`, then the table it leaves written. The kernel has none of the partitions shown meanwhile, and nothing it
/// had cached of one is read once the tool wrote there: refused, nothing written, while a Linux one is in use; another
/// one in use has to stay.
pub fn command(d: &dyn Divided, drive: &str, program: &[&str]) -> Res {
    run(d, &whole_disk(drive)?, program)
}

fn run(d: &dyn Divided, disk: &str, program: &[&str]) -> Res {
    let sector = sector_of(disk);
    let named = |e: String| format!("{disk}: {e}");
    let _lock = blkpg::lock(disk)?;
    let f = open_rw(disk)?;
    let (layout, was) = d.read(&f, sector).map_err(|e| format!("{disk}: {e}; not changing it"))?;
    let slots = Slots::of(&was);
    let view = view(sector, (layout.first_usable, layout.last_usable), &was, slots)
        .map_err(named)?
        .ok_or_else(|| format!("{disk} has no free space and no Linux partition to change"))?;
    let (ours, others): (Vec<_>, Vec<_>) = was.iter().filter(|e| view.holds(e)).cloned().partition(|e| linux(&e.kind));
    kernel_take(disk, sector, &lbas(&ours))?;
    let used = |e: &&Entry| kernel_take(disk, sector, &lbas(std::slice::from_ref(*e))).is_err();
    let stay: Vec<u32> = others.iter().filter(used).map(|e| e.n).collect();
    let r = on_view(&f, view, &was, &others, &stay, program).and_then(|(left, mut wrong)| {
        let left = linuxs(&was, left, &mut wrong);
        let gone = |e: &&Entry| !left.iter().any(|x| x.uuid.eq_ignore_ascii_case(&e.uuid));
        if let Some(e) = others.iter().filter(|e| stay.contains(&e.n)).find(gone) {
            return Err(format!("partition {} is in use and cannot be deleted; the table is not changed", e.n));
        }
        let now = merged(&was, view, &left, layout.entries, slots)?;
        if now == was {
            log(&format!("{disk}: its partitions are as they were"));
        } else {
            let kept = lbas(&now);
            let out: Vec<_> = lbas(&was).into_iter().filter(|p| !kept.contains(p)).collect();
            kernel_take(disk, sector, &out)?;
            d.write(&f, sector, &was, &now)?;
            log(&format!("{disk}: its partition table is changed"));
        }
        wrong.is_empty().then_some(()).ok_or_else(|| wrong.join("; "))
    });
    // Whichever table the drive has now.
    let told = d.read(&f, sector).and_then(|(_, now)| kernel_parts(disk, sector, &lbas(&now)));
    match (r, told) {
        (r, Ok(())) => r.map_err(named),
        (Ok(()), Err(e)) => Err(format!("{disk}: {e}; a restart reads it")),
        (Err(r), Err(e)) => Err(format!("{disk}: {r}; {e}; a restart reads it")),
    }
}

/// Of the entries `left` by a tool, those the drive's table takes: a new one of a type that is not Linux's is left out
/// (another ESP would be taken for the one that starts this machine), one that `was` there does not change between
/// Linux's types and others. What is wrong with them goes to `wrong`.
fn linuxs(was: &[Entry], left: Vec<Entry>, wrong: &mut Vec<String>) -> Vec<Entry> {
    let mut taken = vec![];
    for e in left {
        let before = was.iter().find(|x| x.uuid.eq_ignore_ascii_case(&e.uuid));
        let ours = linux(&e.kind);
        if before.map_or(ours, |x| linux(&x.kind) == ours) {
            taken.push(e);
            continue;
        }
        let kind = kind_name(&e.kind).unwrap_or("another");
        wrong.push(match before {
            Some(x) => format!("partition {} keeps its type: it was to be {kind}", x.n),
            None => {
                format!("a new partition was left out: its type was to be {kind}, and only Linux's can be made here")
            }
        });
        taken.extend(before.map(|x| Entry { kind: x.kind.clone(), ..e }));
    }
    taken
}

/// Less than macOS takes: an APFS container of this size on a Mac is what Asahi's installer made for psboot.
const STUB: u64 = 8 << 30;

/// What is lost with `e`, a partition of `bytes` that is not Linux's.
fn lost(e: &Entry, bytes: u64) -> &'static str {
    match e.kind.to_ascii_lowercase().as_str() {
        ESP => {
            "This is the EFI system partition: it has psboot and the boot files of the systems on this drive. Without it \
             none of them starts, psboot neither."
        }
        APFS if bytes < STUB => {
            "This small APFS container is what this Mac starts psboot or a Linux from. Without it that starts no more, \
             until it is installed again."
        }
        APFS => {
            "This is macOS, with its apps and every file in it. Nothing brings them back, and without macOS this Mac gets \
             no firmware updates."
        }
        _ => "This partition is not Linux's: it may be Windows, its recovery or its files. Nothing brings them back.",
    }
}

/// `program` run on `view` of the drive `f`, which has `was`, and in the view `others` that are not Linux's, of which
/// those numbered in `stay` cannot go: the entries it left, and what went wrong.
fn on_view(
    f: &File,
    view: View,
    was: &[Entry],
    others: &[Entry],
    stay: &[u32],
    program: &[&str],
) -> Res<(Vec<Entry>, Vec<String>)> {
    let nbd = Nbd::new(Shown::new(f.try_clone().map_err(|e| e.to_string())?, view, was, stay, &guid()?)?)?;
    log(&format!("what can be divided of the drive is {}", nbd.dev));
    let line = |e: &Entry| match stay.contains(&e.n) {
        true => format!("{} ", e.uuid),
        false => format!("{} {}", e.uuid, lost(e, (e.last_lba + 1 - e.first_lba) * view.sector)),
    };
    let others = others.iter().map(line).collect::<Vec<_>>().join("\n");
    let env = [(DISKS, nbd.dev.as_str()), (OTHERS, others.as_str())];
    let status = |c: &mut Command| c.status().map_err(|e| format!("the partitioning tool: {e}"));
    let status = match program {
        [] => runtime::partitioner(&env, status)?,
        [name, args @ ..] => status(Command::new(name).args(args).envs(env))?,
    };
    // What it wrote is written, also when it failed: the table it left says where.
    let failed = format!("the partitioning tool failed ({status}), and the partitions are as it left them");
    let wrong = if status.success() { vec![] } else { vec![failed] };
    Ok((nbd.finish()?, wrong))
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_blk::gpt::LINUX_DATA;

    #[test]
    fn only_linuxs_are_taken() {
        let e = |n: u32, kind: &str, uuid: &str| Entry {
            n,
            kind: kind.into(),
            uuid: uuid.into(),
            name: String::new(),
            first_lba: n as u64 * 2048,
            last_lba: n as u64 * 2048 + 2047,
            attrs: 0,
        };
        let was = [e(7, LINUX_DATA, "old"), e(8, APFS, "macos")];
        let mut wrong = vec![];
        let left = vec![e(1, ESP, "OLD"), e(2, ESP, "new"), e(3, LINUX_DATA, "root"), e(4, APFS, "macos")];
        let taken = [e(1, LINUX_DATA, "OLD"), e(3, LINUX_DATA, "root"), e(4, APFS, "macos")];
        assert_eq!(linuxs(&was, left, &mut wrong), taken);
        assert_eq!(wrong.len(), 2);
        assert!(wrong[0].starts_with("partition 7 keeps its type: it was to be EFI system"), "{}", wrong[0]);
        assert!(wrong[1].starts_with("a new partition was left out: its type was to be EFI system"), "{}", wrong[1]);
        assert_eq!(linuxs(&was, vec![e(1, LINUX_DATA, "macos")], &mut wrong), [e(1, APFS, "macos")]);
        assert_eq!(wrong.len(), 3);
    }
}
