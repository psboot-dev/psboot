//! What the screens are made of: the drives and images found, and their text.
use super::api::{ByHand, Installer, Target};
use super::{Layout, free};
use crate::log;
use crate::stores::part_node;
use psboot_blk::drives::Drive;
use psboot_blk::free::Room;
use psboot_blk::gpt;
use psboot_images::catalog::{self, List};
use psboot_images::oci::Platform;
use psboot_images::settings::{self, Backend, Filesystem};
use psboot_images::store as layout;

/// What the screens are made of.
#[derive(Default)]
pub(crate) struct Found {
    pub drives: Vec<Drive>,
    /// The drive psboot was loaded from and the drive of psboot's directory: no erasing install goes there.
    pub running: Vec<String>,
    /// The device psboot's directory is on.
    pub home: Vec<String>,
    pub layouts: Vec<Layout>,
    /// The catalog: None without a network, else what came.
    pub catalog: Option<Result<Vec<u8>, String>>,
    /// The partition psboot was started from, as "Update psboot…" knows it.
    pub esp: Option<String>,
    /// The partitioning tool ran: the drives' partitions may not be the ones the menu read.
    pub changed: bool,
}

/// An image to install.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Image {
    pub name: String,
    /// Its reference, as `image=` names it.
    pub image: String,
    pub tag: String,
    /// The drives that have it in an image store; none: from the network.
    pub stored: Vec<String>,
    /// A store has its runtime too, for this machine: it needs no network.
    pub offline: bool,
}

/// The images to offer: those in image stores, each stored as its own catalog says, in the stores' order; then the
/// catalog's that no store has. Ones not pushed yet are left out.
pub(crate) fn images(layouts: &[Layout], catalog: Option<&List>, list: &str) -> Vec<Image> {
    let mut out: Vec<Image> = vec![];
    for l in layouts {
        let Some(own) = l.catalog.as_deref().and_then(|c| catalog::list(c, list).ok()) else { continue };
        let here = |d: &str, r: &Layout| layout::holds_for(&r.index, d, &Platform::NATIVE) == Ok(true);
        let runtime = own.runtime_digest().is_some_and(|d| layouts.iter().any(|r| here(d, r)));
        let held = |o: &catalog::Offer| o.digest.as_deref().is_some_and(|d| layout::holds(&l.index, d) == Ok(true));
        for o in own.offered().into_iter().filter(held) {
            match out.iter_mut().find(|i| i.image == o.image) {
                Some(i) => {
                    if !i.stored.contains(&l.drive) {
                        i.stored.push(l.drive.clone());
                    }
                    i.offline |= runtime;
                }
                None => {
                    let stored = vec![l.drive.clone()];
                    out.push(Image { name: o.name, image: o.image, tag: o.tag, stored, offline: runtime })
                }
            }
        }
    }
    for o in catalog.map(List::offered).unwrap_or_default() {
        if o.digest.is_some() && !out.iter().any(|i| i.image == o.image) {
            out.push(Image { name: o.name, image: o.image, tag: o.tag, stored: vec![], offline: false });
        }
    }
    out
}

/// A drive to show: the installer's target, the drive, and why it is left out, if it is.
pub(crate) struct Shown<'a> {
    pub target: Target,
    pub drive: &'a Drive,
    pub out: Option<String>,
    /// Where the new partition goes, for an installer that installs in free space ([`Installer::room`]).
    pub room: Option<Room>,
    /// What of its partition table is repaired first ([`Installer::damaged`]).
    pub damaged: Option<String>,
    /// It can be divided by hand ([`Installer::by_hand`]), and, where that is the only way, why.
    pub by_hand: Option<ByHand>,
    pub only: Option<String>,
}

impl Shown<'_> {
    /// Leaves it to be divided by hand, where it can be, because of `why`; else leaves it out.
    pub fn refuse(&mut self, why: String) {
        match self.by_hand {
            Some(_) => self.only = Some(why),
            None => self.out = Some(why),
        }
    }
}

