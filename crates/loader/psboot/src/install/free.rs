//! psboot's own installer, psboot-install, where a platform's build put it in psboot's initramfs with its config
//! (psboot_images::installer): the image in a new partition in a drive's free space, sized here, nothing on another
//! partition changed but, on a Mac's disk, the number of those after it, composefs's boot files on psboot's ESP
//! beside psboot's. What deletes such a partition again is [`super::remove`].
use super::{ByHand, Drive, Installer, Line, Room, Screens, Target, line, size};
use crate::log;
use crate::stores::{part_node, with_store};
use psboot_blk::drives::{Partition, Table};
use psboot_blk::free::{self as room, MARK};
use psboot_blk::gpt::{self, Damaged, Entry};
use psboot_blk::view;
use psboot_images::installer::{self, CANCEL, COMMAND, CONF, FREE, PART, Words};
use psboot_images::known::{self, Known};
use psboot_images::registry::Reference;
use psboot_images::settings::{self, Backend, Filesystem, SharedEsp, get};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

/// The least free space offered: room for an image's deployment and an update's beside it.
pub(crate) const MIN: u64 = 16 << 30;
/// GB offered besides all and half of the free space, where they fit: decimal, as drives are sold.
const SIZES: [u64; 6] = [30, 60, 120, 250, 500, 1000];
/// The settings an install follows.
const SETTINGS: &str = "/run/psboot-install.conf";

/// How a drive is divided: by the installer, in free space with that many GiB, or by hand.
pub(crate) enum How {
    Auto(Option<u64>),
    ByHand,
}

pub(crate) struct Free {
    /// Its config's images; none: psboot's own list.
    pub images: Vec<Known>,
    /// Its config's update= ([`psboot_images::installer::update`]): where psboot-install update reads psboot's files.
    pub update: Option<&'static str>,
}

fn command() -> PathBuf {
    Path::new("/").join(COMMAND)
}

/// psboot-install with its config, where the initramfs has both.
pub(crate) fn installer() -> Option<&'static dyn Installer> {
    static FOUND: OnceLock<Option<Free>> = OnceLock::new();
    let found = FOUND.get_or_init(|| {
        let conf = fs::read_to_string(Path::new("/").join(CONF)).ok().filter(|_| command().exists())?;
        let update = installer::update(&conf).map_err(|e| log!("install: {CONF}: {e}")).ok().flatten();
        for why in unread(&conf) {
            log!("install: {CONF}: {why}");
        }
        let leak = |s: &str| -> &'static str { Box::leak(s.into()) };
        Some(Free { images: known::read(&conf), update: update.map(leak) })
    });
    found.as_ref().map(|f| f as &dyn Installer)
}

/// The image= lines of `conf` that [`known::read`] leaves out, each with why.
pub(crate) fn unread(conf: &str) -> Vec<String> {
    let why = |v: &str| Reference::parse(v.split(' ').next()?).err();
    settings::all(conf, settings::IMAGE).filter_map(why).map(|e| format!("{}={e}", settings::IMAGE)).collect()
}

/// The partitions of `d` as its GPT has them.
fn entries(d: &Drive) -> Vec<Entry> {
    let s = d.sector.max(1);
    let entry = |p: &Partition| Entry {
        n: p.n,
        kind: p.kind.clone(),
        uuid: p.uuid.clone(),
        name: p.name.clone(),
        first_lba: p.start / s,
        last_lba: ((p.start + p.size) / s).saturating_sub(1),
        attrs: 0,
    };
    d.parts.iter().map(entry).collect()
}

/// Where a new partition goes on `d`, as psboot_blk::free finds it in the table psboot read (the primary copy, else
/// the backup), with as many slots as it has; psboot-install checks both copies itself when it starts.
pub(crate) fn room_on(d: &Drive) -> Result<Room, String> {
    if d.table != Table::Gpt {
        return Err("no GPT".into());
    }
    let all = entries(d);
    room::room(d.sector.max(1), usable(d), d.slots, &all, room::Slots::of(&all))
}

/// The first and last LBA of `d` that partitions may use.
fn usable(d: &Drive) -> (u64, u64) {
    let s = d.sector.max(1);
    (d.usable.0 / s, (d.usable.1 / s).saturating_sub(1))
}

/// The Linux partitions of `d` that psboot-install shows a partitioning tool, on a drive with any or with free space
/// for one.
pub(crate) fn by_hand(d: &Drive, esp: Option<&str>) -> Option<ByHand> {
    if d.table != Table::Gpt {
        return None;
    }
    let open = view::changeable(d.sector.max(1), usable(d), &entries(d))?;
    let parts = d.parts.iter().filter(|p| open.iter().any(|e| e.n == p.n)).cloned().collect();
    Some(ByHand { settings: drive_settings(PART, d), parts, esp: esp.map(String::from), ..ByHand::default() })
}

