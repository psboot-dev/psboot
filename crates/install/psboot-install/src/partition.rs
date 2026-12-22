//! `partition DRIVE`: a partitioning tool, the catalog's or another, run on the parts of a drive a person may change, each a disk of
//! its own ([`crate::nbd`]): no other partition is on them. What it formats is written at once, as on any disk; the
//! partitions it made are put in the drive's table once it ends.
use crate::blkpg::{self, kernel_parts, kernel_take};
use crate::free::{guid, lbas, open_rw, sector_of, whole_disk};
use crate::nbd::{Nbd, Shown};
use crate::{Res, log, runtime, warn};
use psboot_blk::free::Slots;
use psboot_blk::gpt::{self, Entry, Layout};
use psboot_blk::view::{View, merged, views};
use std::fs::File;
use std::process::Command;

/// The tool's environment: its disks' nodes, a space between.
const DISKS: &str = "PSBOOT_DISKS";

/// A drive's table, and how it is read and written.
pub struct Table<'a> {
    pub disk: &'a str,
    pub layout: Layout,
    /// The used entries the drive has now.
    pub read: &'a dyn Fn(&File) -> Res<Vec<Entry>>,
    /// Those on the drive changed from the first to the second.
    pub write: &'a Write<'a>,
}

type Write<'a> = dyn Fn(&File, &[Entry], &[Entry]) -> Res + 'a;

/// `partition DRIVE [-- PROGRAM ARGS...]`, on a drive whose GPT is where UEFI has it.
pub fn command(drive: &str, program: &[&str]) -> Res {
    let disk = &whole_disk(drive)?;
    let sector = sector_of(disk);
    let f = File::open(disk).map_err(|e| format!("{disk}: {e}"))?;
    let (layout, _) = gpt::both(&f, sector).map_err(|e| format!("{disk}: {e}; not changing it"))?;
    drop(f);
    let read = |f: &File| gpt::both(f, sector).map(|(_, now)| now);
    let write = |f: &File, was: &[Entry], now: &[Entry]| gpt::replace(f, sector, was, now).map_err(|e| e.to_string());
    run(&Table { disk, layout, read: &read, write: &write }, program)
}

/// `program`, or the catalog's partitioner where it is empty, run on the drive's views, then the table they leave written. The kernel has none of the partitions
/// shown meanwhile: refused, nothing written, while one is in use, and nothing it had cached of one is read once
/// the tool wrote there.
pub fn run(t: &Table, program: &[&str]) -> Res {
    let (disk, sector) = (t.disk, t.layout.sector);
    let named = |e: String| format!("{disk}: {e}");
    let _lock = blkpg::lock(disk)?;
    let f = open_rw(disk)?;
    let was = (t.read)(&f).map_err(|e| format!("{disk}: {e}; not changing it"))?;
    let slots = Slots::of(&was);
    let views = views(sector, (t.layout.first_usable, t.layout.last_usable), &was, slots).map_err(named)?;
    if views.is_empty() {
        return Err(format!("{disk} has no free space and no Linux partition to change"));
    }
    let shown: Vec<Entry> = was.iter().filter(|e| views.iter().any(|v| v.holds(e))).cloned().collect();
    kernel_take(disk, sector, &lbas(&shown))?;
    let r = on_views(&f, &views, &was, program).and_then(|tables| {
        let now = merged(&was, &views.iter().copied().zip(tables).collect::<Vec<_>>(), t.layout.entries, slots)?;
        if now == was {
            log(&format!("{disk}: its partitions are as they were"));
            return Ok(());
        }
        let kept = lbas(&now);
        let out: Vec<_> = lbas(&was).into_iter().filter(|p| !kept.contains(p)).collect();
        kernel_take(disk, sector, &out)?;
        (t.write)(&f, &was, &now)?;
        log(&format!("{disk}: its partition table is changed"));
        Ok(())
    });
    // Whichever table the drive has now.
    let told = (t.read)(&f).and_then(|now| kernel_parts(disk, sector, &lbas(&now)));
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