/// The installer's targets of `found`'s drives: not the drive psboot was started from unless the installer installs
/// there, nor one with an image store, which erasing it would lose; free space on either is as good as any. Then
/// the drives the installer says why it leaves out ([`Installer::not_target`]).
pub(crate) fn targets<'a>(found: &'a Found, i: &dyn Installer) -> Vec<Shown<'a>> {
    let stores = |d: &str| found.layouts.iter().any(|l| l.drive == d);
    let mut v = vec![];
    for t in i.targets(&found.drives) {
        let Some(drive) = found.drives.iter().find(|d| d.name == t.drive) else { continue };
        let room = i.room(drive);
        let out = if room.is_some() {
            None
        } else if found.running.contains(&t.drive) && !t.running {
            Some("psboot was started from it")
        } else if stores(&t.drive) {
            Some("it has an image store")
        } else {
            None
        };
        let (damaged, by_hand) = (i.damaged(drive), i.by_hand(drive, found.esp.as_deref()));
        let mut shown = Shown { target: t, drive, out: None, room, damaged, by_hand, only: None };
        if let Some(why) = out {
            shown.refuse(why.into());
        }
        v.push(shown);
    }
    for drive in &found.drives {
        if !v.iter().any(|s| s.drive.name == drive.name)
            && let Some(why) = i.not_target(drive)
        {
            let target = Target { drive: drive.name.clone(), ..Target::default() };
            let (damaged, by_hand) = (i.damaged(drive), i.by_hand(drive, found.esp.as_deref()));
            let mut shown = Shown { target, drive, out: None, room: None, damaged, by_hand, only: None };
            shown.refuse(why);
            v.push(shown);
        }
    }
    v
}

/// What "Install" does to a drive, as the installer's targets have it.
pub(super) fn install_note(shown: &[Shown]) -> &'static str {
    let usable = || shown.iter().filter(|t| t.out.is_none() && t.only.is_none());
    match (usable().any(|t| t.room.is_some()), usable().any(|t| t.room.is_none())) {
        (true, false) => "In a drive's free space: nothing on it is erased",
        (false, true) => "On a drive this erases",
        _ => "On a drive of this machine",
    }
}

/// "32 GB", "2.0 TB": as drives are sold.
pub(crate) fn size(bytes: u64) -> String {
    const G: u64 = 1_000_000_000;
    match bytes {
        b if b >= 1000 * G => format!("{:.1} TB", b as f64 / (1000 * G) as f64),
        b if b >= G => format!("{} GB", (b + G / 2) / G),
        b => format!("{} MB", (b + 500_000) / 1_000_000),
    }
}

/// What is on a drive: "blank", or its partitions by label, name or file system.
pub(crate) fn contents(d: &Drive) -> String {
    if d.parts.is_empty() {
        return match (d.fs.is_empty(), d.label.is_empty()) {
            (true, _) if d.table.name().is_empty() => "blank".into(),
            (true, _) => "no partitions".into(),
            (false, true) => d.fs.clone(),
            (false, false) => d.label.clone(),
        };
    }
    d.parts.iter().map(part_name).collect::<Vec<_>>().join(", ")
}

/// A partition by its label, name or file system.
fn part_name(p: &psboot_blk::drives::Partition) -> String {
    [&p.label, &p.name, &p.fs]
        .into_iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| format!("partition {}", p.n))
}

/// A drive's name in the screens: its model, else the kernel's name.
pub(crate) fn model(d: &Drive) -> String {
    if d.model.is_empty() { d.name.clone() } else { format!("{} ({})", d.model, d.name) }
}

/// The line under a drive: what the platform calls it, its size, what is on it.
pub(crate) fn about(s: &Shown) -> String {
    let what = match (s.target.what.as_str(), s.drive.usb) {
        ("", true) => "USB",
        ("", false) => "Drive",
        (w, _) => w,
    };
    let line = match &s.room {
        None => format!("{what}, {}: {}", size(s.drive.size), contents(s.drive)),
        Some(r) => format!(
            "{what}, {}: {} free {}",
            size(s.drive.size),
            size(r.bytes(s.drive.sector)),
            free::place(s.drive, r)
        ),
    };
    if let Some(why) = &s.only {
        return format!("{line}. By hand only: {why}");
    }
    match (&s.out, &s.damaged) {
        (Some(why), _) => format!("{line}. Not this one: {why}"),
        (None, Some(_)) => format!("{line}. Its partition table is repaired first"),
        (None, None) => line,
    }
}