/// The settings' lines for `target` on `d`.
fn drive_settings(target: &str, d: &Drive) -> String {
    let (t, drive, bytes) = (settings::TARGET, settings::DRIVE, settings::DRIVE_SIZE);
    format!("{t}={target}\n{drive}={}\n{bytes}={}\n", d.name, d.size)
}

/// Which copy of `d`'s GPT a write that was cut short left damaged, where the other is whole and psboot-install's
/// repair writes it again from that one (psboot_blk::gpt::damaged).
pub(crate) fn damaged_on(d: &Drive) -> Option<String> {
    if d.table != Table::Gpt {
        return None;
    }
    let f = fs::File::open(format!("/dev/{}", d.name)).ok()?;
    let (bad, whole) = match gpt::damaged(&f, d.sector.max(1))? {
        Damaged::Primary => ("start", "end"),
        Damaged::Backup => ("end", "start"),
    };
    Some(format!("The copy of its partition table at the drive's {bad} is damaged, the one at its {whole} is whole"))
}

/// Where `r` is on `d`, in words: "between partition 4 (EFI system) and partition 5 (Apple recovery)".
pub(crate) fn place(d: &Drive, r: &Room) -> String {
    room::place(r, &entries(d))
}

/// What a partition put in slot `n` of `d` (`up`), or taking partition `n` out, does to the numbers of the others,
/// as a sentence: "Partition 5 (Apple recovery) becomes partition 6. "; empty when nothing.
pub(crate) fn renumbered(d: &Drive, n: u32, up: bool) -> String {
    let all = entries(d);
    let Some(r) = room::renumbered(&room::moved(&all, n, up, room::Slots::of(&all)), up) else { return String::new() };
    let mut c = r.chars();
    c.next().map_or(String::new(), |f| format!("{}{}. ", f.to_uppercase(), c.as_str()))
}

/// Why `d` is no target: it has no GPT, which psboot-install adds a partition to and does not make, or its GPT has
/// no room for a partition of [`MIN`].
pub(crate) fn not_target(d: &Drive) -> Option<String> {
    let adds = "the installer adds a partition to a GPT and makes none";
    match (d.table, room_on(d)) {
        (Table::Gpt, Ok(r)) if r.bytes(d.sector) >= MIN => None,
        (Table::Gpt, Ok(r)) => Some(format!(
            "{} free where a partition can go, and one takes {} at least",
            size(r.bytes(d.sector)),
            size(MIN)
        )),
        (Table::Gpt, Err(e)) => Some(e),
        (Table::Mbr, _) => Some(format!("its partition table is an MBR: {adds}")),
        (Table::DamagedGpt, _) => Some("its GPT is damaged: neither copy passes its checks".into()),
        (Table::None, _) => Some(format!("it has no partition table: {adds}")),
    }
}

/// The drives with [`MIN`] free or more, where it can be used.
pub(crate) fn targets(drives: &[Drive]) -> Vec<Target> {
    let target = |d: &Drive| {
        if not_target(d).is_some() {
            return None;
        }
        let what = if d.usb { "USB drive" } else { "Drive" };
        Some(Target { drive: d.name.clone(), what: what.into(), settings: drive_settings(FREE, d), running: true })
    };
    drives.iter().filter_map(target).collect()
}

/// (title, line under it, GiB: None for all) of the sizes offered for `free` bytes: all of it, half of it, and
/// [`SIZES`] from [`MIN`] up to less than it.
pub(crate) fn sizes(free: u64) -> Vec<(String, String, Option<u64>)> {
    let mut v = vec![("All of it".to_string(), size(free), None)];
    let half = (free / 2) >> 30;
    if half << 30 >= MIN {
        v.push(("Half of it".into(), size(half << 30), Some(half)));
    }
    let gib = |gb: u64| (gb * 1_000_000_000).div_ceil(1 << 30);
    for g in SIZES.map(gib).into_iter().filter(|&g| g << 30 >= MIN && g << 30 < free && g != half) {
        v.push((size(g << 30), String::new(), Some(g)));
    }
    v
}

/// The new partition's size of `free` bytes, in GiB, None for all of it, or, where the drive can be divided
/// `by_hand`, that; None: Esc.
pub(crate) fn how_much(s: &mut dyn Screens, free: u64, by_hand: bool) -> Option<How> {
    let choices = sizes(free);
    let mut lines: Vec<Line> = choices.iter().map(|(t, sub, _)| line(t, "", "disk").value(sub)).collect();
    lines.extend(by_hand.then(super::hand::item));
    let n = s.choose("Size of the new partition", &lines, 0)?;
    Some(choices.get(n).map_or(How::ByHand, |c| How::Auto(c.2)))
}

