//! What the screens are made of: the drives and images found, and their text.
use super::api::{ByHand, Installer, Target};
use super::{Layout, free};
use crate::stores::part_node;
use crate::ui;
use psboot_blk::drives::Drive;
use psboot_blk::free::{APFS, Room};
use psboot_blk::gpt;
use psboot_images::known::Known;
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
    /// The partition psboot was started from.
    pub esp: Option<String>,
    /// The partitioning tool ran: the drives' partitions may not be the ones the menu read.
    pub changed: bool,
}

/// An image to install.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Image {
    pub name: String,
    /// Its system and its desktop, as [`Known`] has them.
    pub system: String,
    pub desktop: String,
    /// Its reference, as `image=` names it.
    pub image: String,
    /// The drives that have it in an image store; none: from the network.
    pub stored: Vec<String>,
    /// A store has a runtime too, for this machine: it needs no network.
    pub offline: bool,
}

impl Image {
    /// The image of a reference, as `known` calls it.
    pub fn of(known: &[Known], image: &str) -> Image {
        let k = known.iter().find(|k| k.image == image).cloned().unwrap_or_else(|| Known::new(image, ""));
        Image { name: k.name, system: k.system, desktop: k.desktop, image: k.image, stored: vec![], offline: false }
    }
}

/// `images` by their system, each where its first is.
pub(super) fn systems(images: &[Image]) -> Vec<(&str, Vec<&Image>)> {
    let mut out: Vec<(&str, Vec<&Image>)> = vec![];
    for m in images {
        match out.iter_mut().find(|s| s.0 == m.system) {
            Some(s) => s.1.push(m),
            None => out.push((&m.system, vec![m])),
        }
    }
    out
}

/// The id a theme's icons know a system by, and the colour of its tile; a system of [`psboot_images::known`]'s list
/// that is not here has the default disc.
pub(super) fn tile(system: &str) -> (&'static str, u32) {
    match system.split(' ').next().unwrap_or_default() {
        "Bazzite" => ("bazzite", 0x7b3fe4),
        "Aurora" => ("aurora", 0x2f7de1),
        "Bluefin" => ("bluefin", 0x2457d0),
        "Fedora" => ("fedora", 0x3c6eb4),
        "CentOS" => ("centos", 0x7a3a92),
        "AlmaLinux" => ("almalinux", 0x0f4266),
        _ => ("", ui::accent::SYSTEM),
    }
}

/// The images to offer: those in image stores, in the stores' order, then those of `known` that no store has.
pub(crate) fn images(layouts: &[Layout], known: &[Known]) -> Vec<Image> {
    let offline = layouts.iter().any(|l| layout::runtime_for(&l.name, &l.index, &Platform::NATIVE));
    let mut out: Vec<Image> = vec![];
    for l in layouts {
        for (image, _) in l.images() {
            match out.iter_mut().find(|i| i.image == image) {
                Some(i) if i.stored.contains(&l.drive) => {}
                Some(i) => i.stored.push(l.drive.clone()),
                None => out.push(Image { stored: vec![l.drive.clone()], offline, ..Image::of(known, &image) }),
            }
        }
    }
    for k in known {
        if !out.iter().any(|i| i.image == k.image) {
            out.push(Image::of(known, &k.image));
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
    let shown = |target: Target, drive: &'a Drive, room, out: Option<String>| {
        let (damaged, by_hand) = (i.damaged(drive), i.by_hand(drive, found.esp.as_deref()));
        let mut shown = Shown { target, drive, out: None, room, damaged, by_hand, only: None };
        if let Some(why) = out {
            shown.refuse(why);
        }
        shown
    };
    let mut v: Vec<Shown> = vec![];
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
        v.push(shown(t, drive, room, out.map(String::from)));
    }
    for drive in &found.drives {
        if !v.iter().any(|s| s.drive.name == drive.name)
            && let Some(why) = i.not_target(drive)
        {
            let target = Target { drive: drive.name.clone(), ..Target::default() };
            v.push(shown(target, drive, None, Some(why)));
        }
    }
    v
}

/// What becomes of a drive, for [`bar`].
pub(super) enum Change {
    None,
    All,
    /// A new partition of that many bytes.
    New(Room, u64),
    /// That partition is erased.
    Part(u32),
}

/// The partitions of `d` and the space between them as `change` leaves them, what it makes called `name`. The small
/// ones have no name, and the smallest gaps are left out.
pub(super) fn bar(d: &Drive, name: &str, change: &Change) -> Vec<ui::Part> {
    let part = |name: &str, bytes: u64, kind| {
        let named = bytes >= d.size / 20 || kind == ui::PartKind::New;
        ui::Part { name: if named { format!("{name} {}", size(bytes)) } else { String::new() }, size: bytes, kind }
    };
    let (kept, new, free) = (ui::PartKind::Kept, ui::PartKind::New, ui::PartKind::Free);
    if matches!(change, Change::All) {
        return vec![part(name, d.size, new)];
    }
    if d.parts.is_empty() {
        let blank = d.fs.is_empty();
        return vec![part(&if blank { "Free".into() } else { contents(d) }, d.size, if blank { free } else { kept })];
    }
    let mut v = vec![];
    let gap = |v: &mut Vec<ui::Part>, from: u64, to: u64| {
        let mut left = to.saturating_sub(from);
        if let Change::New(r, bytes) = change
            && (from..to).contains(&(r.first * d.sector))
        {
            let bytes = (*bytes).min(left);
            v.push(part(name, bytes, new));
            left -= bytes;
        }
        if left > d.size / 100 {
            v.push(part("Free", left, free));
        }
    };
    let mut parts: Vec<_> = d.parts.iter().collect();
    parts.sort_by_key(|p| p.start);
    let mut end = d.usable.0;
    for p in parts {
        gap(&mut v, end, p.start);
        v.push(match change {
            Change::Part(n) if *n == p.n => part(name, p.size, new),
            _ => part(&shown_name(p), p.size, kept),
        });
        end = end.max(p.start + p.size);
    }
    gap(&mut v, end, if d.usable.1 == 0 { d.size } else { d.usable.1 });
    v
}

/// What a partition is called in a [`bar`]: Windows gives every one of its the same GPT name.
fn shown_name(p: &psboot_blk::drives::Partition) -> String {
    match p.kind.eq_ignore_ascii_case(APFS) {
        true => "macOS".into(),
        false if p.label.is_empty() && p.name.starts_with("Basic data") && !p.fs.is_empty() => p.fs.clone(),
        false => part_name(p),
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

/// What the platform calls a drive, else what it is.
pub(super) fn what<'a>(d: &Drive, target: &'a Target) -> &'a str {
    match target.what.as_str() {
        "" if d.usb => "USB drive",
        "" => "Drive",
        w => w,
    }
}

/// The line under a drive: what it is called, its size, what is on it.
pub(crate) fn about(s: &Shown) -> String {
    let what = what(s.drive, &s.target);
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
pub(crate) fn settings_text(image: &Image, t: &Target, fs: &Filesystem, backend: Backend) -> Result<String, String> {
    let mut text = String::new();
    for (k, v) in
        [(settings::IMAGE, image.image.as_str()), (settings::FILESYSTEM, fs.name), (settings::BACKEND, backend.name())]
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
