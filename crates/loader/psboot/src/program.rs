//! EFI programs that are not Linux, as systemd-boot offers them: a Type #1 entry's `efi` that names no UKI or its
//! `efi-next-boot`, and the ones found on their own (auto-osx, auto-efi-shell, auto-efi-default), also the boot loaders
//! that psboot has no entries of ([`programs::loaders`]). psboot is Linux and cannot start one, as psboot-stub does
//! without a menu: the firmware does after a restart, through a boot option that BootNext names, its own or one of
//! psboot's, and verifies it as its Secure Boot has it.
use crate::{Picked, Place, Plugin, Power, Root, log, policy, reboot, title, ui};
use psboot_blk::probe::probe;
use psboot_blk::root::{Disks, Sysfs};
use psboot_chain::load::{self, MINE, Starts};
use psboot_core::{bls, disk, home, uki};
use psboot_formats::bls::walk::is_limines;
use psboot_formats::programs::{self, Loader, OSX, REMOVABLE, SHELL};
use psboot_rt::efivar::{self, GLOBAL, NV_BS_RT};
use psboot_rt::{MNT, MNT_C};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Why an entry for one is grey.
pub const NEEDS: &str = "needs UEFI firmware";

pub struct Programs {
    /// Those of the scan under way, and of the last one.
    auto: Mutex<(Vec<Auto>, Vec<Auto>)>,
}

pub static PROGRAMS: Programs = Programs { auto: Mutex::new((vec![], vec![])) };

/// One found on its own: systemd-boot's id and title for it, its icon, and its file on its device.
#[derive(Clone, Debug, PartialEq)]
struct Auto {
    id: String,
    title: String,
    icon: String,
    dev: PathBuf,
    file: String,
    /// Of one of [`programs::loaders`]: its file system's name in the menu.
    loader: Option<String>,
}

/// Whether the firmware can be told what to start next: not one psboot stands in for.
pub fn startable() -> bool {
    efivar::there() && !crate::uefi_stand_in()
}

/// Whether `file` is psboot: its stub says so (.sdmagic), as systemd-boot knows itself.
fn psboot(file: &Path) -> bool {
    let magic = psboot_rt::open_file(file, 0).and_then(|mut f| uki::section(&mut f, 0, ".sdmagic", 256));
    magic.is_ok_and(|m| m.is_some_and(|m| m.starts_with(b"#### LoaderInfo: psboot")))
}

/// What systemd-boot finds on the file system of `dev` at `root`: macOS' loader; on psboot's `own` device the
/// EFI shell at the top and the loader for removable media, unless that is psboot or what started it (`images`,
/// as the firmware names them).
fn auto(dev: &Path, root: &Path, own: bool, images: &[String]) -> Vec<Auto> {
    let found = |id, file: String| {
        let (title, icon) = programs::shown(id)?;
        let auto = Auto { id: id.into(), title: title.into(), icon: icon.into(), dev: dev.into(), file, loader: None };
        root.join(&auto.file).is_file().then_some(auto)
    };
    let mut v: Vec<Auto> = found(OSX, "System/Library/CoreServices/boot.efi".into()).into_iter().collect();
    if own {
        v.extend(found(SHELL, programs::shell()));
        if programs::another(images.iter().map(String::as_str), |p| psboot(&root.join(p))) {
            v.extend(found(REMOVABLE, programs::removable()));
        }
    }
    v
}

