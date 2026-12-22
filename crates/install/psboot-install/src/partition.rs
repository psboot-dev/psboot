//! `partition DRIVE`: a partitioning tool, the catalog's or another, run on the parts of a drive a person may change,
//! each a disk of its own ([`crate::nbd`]): no other partition is on them. What it formats is written at once, as on any disk; the
//! partitions it made are put in the drive's table once it ends.
use crate::blkpg::{self, kernel_parts, kernel_take};
use crate::free::{guid, lbas, open_rw, part_name, sector_of, whole_disk};
use crate::nbd::{Nbd, Shown};
use crate::root::Root;
use crate::{Res, log, runtime, warn};
use psboot_blk::free::Slots;
use psboot_blk::gpt::{self, Entry, Layout};
use psboot_blk::view::{View, merged, views};
use std::fs::File;
use std::path::Path;
use std::process::Command;

/// The tool's environment: its disks' nodes, a space between.
const DISKS: &str = "PSBOOT_DISKS";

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

/// `partition DRIVE [-- PROGRAM ARGS...]`: `program`, or the catalog's partitioner where it is empty, run on the
/// views of `drive`, then the table they leave written. The kernel has none of the partitions shown meanwhile:
/// refused, nothing written, while one is in use, and nothing it had cached of one is read once the tool wrote there.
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
    let views = views(sector, (layout.first_usable, layout.last_usable), &was, slots).map_err(named)?;
    if views.is_empty() {
        return Err(format!("{disk} has no free space and no Linux partition to change"));
    }
    let shown: Vec<Entry> = was.iter().filter(|e| views.iter().any(|v| v.holds(e))).cloned().collect();
    kernel_take(disk, sector, &lbas(&shown))?;
    let r = on_views(&f, &views, &was, program).and_then(|tables| {
        let now = merged(&was, &views.iter().copied().zip(tables).collect::<Vec<_>>(), layout.entries, slots)?;
        if now == was {
            log(&format!("{disk}: its partitions are as they were"));
            return Ok(());
        }
        let kept = lbas(&now);
        let out: Vec<_> = lbas(&was).into_iter().filter(|p| !kept.contains(p)).collect();
        kernel_take(disk, sector, &out)?;
        d.write(&f, sector, &was, &now)?;
        log(&format!("{disk}: its partition table is changed"));
        Ok(())
    });
    // Whichever table the drive has now.
    let told = d.read(&f, sector).and_then(|(_, now)| kernel_parts(disk, sector, &lbas(&now)));
    match (r, told) {
        (r, Ok(())) => r.map_err(named),
        (Ok(()), Err(e)) => Err(format!("{disk}: {e}; a restart reads it")),
        (Err(r), Err(e)) => Err(format!("{disk}: {r}; {e}; a restart reads it")),
    }
}

/// `program` run on `views` of the drive `f`, which has `was`: the entries it left in each.
fn on_views(f: &File, views: &[View], was: &[Entry], program: &[&str]) -> Res<Vec<Vec<Entry>>> {
    let nbd = |v: &View| Nbd::new(Shown::new(f.try_clone().map_err(|e| e.to_string())?, *v, was, &guid()?)?);
    let nbds = views.iter().map(nbd).collect::<Res<Vec<_>>>()?;
    let disks = nbds.iter().map(|n| n.dev.as_str()).collect::<Vec<_>>().join(" ");
    log(&format!("the free space and the Linux partitions are {disks}"));
    let env = [(DISKS, disks.as_str())];
    let status = |c: &mut Command| c.status().map_err(|e| format!("the partitioning tool: {e}"));
    let status = match program {
        [] => runtime::partitioner(&env, status)?,
        [name, args @ ..] => status(Command::new(name).args(args).envs(env))?,
    };
    // What it wrote is written: the table it left says where.
    if !status.success() {
        warn(&format!("the partitioning tool: {status}"));
    }
    nbds.iter().map(Nbd::finish).collect()
}
