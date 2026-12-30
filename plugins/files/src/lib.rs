//! A psboot plugin: every file system read-only, to boot a kernel, a UKI, a BLS entry file or an ISO image found
//! on one.
#![cfg_attr(not(test), no_std)]
extern crate alloc;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use psboot_efiboot::open;
use psboot_formats::bls;
use psboot_plugin::{self as host, Disk, Item, Kernel, Launch, Picked, Place, list};
use rustix::fd::{AsRawFd, OwnedFd};
use rustix::fs::{self as fs, FileType, Mode, OFlags, ResolveFlags};

mod firmware;
mod iso;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Dir,
    Kernel,
    Uki,
    Entry,
    Iso,
    Other,
}

const TITLE: &str = "Boot from file";

struct Files;

psboot_plugin::plugin!(Files);

impl host::Plugin for Files {
    fn items(&self, place: Place) -> Vec<Item> {
        if place != Place::Advanced {
            return vec![];
        }
        let (title, sub) = (TITLE.into(), "A kernel, a boot entry or an ISO image on any disk".into());
        vec![Item { id: "browse".into(), title, sub, icon: "folder".into(), ..Default::default() }]
    }

    fn picked(&self, _place: Place, _id: &str) -> Picked {
        file_systems();
        Picked::Nothing
    }
}

/// The file systems to go into, then the search for ISO images on all of them, until Esc.
fn file_systems() {
    let mut last = 0;
    loop {
        let found = host::disks();
        if found.is_empty() {
            host::tell("No file systems found", "");
            return;
        }
        let mut items: Vec<Item> = found
            .iter()
            .map(|d| Item {
                title: titled(d).into(),
                sub: d.dev.clone(),
                value: d.fs.clone(),
                icon: "disk".into(),
                ..Default::default()
            })
            .collect();
        let sub = "Every .iso on the disks".into();
        items.push(Item { title: "Find ISO images".into(), sub, icon: "disc".into(), ..Default::default() });
        let Some(n) = host::choose(TITLE, items, last) else { return };
        last = n;
        let Some(d) = found.get(n) else {
            iso::images();
            continue;
        };
        match host::mount(&d.dev) {
            Ok(top) => folder(titled(d), d, &top, &top),
            Err(e) => host::tell(&format!("Cannot mount {}", d.dev), &e),
        }
    }
}

fn titled(d: &Disk) -> &str {
    if d.label.is_empty() { name(&d.dev) } else { &d.label }
}

fn name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn join(dir: &str, n: &str) -> String {
    format!("{}/{n}", dir.trim_end_matches('/'))
}

fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |(d, _)| d)
}

fn stat(p: &str) -> Option<fs::Stat> {
    fs::stat(p).ok()
}

fn is_dir(p: &str) -> bool {
    stat(p).is_some_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::Directory)
}

fn is_file(p: &str) -> bool {
    stat(p).is_some_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::RegularFile)
}

fn size_of(p: &str) -> u64 {
    stat(p).map_or(0, |s| s.st_size as u64)
}

/// `p` under the file system mounted on `top`, as that file system has it: `top` joined with a path through no
/// link. None when a link or `..` leads out of it.
fn inside(top: &str, p: &str) -> Option<String> {
    Top::open(top)?.inside(p)
}

/// The file system mounted on `top`, opened once for many [`Top::inside`].
struct Top<'a> {
    top: &'a str,
    dir: OwnedFd,
    /// Where `dir` is, as the kernel says.
    at: String,
}