/// The boot loaders that nothing else in the menu stands for on `dev`, mounted on `root`, a file system the firmware
/// reads: [`programs::loaders`], by the firmware's boot `options`. `name` is the file system's in the menu.
fn loaders(dev: &Path, root: &Path, own: bool, options: &[Starts], name: &str) -> Vec<Auto> {
    let Some(part) = partition(dev).map(|p| p.id()) else { return vec![] };
    let here = options.iter().filter(|o| o.on.is_some_and(|on| part.is(&on)) && !o.file.is_empty());
    let named = here.map(|o| (o.file.clone(), o.desc.clone()));
    let open = |f: &str| {
        let f = psboot_rt::open_own(&bls::Mounted(root).real(f)?).ok()?;
        let size = f.metadata().ok()?.len();
        Some((f, size))
    };
    let entries = std::cell::OnceCell::new();
    // Where each is from, and what it boots.
    let any = |is: &dyn Fn(&Path, &str) -> bool| {
        let all: &Vec<_> = entries.get_or_init(|| bls::Mounted(root).entries());
        all.iter().any(|(conf, e)| is(conf, e.efi.as_ref().unwrap_or(&e.linux)))
    };
    let boots = |f: &str| any(&|_, b| programs::same(b, f));
    let limines = || any(&|conf, _| conf.to_str().is_some_and(is_limines));
    let auto = |l: Loader| Auto {
        id: l.id,
        title: l.title,
        icon: l.icon,
        dev: dev.into(),
        file: l.file,
        loader: Some(name.into()),
    };
    programs::loaders(own, named, open, boots, limines).into_iter().map(auto).collect()
}

/// `dev` as a boot option names it, from what Linux knows of it.
fn partition(dev: &Path) -> Option<load::Part> {
    let sys = Path::new("/sys/class/block").join(dev.file_name()?);
    let uevent = fs::read_to_string(sys.join("uevent")).ok()?;
    let key = |k: &str| uevent.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
    let num = |f: &str| fs::read_to_string(sys.join(f)).ok()?.trim().parse::<u64>().ok();
    // Linux counts in 512 bytes, the firmware in the disk's blocks.
    let block = num("../queue/logical_block_size").filter(|&b| b >= 512).unwrap_or(512);
    let at = |n: u64| n * 512 / block;
    load::Part::new(key("PARTUUID")?, key("PARTN")?.parse().ok()?, at(num("start")?), at(num("size")?))
}

/// `file` as a boot option names it.
fn from_top(file: &str) -> String {
    format!("\\{}", file.trim_start_matches('/').replace('/', "\\"))
}

/// psboot's boot option that starts `file` on `part`, with `options` as the image's load options.
fn option(part: &load::Part, file: &str, options: &str) -> Vec<u8> {
    let file = from_top(file);
    let data = if options.is_empty() { vec![] } else { load::utf16(options) };
    load::option(MINE, part, &file, &data)
}

/// The firmware's boot options: the number of each Boot####, BootOrder's first in its order, and its variable.
fn boots() -> Vec<(u16, PathBuf)> {
    let number = |name: &str| {
        let hex = name.strip_prefix("Boot")?.strip_suffix(GLOBAL)?.strip_suffix('-')?;
        u16::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 4)
    };
    let all = fs::read_dir(efivar::path("")).into_iter().flatten().flatten();
    let mut all: Vec<_> = all.filter_map(|e| Some((number(e.file_name().to_str()?)?, e.path()))).collect();
    let order = order();
    all.sort_by_key(|b| (order.iter().position(|n| *n == b.0).unwrap_or(order.len()), b.0));
    all
}

fn order() -> Vec<u16> {
    let order = efivar::value(&efivar::path(&efivar::name("BootOrder", GLOBAL))).unwrap_or_default();
    order.chunks_exact(2).map(|n| u16::from_le_bytes([n[0], n[1]])).collect()
}

/// The boot option in `path`, a variable.
fn starts(path: &Path) -> Option<Starts> {
    load::read(&efivar::value(path)?)
}

/// Deletes psboot's boot option, which started a program the last time.
fn forget() {
    for (n, path) in boots() {
        if starts(&path).is_some_and(|o| o.desc == MINE)
            && let Err(e) = efivar::unset(&path)
        {
            log!("cannot delete Boot{n:04X}: {e}");
        }
    }
}

/// Sets the firmware's variable `name`, non-volatile.
fn set(name: &str, data: &[u8]) -> io::Result<()> {
    efivar::set(&efivar::path(&efivar::name(name, GLOBAL)), &[&NV_BS_RT.to_le_bytes()[..], data].concat())
}

/// Has the firmware start its option Boot`n` next, whatever its BootOrder says.
fn boot_next(n: u16) -> io::Result<()> {
    set("BootNext", &n.to_le_bytes())
}

/// The number that is BootCurrent's value.
fn number(current: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(current.try_into().ok()?))
}