/// `s` in `max` bytes: whole, else up to the last - or _ that leaves it so ("almalinux-base" in 12 is "almalinux"),
/// else cut.
fn fit(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let words = s[..=max].rfind(['-', '_']).map(|at| s[..at].trim_end_matches(['-', '_']));
    words.filter(|w| !w.is_empty()).unwrap_or(&s[..max])
}

/// The root's label for `image`, a reference: its repository's last part, its letters, digits, - and _, 12 at most
/// (as XFS takes) in whole words where it has them, "linux" for none; with -2, -3... while a partition on a drive here
/// has it.
pub(crate) fn label(image: &str, drives: &[Drive]) -> String {
    let repository = Reference::parse(image).map(|r| r.repository).unwrap_or_default();
    let name = repository.rsplit('/').next().unwrap_or_default();
    let ok = |c: &char| c.is_ascii_alphanumeric() || "-_".contains(*c);
    let all: String = name.chars().map(|c| c.to_ascii_lowercase()).filter(ok).collect();
    let base = fit(&all, 12).to_string();
    let base = if base.is_empty() { "linux".to_string() } else { base };
    let taken = |l: &str| drives.iter().flat_map(|d| &d.parts).any(|p| p.label == l || p.name == format!("{MARK}{l}"));
    let nth = |n: usize| match n {
        1 => base.clone(),
        n => format!("{}-{n}", fit(&base, 12 - 1 - n.to_string().len())),
    };
    (1..).map(nth).find(|l| !taken(l)).unwrap_or(base.clone())
}

/// `text`, the settings, with the root's `label`, the partition's GiB (None: all of the free space) and, for
/// composefs, `esp`, psboot's ESP.
pub(crate) fn settings(text: String, label: &str, gib: Option<u64>, esp: Option<&str>) -> Result<String, String> {
    settings::check(settings::LABEL, label)?;
    let mut text = text + &format!("{}={label}\n", settings::LABEL);
    if let Some(g) = gib {
        text += &format!("{}={g}\n", settings::SIZE_GIB);
    }
    if let Some(e) = esp {
        settings::check(settings::ESP, e)?;
        text += &format!("{}={e}\n", settings::ESP);
    }
    Ok(text)
}

/// What `esp`, the partition psboot was started from, is to a composefs root in free space on `d`
/// ([`SharedEsp`]): its type and file system as `d` lists them, and, where they are an ESP's of FAT, what `read`
/// finds on it (where it is mounted, entries, loader.conf, room).
pub(crate) fn shared_esp(
    d: &Drive,
    esp: Option<&str>,
    read: &dyn Fn(&str) -> Result<SharedEsp, String>,
) -> Result<SharedEsp, String> {
    let esp = esp.ok_or("psboot does not know the partition it was started from")?;
    let Some(p) = d.parts.iter().find(|p| part_node(&d.name, p.n) == esp) else {
        return Ok(SharedEsp { same_drive: false, ..SharedEsp::default() });
    };
    // GPT's type alone: a root goes into free space only on a GPT drive.
    let (is_esp, fat) = (p.kind.eq_ignore_ascii_case(psboot_blk::gpt::ESP), p.fs == "vfat");
    match is_esp && fat {
        true => read(esp),
        false => Ok(SharedEsp { esp: is_esp, fat, ..SharedEsp::default() }),
    }
}

/// The backends for a root in free space on `d`. A backend that keeps its boot files on an ESP
/// ([`Backend::uses_esp`]) has why `esp`, psboot's ESP, cannot take them, when it cannot.
pub(crate) fn backends_on(
    d: &Drive,
    esp: Option<&str>,
    read: &dyn Fn(&str) -> Result<SharedEsp, String>,
) -> Vec<(Backend, Option<String>)> {
    let mut shared = None;
    let mut why = |b: Backend| {
        let s = b.uses_esp().then(|| shared.get_or_insert_with(|| shared_esp(d, esp, read).and_then(|s| s.refused())));
        s.and_then(|s| s.clone().err())
    };
    Backend::ALL.map(|b| (b, why(b))).to_vec()
}