impl<'a> Top<'a> {
    fn open(top: &'a str) -> Option<Top<'a>> {
        let dir = fs::open(top, OFlags::PATH | OFlags::CLOEXEC | OFlags::DIRECTORY, Mode::empty()).ok()?;
        Some(Top { top, at: fd_path(&dir)?, dir })
    }

    /// [`inside`].
    fn inside(&self, p: &str) -> Option<String> {
        let rel = p.strip_prefix(self.top)?.trim_start_matches('/');
        let how = ResolveFlags::IN_ROOT | ResolveFlags::NO_MAGICLINKS;
        let f = fs::openat2(&self.dir, rel, OFlags::PATH | OFlags::CLOEXEC, Mode::empty(), how).ok()?;
        let rest = fd_path(&f)?.strip_prefix(&self.at)?.to_string();
        (rest.is_empty() || rest.starts_with('/')).then(|| format!("{}{rest}", self.top.trim_end_matches('/')))
    }
}

fn fd_path(fd: &OwnedFd) -> Option<String> {
    fs::readlinkat(fs::CWD, format!("/proc/self/fd/{}", fd.as_raw_fd()), Vec::new()).ok()?.into_string().ok()
}

/// Up to `max` bytes from its start.
fn head(p: &str, max: usize) -> Vec<u8> {
    let Ok((fd, _)) = open(p) else { return vec![] };
    let mut b = vec![0; max];
    let mut n = 0;
    while n < max {
        match rustix::io::read(&fd, &mut b[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    b.truncate(n);
    b
}

/// The longest menu or entry file read.
const TEXT_MAX: u64 = 1 << 20;

/// A menu or entry file, whole; None for one that is longer than [`TEXT_MAX`] or not UTF-8.
fn text(p: &str) -> Option<String> {
    let len = size_of(p);
    if len > TEXT_MAX {
        #[cfg(not(test))]
        host::log(&format!("files: {p} is not read: {} is too long for a menu", size(len)));
        return None;
    }
    String::from_utf8(head(p, len as usize)).ok()
}

#[cfg(not(test))]
fn is_uki(p: &str) -> bool {
    host::uki(Some(p)).is_ok()
}

#[cfg(test)]
fn is_uki(_: &str) -> bool {
    false
}

/// What the file at `p` is, listed as `n`: `p` is from [`inside`], so that nothing out of its file system is read.
fn kind(n: &str, p: &str) -> Kind {
    if is_dir(p) {
        return Kind::Dir;
    }
    let b = head(p, 0x240);
    let at = |i: usize, s: &[u8]| b.get(i..i + s.len()) == Some(s);
    if at(0x202, b"HdrS") || at(0x38, b"ARM\x64") || (at(0, b"MZ") && at(4, b"zimg")) {
        return Kind::Kernel;
    }
    if at(0, b"MZ") && is_uki(p) {
        return Kind::Uki;
    }
    if at(0, &[0x1f, 0x8b]) && (n.starts_with("vmlinu") || n.starts_with("Image")) {
        return Kind::Kernel;
    }
    if n.ends_with(".conf") && entry(p).is_some() {
        return Kind::Entry;
    }
    if iso::is_iso(n, p) {
        return Kind::Iso;
    }
    Kind::Other
}

/// What is in the folder `dir` on the file system mounted on `top`, folders first: each one's path as listed, where
/// it is on the file system (None for a link that leads out of it, which is not looked at), and what it is.
fn listed(top: &str, dir: &str) -> Vec<(String, Option<String>, Kind)> {
    let t = Top::open(top);
    let mut found: Vec<(String, Option<String>, Kind)> = list(dir)
        .into_iter()
        .map(|n| {
            let at = t.as_ref().and_then(|t| t.inside(&join(dir, &n)));
            let k = at.as_deref().map_or(Kind::Other, |at| kind(&n, at));
            (join(dir, &n), at, k)
        })
        .collect();
    found.sort_by_key(|(p, _, k)| (*k != Kind::Dir, name(p).to_lowercase()));
    found
}

fn size(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{}.{} GiB", n >> 30, ((n % (1 << 30)) * 10) >> 30),
        n if n >= 1 << 20 => format!("{}.{} MiB", n >> 20, ((n % (1 << 20)) * 10) >> 20),
        n if n >= 1 << 10 => format!("{} KiB", n >> 10),
        n => format!("{n} bytes"),
    }
}

/// The folder `dir` on the file system mounted on `top`, until Esc.
fn folder(title: &str, d: &Disk, top: &str, dir: &str) {
    let dev = d.dev.as_str();
    let mut last = 0;
    let found = listed(top, dir);
    let shown = format!("/{}", dir.strip_prefix(top).unwrap_or(dir).trim_start_matches('/'));
    if found.is_empty() {
        host::tell(&format!("{title}: {shown} is empty"), "");
        return;
    }
    loop {
        let items = found
            .iter()
            .map(|(p, at, k)| {
                let bytes = || size(at.as_deref().map_or(0, size_of));
                let (icon, sub, value) = match k {
                    Kind::Dir => ("folder", "", String::new()),
                    Kind::Kernel => ("kernel", "Kernel", bytes()),
                    Kind::Uki => ("kernel", "Unified kernel image", bytes()),
                    Kind::Entry => ("play", "", "Boot entry".into()),
                    Kind::Iso => ("disc", "ISO image", bytes()),
                    Kind::Other if at.is_none() => ("file", "A link out of its file system", String::new()),
                    Kind::Other => ("file", "", bytes()),
                };
                let off = at.is_none();
                Item { title: name(p).into(), sub: sub.into(), value, icon: icon.into(), off, ..Default::default() }
            })
            .collect();
        let Some(n) = host::choose(&format!("{title}: {shown}"), items, last) else { return };
        last = n;
        let (p, at, k) = &found[n];
        let n = name(p);
        let Some(p) = at else {
            host::tell(&format!("Cannot open {n}"), "It is a link that leads out of its file system");
            continue;
        };
        if let (Kind::Kernel | Kind::Uki | Kind::Entry, Err(e)) = (k, host::may_boot()) {
            host::tell(&format!("Cannot boot {n}"), &e);
            continue;
        }
        let err = match k {
            Kind::Dir => {
                folder(title, d, top, p);
                None
            }
            Kind::Kernel => kernel(n, dev, top, p),
            Kind::Uki => {
                let given = host::uki(Some(p)).unwrap_or_default();
                arguments(n, &given).map(|a| boot_with(n, dev, p, vec![], &a))
            }
            Kind::Entry => boot_entry(dev, top, p),
            Kind::Iso => iso::boot(d, top, p),
            Kind::Other if host::open(p) => None,
            Kind::Other => {
                host::tell(n, "psboot boots kernels, unified kernel images, boot entries and ISO images");
                None
            }
        };
        if let Some(e) = err {
            host::tell(&format!("Cannot boot {n}"), &e);
        }
    }
}

/// The kernel arguments to boot with, starting as `given`; None for Esc.
fn arguments(name: &str, given: &str) -> Option<String> {
    host::ask(&format!("Kernel arguments for {name}"), "Esc goes back", given)
}

/// Boots `kernel` of the device `dev` with the arguments `typed`, a UKI with its own where there are none; why not.
fn boot_with(title: &str, dev: &str, kernel: &str, initrd: Vec<String>, typed: &str) -> String {
    let options = Some(host::arguments(typed)).filter(|o| !o.is_empty());
    let new = Launch::new(title, Kernel::File(kernel.into()));
    host::boot(Launch { initrd, options, root: dev.into(), ..new })
}

/// A kernel: an initrd from its folder, or none, then its arguments; the error, or None for Esc.
fn kernel(n: &str, dev: &str, top: &str, k: &str) -> Option<String> {
    let dir = parent(k);
    let mut initrds: Vec<String> = list(dir)
        .into_iter()
        .filter(|f| {
            let l = f.to_lowercase();
            !l.starts_with('.') && (l.contains("initr") || l.ends_with(".img") || l.contains(".cpio"))
        })
        .filter_map(|f| inside(top, &join(dir, &f)))
        .filter(|p| p != k && is_file(p))
        .collect();
    initrds.sort();
    initrds.dedup();
    let mut items: Vec<Item> = initrds
        .iter()
        .map(|p| Item { title: name(p).into(), value: size(size_of(p)), icon: "file".into(), ..Default::default() })
        .collect();
    items.push(Item { title: "No initrd".into(), icon: "file".into(), ..Default::default() });
    let i = host::choose(&format!("Initrd for {n}"), items, 0)?;
    let initrd = initrds.get(i).cloned().into_iter().collect();
    let args = arguments(n, &host::consoles().join(" "))?;
    Some(boot_with(n, dev, k, initrd, &args))
}

/// The BLS type 1 entry in the file `p`, read as psboot's menu reads one.
fn entry(p: &str) -> Option<bls::Entry> {
    bls::parse(&text(p)?).ok().flatten()
}

/// A file an entry names: from the file system's top, or the folder its loader/ is in; never out of the file system.
fn named(top: &str, conf: &str, f: &str) -> Option<String> {
    let rel = f.trim_start_matches('/');
    let base = parent(parent(parent(conf)));
    let base = base.starts_with(top).then_some(base);
    [Some(top), base].into_iter().flatten().filter_map(|b| inside(top, &join(b, rel))).find(|p| is_file(p))
}

fn boot_entry(dev: &str, top: &str, conf: &str) -> Option<String> {
    let e = entry(conf)?;
    let title = e.title.clone().unwrap_or_else(|| name(conf).trim_end_matches(".conf").into());
    let file = if e.linux.is_empty() { e.efi.as_deref().filter(|_| !e.program) } else { Some(e.linux.as_str()) };
    let Some(file) = file else { return Some("it boots no kernel or UKI of this file system".into()) };
    let Some(kernel) = named(top, conf, file) else { return Some(format!("{file}: not found")) };
    if e.profile != 0 && kind(name(&kernel), &kernel) != Kind::Kernel {
        return Some(format!("it boots profile {} of a UKI, which only the menu can", e.profile));
    }
    let mut initrds = Vec::new();
    for i in &e.initrd {
        match named(top, conf, i) {
            Some(p) => initrds.push(p),
            None => return Some(format!("{i}: not found")),
        }
    }
    let options = bls::options(&e).join(" ");
    let given = if options.is_empty() && kind(name(&kernel), &kernel) == Kind::Uki {
        host::uki(Some(&kernel)).unwrap_or_default()
    } else {
        options
    };
    let args = arguments(&title, &given)?;
    for f in e.devicetree.iter().chain(&e.extra) {
        host::log(&format!("{title}: the entry's {f} is left out"));
    }
    Some(boot_with(&title, dev, &kernel, initrds, &args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_and_kinds() {
        let dir = std::env::temp_dir().join(format!("psboot-files-{}", std::process::id()));
        let d = dir.to_str().unwrap();
        let entries = dir.join("boot/loader/entries");
        std::fs::create_dir_all(&entries).unwrap();
        let mut bz = vec![0u8; 0x300];
        bz[0x202..0x206].copy_from_slice(b"HdrS");
        std::fs::write(dir.join("boot/vmlinuz-6"), &bz).unwrap();
        std::fs::write(dir.join("boot/initrd-6"), b"070701").unwrap();
        let conf = join(d, "boot/loader/entries/a.conf");
        std::fs::write(&conf, "title A\nlinux /vmlinuz-6\ninitrd /initrd-6\noptions root=x\noptions quiet\n").unwrap();
        std::fs::write(entries.join("b.conf"), "timeout 3\n").unwrap();
        assert!(kind("boot", &join(d, "boot")) == Kind::Dir);
        assert!(kind("vmlinuz-6", &join(d, "boot/vmlinuz-6")) == Kind::Kernel);
        assert!(kind("a.conf", &conf) == Kind::Entry);
        assert!(kind("b.conf", &join(d, "boot/loader/entries/b.conf")) == Kind::Other);
        let mut l = list(&join(d, "boot"));
        l.sort();
        assert_eq!(l, ["initrd-6", "loader", "vmlinuz-6"]);
        let e = entry(&conf).unwrap();
        assert_eq!((e.title.as_deref(), bls::options(&e).join(" ").as_str()), (Some("A"), "root=x quiet"));
        assert_eq!(e.initrd, ["/initrd-6"]);
        std::fs::write(&conf, "linux /vmlinuz-6\ninitrd /ucode\ninitrd /initrd-6\n").unwrap();
        assert_eq!(entry(&conf).unwrap().initrd, ["/ucode", "/initrd-6"]);
        // As the menu reads them: `uki` is an `efi`; an entry for another architecture is none.
        std::fs::write(&conf, "uki /a.efi\narchitecture x\n").unwrap();
        assert!(entry(&conf).is_none());
        // A long one is read to its end, one too long not at all.
        std::fs::write(&conf, format!("#{}\nuki /a.efi\n", "x".repeat(1 << 16))).unwrap();
        assert!(entry(&conf).is_some());
        std::fs::write(&conf, format!("uki /a.efi\n#{}", "x".repeat(1 << 20))).unwrap();
        assert!(entry(&conf).is_none());
        std::fs::write(&conf, "uki /a.efi\n").unwrap();
        assert_eq!(entry(&conf).unwrap().efi.as_deref(), Some("/a.efi"));
        std::fs::write(dir.join("a.efi"), b"MZ").unwrap();
        std::fs::write(&conf, "uki /a.efi\nprofile 1\n").unwrap();
        assert!(boot_entry("", d, &conf).unwrap().contains("profile 1"));
        // /boot on the root: the entry's paths are below boot/.
        assert_eq!(named(d, &conf, &e.linux), Some(join(d, "boot/vmlinuz-6")));
        // A path or a link out of the file system names no file; a FIFO is not waited for.
        let out = std::env::temp_dir().join(format!("psboot-files-out-{}", std::process::id()));
        std::fs::write(&out, b"S").unwrap();
        let up = format!("/../{}", out.file_name().unwrap().to_str().unwrap());
        assert!(is_file(&join(d, &up)) && named(d, &conf, &up).is_none());
        std::os::unix::fs::symlink(&out, dir.join("boot/out")).unwrap();
        assert!(is_file(&join(d, "boot/out")) && named(d, &conf, "/out").is_none());
        std::os::unix::fs::symlink("/boot/vmlinuz-6", dir.join("boot/abs")).unwrap();
        assert_eq!(inside(d, &join(d, "boot/abs")), Some(join(d, "boot/vmlinuz-6")));
        fs::mknodat(fs::CWD, join(d, "fifo"), FileType::Fifo, Mode::RUSR, 0).unwrap();
        assert!(head(&join(d, "fifo"), 4).is_empty());
        std::fs::remove_file(out).unwrap();
        assert_eq!((size(3 << 20), size(1536 << 20)), ("3.0 MiB".into(), "1.5 GiB".into()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