/// Has the firmware start next what it started this time, psboot, also where another is first in its BootOrder.
pub(crate) fn again() -> io::Result<()> {
    let current = efivar::value(&efivar::path(&efivar::name("BootCurrent", GLOBAL)));
    let n = current.and_then(|c| number(&c)).filter(|n| boots().iter().any(|b| b.0 == *n));
    boot_next(n.ok_or_else(|| io::Error::other("BootCurrent names no boot option"))?)
}

/// Takes [`again`] back.
pub(crate) fn not_again() -> io::Result<()> {
    efivar::unset(&efivar::path(&efivar::name("BootNext", GLOBAL)))
}

/// Has the firmware start `file` of `dev`, which is mounted on `root`, with `options` next, and restarts.
/// Returns why not: Secure Boot would refuse it, for one.
pub fn start(title: &str, dev: &Path, root: &Path, file: &str, options: &str) -> String {
    if !startable() {
        return format!("{title}: an EFI program that is not Linux {NEEDS}");
    }
    let image = || psboot_rt::read_all(psboot_rt::open_file(&root.join(file), 0)?, psboot_rt::room());
    if policy().locked
        && let Err(e) = image().and_then(|b| psboot_sig::pe::verify(&b))
    {
        return format!("Secure Boot refused {file} of {}: {e}", dev.display());
    }
    next(title, dev, file, options)
}

/// [`start`], which leaves it to the firmware whether `file` may start: by its own boot option for it where there is one.
fn next(title: &str, dev: &Path, file: &str, options: &str) -> String {
    let Some(part) = partition(dev) else { return format!("{title}: the firmware cannot name {}", dev.display()) };
    forget();
    let all = boots();
    let own = |(n, path): &(u16, PathBuf)| {
        starts(path).filter(|o| options.is_empty() && o.starts(&part.id(), &from_top(file))).map(|o| (*n, o.desc))
    };
    let (n, desc) = match all.iter().find_map(own) {
        Some((n, desc)) => (n, format!(" ({desc})")),
        None => {
            let free = (0..=u16::MAX).find(|n| !all.iter().any(|b| b.0 == *n));
            let Some(n) = free else { return format!("{title}: no Boot#### is free") };
            let name = format!("Boot{n:04X}");
            if let Err(e) = set(&name, &option(&part, file, options)) {
                return format!("{title}: {name}: {e}");
            }
            (n, String::new())
        }
    };
    if let Err(e) = boot_next(n) {
        return format!("{title}: BootNext: {e}");
    }
    log!("booting {title} on {}: Boot{n:04X}{desc} next, after a restart", dev.display());
    reboot(Power::Restart)
}