/// What is on the ESP `esp`, read-only: where it is mounted, and, where nowhere, its entries, loader.conf and room.
fn read_esp(esp: &str) -> Result<SharedEsp, String> {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    if let Some(at) = mounts.lines().find_map(|l| l.strip_prefix(esp)?.strip_prefix(' ')?.split(' ').next()) {
        return Ok(SharedEsp { mounted: Some(at.into()), ..SharedEsp::default() });
    }
    with_store(esp, |top| {
        let conf = |e: fs::DirEntry| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("conf"));
        let entries = fs::read_dir(top.join("loader/entries")).into_iter().flatten().flatten().any(conf)
            || top.join("loader/entries.staged").exists();
        SharedEsp {
            entries,
            loader_conf: top.join("loader/loader.conf").exists(),
            free: free_bytes(top),
            ..SharedEsp::default()
        }
    })
}

fn free_bytes(top: &Path) -> u64 {
    let Ok(c) = std::ffi::CString::new(top.as_os_str().as_encoded_bytes()) else { return 0 };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    match unsafe { libc::statvfs(c.as_ptr(), &mut s) } {
        0 => s.f_bavail as u64 * s.f_frsize as u64,
        _ => 0,
    }
}

/// Readable by root only.
fn write_private(path: &str, text: &str) -> Result<(), String> {
    let _ = fs::remove_file(path);
    let f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path);
    f.and_then(|mut f| f.write_all(text.as_bytes())).map_err(|e| format!("{path}: {e}"))
}

fn spawn(args: &[&str]) -> Result<Child, String> {
    let mut c = Command::new(command());
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c.spawn().map_err(|e| format!("{}: {e}", command().display()))
}

impl Installer for Free {
    fn words(&self) -> Words {
        Words::OWN
    }

    fn images(&self) -> Vec<Known> {
        if self.images.is_empty() { known::builtin() } else { self.images.clone() }
    }

    fn targets(&self, drives: &[Drive]) -> Vec<Target> {
        targets(drives)
    }

    fn not_target(&self, drive: &Drive) -> Option<String> {
        not_target(drive)
    }

    fn room(&self, drive: &Drive) -> Option<Room> {
        room_on(drive).ok()
    }

    fn by_hand(&self, drive: &Drive, esp: Option<&str>) -> Option<ByHand> {
        by_hand(drive, esp)
    }

    fn partitioner(&self) -> Result<Child, String> {
        spawn(&["partitioner"])
    }

    fn clock(&self) -> Option<Result<Child, String>> {
        Some(spawn(&["clock"]))
    }

    fn partition(&self, drive: &str, _erase: bool) -> Result<Child, String> {
        spawn(&["partition", drive])
    }

    /// Every backend. A backend that keeps its boot files on an ESP is offered where psboot-install can put them on
    /// psboot's ESP ([`backends_on`]).
    fn backends(&self, _fs: &Filesystem, drive: &Drive, esp: Option<&str>) -> Vec<(Backend, Option<String>)> {
        backends_on(drive, esp, &read_esp)
    }

    fn start(&self, conf: &str, net: Option<&str>) -> Result<Child, String> {
        let label = get(conf, settings::LABEL).ok_or("no label= in the settings")?;
        write_private(SETTINGS, conf)?;
        let root = format!("LABEL={label}");
        let mut args = vec!["auto", &root, "--settings", SETTINGS];
        if let Some(n) = net {
            args.extend(["--net", n]);
        }
        spawn(&args)
    }

    /// `auto`, `store` and `update` stop at their next safe point.
    fn cancel(&self) {
        let _ = fs::write(CANCEL, "");
    }

    fn stores(&self) -> bool {
        true
    }

    fn store(&self, image: &str, dev: &str, live: bool) -> Result<Child, String> {
        let mut args = vec!["store", "--to", dev];
        if live {
            args.push("--live");
        }
        spawn(&[&args[..], &["--", image]].concat())
    }

    fn removes(&self) -> bool {
        true
    }

    fn remove(&self, drive: &str, n: u32, name: &str, esp: Option<&str>) -> Result<Child, String> {
        let n = n.to_string();
        let mut args = vec!["remove", drive, &n, "--name", name, "-y"];
        if let Some(e) = esp {
            args.extend(["--esp", e]);
        }
        spawn(&args)
    }

    fn damaged(&self, drive: &Drive) -> Option<String> {
        damaged_on(drive)
    }

    fn repair(&self, drive: &str) -> Result<Child, String> {
        spawn(&["repair", drive, "-y"])
    }

    /// update='s host.
    fn updates_from(&self) -> Option<&str> {
        let rest = self.update?.strip_prefix("https://")?;
        rest.split('/').next()
    }

    fn update(&self, esp: &str, check: bool, net: Option<&str>) -> Result<Child, String> {
        let mut args = vec!["update", "--esp", esp];
        if check {
            args.push("--check");
        }
        if let Some(n) = net {
            args.extend(["--net", n]);
        }
        spawn(&args)
    }
}