/// The settings the installer is started with.
pub(crate) fn settings_text(
    image: &Image,
    t: &Target,
    fs: &Filesystem,
    backend: Backend,
    runtime: Option<&str>,
) -> Result<String, String> {
    let mut text = String::new();
    for (k, v) in
        [(settings::IMAGE, image.image.as_str()), (settings::FILESYSTEM, fs.name), (settings::BACKEND, backend.name())]
            .into_iter()
            .chain(runtime.map(|r| (settings::RUNTIME, r)))
    {
        settings::check(k, v)?;
        text.push_str(&format!("{k}={v}\n"));
    }
    for l in t.settings.lines().filter(|l| !l.trim().is_empty()) {
        let (k, v) = l.split_once('=').ok_or_else(|| format!("the installer's target line {l}: no key=value"))?;
        settings::check(k, v)?;
        text.push_str(&format!("{l}\n"));
    }
    Ok(text)
}

/// The catalog's list of `found`, when it came and can be read.
pub(crate) fn list(found: &Found, name: &str) -> Option<List> {
    match &found.catalog {
        Some(Ok(b)) => catalog::list(b, name).map_err(|e| log!("install: the catalog: {e}")).ok(),
        Some(Err(e)) => {
            log!("install: no catalog: {e}");
            None
        }
        None => None,
    }
}

/// A partition an image is saved on: its drive, its device, what it is called, its file system, its size, and why
/// it is left out, if it is.
pub(crate) struct Part<'a> {
    pub drive: &'a Drive,
    pub dev: String,
    pub name: String,
    pub fs: &'static str,
    pub size: u64,
    pub out: Option<&'static str>,
}

/// The FAT and exFAT partitions, or whole disks' file systems, of the drives the installer stores on; not EFI system
/// partitions, and not ext4, which may be a system's root and may have links out of psboot/images/. Not the one psboot
/// was started from: a data partition beside it is as good as another drive's.
pub(crate) fn store_parts<'a>(found: &'a Found, i: &dyn Installer) -> Vec<Part<'a>> {
    let fs = |kind: &str| match kind {
        "vfat" => Some("FAT"),
        "exfat" => Some("exFAT"),
        _ => None,
    };
    let esp = |kind: &str| kind.eq_ignore_ascii_case(gpt::ESP) || kind.eq_ignore_ascii_case("ef");
    let on = i.store_drives(&found.drives);
    let mut v = vec![];
    for d in found.drives.iter().filter(|d| on.contains(&d.name)) {
        let mut add = |dev: String, name: String, kind: &str, size| {
            if let Some(fs) = fs(kind) {
                let out = found.home.contains(&dev).then_some("psboot was started from it");
                v.push(Part { drive: d, dev, name, fs, size, out });
            }
        };
        if d.parts.is_empty() {
            let name = if d.label.is_empty() { d.fs.clone() } else { d.label.clone() };
            add(format!("/dev/{}", d.name), name, &d.fs, d.size);
        }
        for p in d.parts.iter().filter(|p| !esp(&p.kind)) {
            add(part_node(&d.name, p.n), part_name(p), &p.fs, p.size);
        }
    }
    v
}

/// "STORE on SanDisk 3.2Gen1 (sdb)".
pub(crate) fn part_title(p: &Part) -> String {
    format!("{} on {}", p.name, model(p.drive))
}

/// The line under it: its file system, its size, its store, and why it is left out.
pub(super) fn part_about(found: &Found, p: &Part) -> String {
    let store = if found.layouts.iter().any(|l| l.dev == p.dev) { "; it has an image store" } else { "" };
    let line = format!("{}, {}{store}", p.fs, size(p.size));
    match p.out {
        Some(why) => format!("{line}. Not this one: {why}"),
        None => line,
    }
}