impl Plugin for Programs {
    fn name(&self) -> &'static str {
        "programs"
    }

    fn scanning(&self, dev: &Path, root: &Path) {
        if !startable() {
            return;
        }
        let images: Vec<String> =
            ["StubImageIdentifier", "LoaderImageIdentifier"].into_iter().filter_map(efivar::text).collect();
        let new = auto(dev, root, home::is(dev), &images);
        let loaders = match probe(dev).filter(|f| f.kind == "vfat") {
            Some(f) => {
                // What the firmware's own boot menu has, as psboot-stub takes them.
                let order = order();
                let listed = |(n, path): (u16, PathBuf)| starts(&path).filter(|s| order.contains(&n) && s.listed());
                let options: Vec<Starts> = boots().into_iter().filter_map(listed).collect();
                let name = disk::name(dev, Sysfs.partitions().iter().find(|p| p.dev == dev), &f);
                loaders(dev, root, home::is(dev), &options, &name)
            }
            None => vec![],
        };
        // The first of each, as systemd-boot has one of each.
        let found = &mut self.auto.lock().unwrap().0;
        for a in new {
            if !found.iter().any(|f| f.id == a.id) {
                found.push(a);
            }
        }
        found.extend(loaders);
    }

    fn scanned(&self, _roots: &[Root]) {
        let mut a = self.auto.lock().unwrap();
        a.1 = std::mem::take(&mut a.0);
        // The loaders first, those beside psboot before the others.
        a.1.sort_by_key(|f| ([OSX, SHELL, REMOVABLE].iter().position(|id| *id == f.id), !home::is(&f.dev)));
        programs::number(a.1.iter_mut().filter(|a| a.loader.is_some()).map(|a| &mut a.id));
        if startable() {
            forget();
        }
    }

    fn items(&self, place: Place) -> Vec<ui::Item> {
        if place != Place::Entries {
            return vec![];
        }
        let item = |a: &Auto| ui::Item {
            id: a.id.clone(),
            title: a.title.clone(),
            root: a.loader.clone().unwrap_or_default(),
            look: ui::Look::system(&a.icon, &a.title, ui::accent::SYSTEM),
            os: match &a.icon[..] {
                "macos" => ui::Os::MacOs,
                "windows" => ui::Os::Windows,
                _ => ui::Os::None,
            },
            role: if a.id == SHELL { ui::Role::Shell } else { ui::Role::None },
            ..Default::default()
        };
        self.auto.lock().unwrap().1.iter().map(item).collect()
    }

    fn picked(&self, _place: Place, n: usize) -> Picked {
        let Some(a) = self.auto.lock().unwrap().1.get(n).cloned() else { return Picked::Nothing };
        let why = match crate::mount(&a.dev) {
            Ok(()) if a.loader.is_some() => next(&a.title, &a.dev, &a.file, ""),
            Ok(()) => start(&a.title, &a.dev, Path::new(MNT), &a.file, ""),
            Err(e) => format!("cannot mount {}: {e}", a.dev.display()),
        };
        disk::umount(MNT_C);
        ui::tell(title(), &format!("Cannot start {}", a.title), &why);
        Picked::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_on_their_own() {
        let d = std::env::temp_dir().join(format!("psboot-programs-{}", std::process::id()));
        let (arch, dev) = (psboot_formats::bls::ARCH, Path::new("/dev/sda1"));
        let (shell, default) = (format!("shell{arch}.efi"), format!("EFI/BOOT/BOOT{arch}.efi"));
        let osx = "System/Library/CoreServices/boot.efi";
        for f in [&shell, &default, osx] {
            fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            fs::write(d.join(f), "MZ").unwrap();
        }
        let ids = |own, images: &[&str]| -> Vec<String> {
            let images: Vec<String> = images.iter().map(|i| i.to_string()).collect();
            auto(dev, &d, own, &images).into_iter().map(|a| a.id).collect()
        };
        // The shell and the default loader only on psboot's own device; macOS' loader wherever it is.
        assert_eq!(ids(true, &[]), ["auto-osx", "auto-efi-shell", "auto-efi-default"]);
        assert_eq!(ids(false, &[]), ["auto-osx"]);
        assert_eq!(auto(dev, &d, true, &[])[1].file, shell);
        // Not the default loader that is what started psboot, or psboot.
        let mine = format!("\\EFI\\BOOT\\BOOT{}.EFI", arch.to_uppercase());
        assert_eq!(ids(true, &["\\EFI\\Linux\\psboot.efi", &mine]), ["auto-osx", "auto-efi-shell"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn what_the_firmware_started() {
        assert_eq!(number(&[0x01, 0x20]), Some(0x2001));
        for bad in [&[][..], &[1], &[1, 0, 0]] {
            assert_eq!(number(bad), None);
        }
    }

    #[test]
    fn a_boot_option() {
        let gpt = load::Part::new("6b6f6f74-0000-4000-8000-000000000001", 2, 2048, 4096).unwrap();
        let mbr = load::Part::new("1a2b3c4d-01", 1, 63, 1000).unwrap();
        assert_eq!((gpt.gpt, mbr.gpt, &mbr.sig[..4]), (true, false, &[0x4d, 0x3c, 0x2b, 0x1a][..]));
        // Its path names the file with backslashes from the top; the options follow it.
        let o = option(&gpt, "/tools/a.efi", "-x");
        assert_eq!(load::parse(&o, &gpt, "\\tools\\a.efi"), Some((MINE.into(), true)));
        assert!(o.ends_with(&[&[0x7f, 0xff, 4, 0][..], &efivar::utf16(["-x"])].concat()));
        assert!(option(&gpt, "a.efi", "").ends_with(&[0x7f, 0xff, 4, 0]));
    }
}
