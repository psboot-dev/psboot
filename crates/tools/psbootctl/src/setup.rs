//! `psbootctl setup [ROOT]`: a root installed from a distribution's packages made one that boots on this machine's
//! kernel bundle (psboot's docs/kernel-bundle.md), by the installer in the platform's psboot.efi.
use crate::{Opts, Result, copies, esp, read, source};
use psboot_core::kernel_bundle::other_init;
use psboot_core::uki;
use psboot_formats::cpio;
use psboot_rt::efivar;
use std::ffi::CStr;
use std::fs;
use std::io::{Cursor, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The installer and its config in psboot's initramfs (docs/contracts.md, the `install` set).
const INSTALLER: &str = "usr/lib/psboot/psboot-install";
const CONF: &str = "etc/psboot/install.conf";
/// The updater of the bundle this system runs on.
const UPDATE: &str = "/run/psboot-kernel/update";
/// The platform's own program for a system on its bundle (docs/contracts.md).
const HOOK: &str = "/var/lib/psboot/kernel/hook";
/// What starts the bundle's scripts under OpenRC, which takes no units from /run: each service's runlevel, none for one
/// that is off until somebody adds it, and script.
const OPENRC: [(&str, Option<&str>, &str); 3] = [
    ("psboot-kernel", Some("sysinit"), include_str!("../openrc/psboot-kernel")),
    ("psboot-kernel-good", Some("default"), include_str!("../openrc/psboot-kernel-good")),
    ("psboot-kernel-up", None, include_str!("../openrc/psboot-kernel-up")),
];
/// More than any initramfs of psboot's.
const MAX: u64 = 512 << 20;

pub fn setup(o: &Opts, root: Option<&str>) -> Result {
    let at = Path::new(root.unwrap_or("/"));
    let (other, openrc) = (other_init(at, &[""; 0]), at.join("sbin/openrc-run").exists());
    let init = || {
        (other && !openrc).then(|| {
            "its init is neither systemd nor OpenRC, and would not take the bundle's modules: a service of yours that \
             runs /run/psboot-kernel/os.sh before udev, and one that runs /run/psboot-kernel/good.sh at the end, or \
             up.sh for updates too"
                .into()
        })
    };
    if let Some(why) = initramfs(at, other).or_else(init)
        && !o.force
    {
        return Err(format!("{}: {why} (--force: all the same)", at.display()));
    }
    bundle(o, root)?;
    if other && openrc {
        services(at).map_err(|e| format!("the bundle is in place, its OpenRC services are not: {e}"))?;
    }
    if other {
        println!("an entry without an initramfs gets none of the bundle's modules");
    }
    if let Some(how) = updates(at, other, openrc) {
        println!("nothing updates the bundle by itself here: {how}, once the system runs on it");
    }
    if root.is_some() && efivar::there() && !crate::uboot() {
        println!("psboot starts that system without the bundle's kernel until `sudo psbootctl setup` ran in it once");
    }
    // In a root not booted yet it runs once that system is up.
    if root.is_some() { Ok(()) } else { hook(Path::new(HOOK)) }
}

/// What turns the bundle's daily update on in the system in `root`, where that is off and nothing else starts one: an
/// image's follows the image's own. `other`: its init is not systemd.
fn updates(root: &Path, other: bool, openrc: bool) -> Option<&'static str> {
    let there = |p: &str| fs::symlink_metadata(root.join(p)).is_ok();
    if ["sysroot/ostree", "sysroot/composefs", "ostree", "composefs"].into_iter().any(there) {
        return None;
    }
    let (on, how) = match (other, openrc) {
        (false, _) => (
            "etc/systemd/system/timers.target.wants/psboot-kernel-update.timer",
            "sudo systemctl enable --now psboot-kernel-update.timer",
        ),
        (true, true) => ("etc/runlevels/default/psboot-kernel-up", "rc-update add psboot-kernel-up default"),
        (true, false) => return None,
    };
    (!there(on)).then_some(how)
}

/// [`OPENRC`]'s in `root`; one that is there is not put in its runlevel again. The runlevel's link is first: a script
/// there without one is one that somebody turned off.
fn services(root: &Path) -> std::io::Result<()> {
    for (name, level, script) in OPENRC {
        let at = root.join("etc/init.d").join(name);
        if let Some(level) = level.filter(|_| !at.exists()) {
            let level = root.join("etc/runlevels").join(level);
            fs::create_dir_all(&level)?;
            match symlink(Path::new("/etc/init.d").join(name), level.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        fs::write(&at, script)?;
        fs::set_permissions(&at, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn hook(at: &Path) -> Result {
    if !at.is_file() {
        return Ok(());
    }
    run(Command::new(at).args(["setup", "/"]), "the bundle is in place, what the platform adds is not")
}

fn bundle(o: &Opts, root: Option<&str>) -> Result {
    const FAILED: &str = "the kernel bundle is not in place";
    if Path::new(UPDATE).is_file() {
        return run(Command::new(UPDATE).arg("kernel").args(root), FAILED);
    }
    let (from, files) = installer(o)?;
    println!("the installer in {}", from.display());
    let program = in_memory(c"psboot-install", &files.program)?;
    let conf = files.conf.as_deref().map(|b| in_memory(c"install.conf", b)).transpose()?;
    // The installer opens them by the numbers it inherits.
    let path = |f: &fs::File| format!("/proc/self/fd/{}", f.as_raw_fd());
    let mut c = Command::new(path(&program));
    if let Some(f) = &conf {
        c.args(["--config", &path(f)]);
    }
    run(c.arg("kernel").args(root), FAILED)
}

/// `data` as a file of no file system's: /run and /tmp may be mounted noexec.
fn in_memory(name: &CStr, data: &[u8]) -> Result<fs::File> {
    let fd = unsafe { libc::memfd_create(name.as_ptr(), 0) };
    let e = |e: std::io::Error| format!("memfd {}: {e}", name.to_string_lossy());
    if fd < 0 {
        return Err(e(std::io::Error::last_os_error()));
    }
    let mut f = unsafe { fs::File::from_raw_fd(fd) };
    f.write_all(data).map_err(e)?;
    Ok(f)
}

fn run(c: &mut Command, failed: &str) -> Result {
    let name = c.get_program().to_string_lossy().into_owned();
    match c.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{failed}: {s}")),
        Err(e) => Err(format!("{name}: {e}")),
    }
}

struct Installer {
    program: Vec<u8>,
    conf: Option<Vec<u8>>,
}

/// The installer of the first psboot.efi with one: the one psbootctl came from, the ESP's, the system's.
fn installer(o: &Opts) -> Result<(PathBuf, Installer)> {
    let mut seen = vec![];
    let given = std::env::var_os("PSBOOT_EFI").map(PathBuf::from);
    let on_esp = esp(o).map(|e| copies(&e)).unwrap_or_default();
    for p in given.into_iter().chain(on_esp) {
        if let Some(i) = installer_in(&read(&p)?).map_err(|e| format!("{}: {e}", p.display()))? {
            return Ok((p, i));
        }
        seen.push(p.display().to_string());
    }
    if let Ok((p, b)) = source(None) {
        if let Some(i) = installer_in(&b).map_err(|e| format!("{}: {e}", p.display()))? {
            return Ok((p, i));
        }
        seen.push(p.display().to_string());
    }
    Err(match seen.is_empty() {
        true => "no psboot.efi of a platform: sh psboot.efi setup, with the platform's".into(),
        false => format!("{}: no platform's, whose kernel bundle this would take", seen.join(", ")),
    })
}

fn installer_in(efi: &[u8]) -> std::io::Result<Option<Installer>> {
    match uki::section(&mut Cursor::new(efi), 0, ".initrd", MAX)? {
        Some(b) if b.starts_with(b"0707") => installer_of(&b),
        Some(b) => installer_of(&psboot_core::unzstd(&b, MAX)?),
        None => Ok(None),
    }
}

fn installer_of(initrd: &[u8]) -> std::io::Result<Option<Installer>> {
    let entries = cpio::read(initrd)?;
    let find = |name: &str| entries.iter().rfind(|e| e.name.trim_start_matches("./") == name);
    let Some(mut program) = find(INSTALLER) else { return Ok(None) };
    // A platform's own installer, by a link to it from the root.
    if program.mode & 0o170000 == cpio::LINK {
        let to = linked(INSTALLER, &String::from_utf8_lossy(program.data));
        program = find(&to).ok_or_else(|| std::io::Error::other(format!("no {to}, which {INSTALLER} links to")))?;
    }
    Ok(Some(Installer { program: program.data.to_vec(), conf: find(CONF).map(|e| e.data.to_vec()) }))
}

/// What the link `at` to `to` names, both from the root: `..` as the root has it.
fn linked(at: &str, to: &str) -> String {
    let dir = at.rsplit_once('/').map_or("", |(d, _)| d);
    let mut parts: Vec<&str> = if to.starts_with('/') { vec![] } else { dir.split('/').collect() };
    for p in to.split('/').filter(|p| !p.is_empty() && *p != ".") {
        match p {
            ".." => parts.truncate(parts.len().saturating_sub(1)),
            _ => parts.push(p),
        }
    }
    parts.join("/")
}

/// Why a system's initramfs would not take the bundle's modules along, as far as `root` tells; `other`: its init is not
/// systemd.
fn initramfs(root: &Path, other: bool) -> Option<String> {
    let text = |p: &Path| fs::read_to_string(p).unwrap_or_default();
    // An assignment's last value in a shell configuration and the files of its .conf.d, read in the order of their names.
    let value = |file: &str, key: &str| {
        let file = root.join(file);
        let mut more = PathBuf::from(&file).into_os_string();
        more.push(".d");
        let mut parts: Vec<PathBuf> = fs::read_dir(more).into_iter().flatten().flatten().map(|e| e.path()).collect();
        parts.sort();
        let all: String = std::iter::once(file).chain(parts).map(|p| text(&p) + "\n").collect();
        all.lines().filter_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=')).next_back().map(String::from)
    };
    let word = |s: &str, w: &str| s.split(|c: char| !c.is_alphanumeric() && c != '-').any(|x| x == w);
    if root.join("usr/bin/mkinitcpio").exists() {
        let hooks = value("etc/mkinitcpio.conf", "HOOKS").unwrap_or_default();
        if !hooks.is_empty() && !word(&hooks, "systemd") {
            if other {
                return Some(
                    "mkinitcpio's initramfs without systemd does not keep the /run by which a kernel bundle's modules \
                     reach the system: one made by dracut does"
                        .into(),
                );
            }
            return Some(
                "its initramfs does not start systemd, by which a kernel bundle's modules reach the system: HOOKS in \
                 /etc/mkinitcpio.conf with systemd in place of udev, then mkinitcpio -P"
                    .into(),
            );
        }
    }
    let has = |p: &str| root.join(p).exists();
    if has("usr/bin/booster") && !["usr/bin/mkinitcpio", "usr/bin/dracut"].into_iter().any(has) {
        return Some(
            "booster's initramfs has no shell, which copies a kernel bundle's modules: one made by dracut has".into(),
        );
    }
    if root.join("usr/share/initramfs-tools/init").exists() {
        let off = value("etc/initramfs-tools/initramfs.conf", "BUSYBOX").is_some_and(|v| word(&v, "n"));
        if off || !["usr/bin/busybox", "bin/busybox"].iter().any(|b| root.join(b).exists()) {
            return Some(
                "its initramfs has no busybox, which copies a kernel bundle's modules: the package busybox, BUSYBOX in \
                 /etc/initramfs-tools/initramfs.conf not n, then update-initramfs -u"
                    .into(),
            );
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_initramfs_that_takes_no_bundle() {
        let t = std::env::temp_dir().join(format!("psbootctl-setup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let put = |p: &str, d: &str| {
            fs::create_dir_all(t.join(p).parent().unwrap()).unwrap();
            fs::write(t.join(p), d).unwrap();
        };
        put("usr/lib/os-release", "ID=fedora\n");
        assert_eq!(initramfs(&t, false), None);
        put("usr/bin/booster", "");
        assert!(initramfs(&t, true).unwrap().contains("booster"));
        put("usr/bin/mkinitcpio", "");
        put("etc/mkinitcpio.conf", "#HOOKS=(base systemd)\nHOOKS=(base udev autodetect block filesystems fsck)\n");
        assert!(initramfs(&t, false).unwrap().contains("mkinitcpio -P"));
        assert!(initramfs(&t, true).unwrap().contains("dracut"));
        put("etc/mkinitcpio.conf.d/arch.conf", "HOOKS=(base systemd autodetect sd-vconsole block filesystems)");
        assert_eq!(initramfs(&t, false), None);
        put("usr/share/initramfs-tools/init", "");
        put("etc/initramfs-tools/initramfs.conf", "MODULES=most\nBUSYBOX=auto\n");
        assert!(initramfs(&t, false).unwrap().contains("busybox"));
        put("usr/bin/busybox", "");
        assert_eq!(initramfs(&t, false), None);
        put("etc/initramfs-tools/initramfs.conf", "BUSYBOX=n\n");
        assert!(initramfs(&t, false).is_some());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn openrc_services() {
        let t = std::env::temp_dir().join(format!("psbootctl-openrc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(t.join("etc/init.d")).unwrap();
        services(&t).unwrap();
        let link = t.join("etc/runlevels/sysinit/psboot-kernel");
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("/etc/init.d/psboot-kernel"));
        assert_eq!(fs::metadata(t.join("etc/init.d/psboot-kernel-up")).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(fs::symlink_metadata(t.join("etc/runlevels/default/psboot-kernel-up")).is_err(), "off");
        fs::remove_file(&link).unwrap();
        services(&t).unwrap();
        assert!(fs::symlink_metadata(&link).is_err(), "taken out of its runlevel by hand");
        // A link that could not be made, and one left over.
        let (good, level) = (t.join("etc/init.d/psboot-kernel-good"), t.join("etc/runlevels/default"));
        fs::remove_dir_all(&level).unwrap();
        fs::remove_file(&good).unwrap();
        fs::write(&level, "").unwrap();
        assert!(services(&t).is_err() && !good.exists());
        fs::remove_file(&level).unwrap();
        for _ in 0..2 {
            services(&t).unwrap();
            assert!(good.exists() && fs::symlink_metadata(level.join("psboot-kernel-good")).is_ok());
            fs::remove_file(&good).unwrap();
        }
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn who_is_told_of_updates() {
        let t = std::env::temp_dir().join(format!("psbootctl-updates-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(&t).unwrap();
        assert!(updates(&t, false, false).unwrap().contains("systemctl enable"));
        assert!(updates(&t, true, true).unwrap().contains("rc-update add"));
        assert_eq!(updates(&t, true, false), None);
        for on in [
            "etc/systemd/system/timers.target.wants/psboot-kernel-update.timer",
            "etc/runlevels/default/psboot-kernel-up",
        ] {
            fs::create_dir_all(t.join(on).parent().unwrap()).unwrap();
            symlink("/nonexistent", t.join(on)).unwrap();
        }
        assert_eq!((updates(&t, false, false), updates(&t, true, true)), (None, None), "on already");
        fs::remove_dir_all(t.join("etc")).unwrap();
        fs::create_dir_all(t.join("sysroot/ostree")).unwrap();
        assert_eq!(updates(&t, false, false), None, "an image's");
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn the_platforms_hook() {
        let t = std::env::temp_dir().join(format!("psbootctl-hook-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(&t).unwrap();
        let at = t.join("hook");
        assert_eq!(hook(&at), Ok(()), "a bundle without one");
        fs::write(&at, "#!/bin/sh\necho \"$*\" > \"${0%/*}/said\"\nexit 3\n").unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(hook(&at).unwrap_err().ends_with("exit status: 3"));
        assert_eq!(fs::read_to_string(t.join("said")).unwrap(), "setup /\n");
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn the_platforms_installer() {
        let of = |entries: &[(&str, u32, &str)]| {
            let e = entries.iter().map(|(n, m, d)| cpio::Entry::new(n, *m, d.as_bytes()));
            installer_of(&cpio::write(e).unwrap()).unwrap()
        };
        assert!(of(&[("init", cpio::FILE | 0o755, "x")]).is_none());
        let i = of(&[(INSTALLER, cpio::FILE | 0o755, "elf"), (CONF, cpio::FILE | 0o644, "kernel=a\n")]).unwrap();
        assert_eq!((&i.program[..], i.conf.as_deref()), (&b"elf"[..], Some(&b"kernel=a\n"[..])));
        for to in ["/usr/bin/own", "../../bin/own"] {
            let own = [("usr/bin/own", cpio::FILE | 0o755, "own"), (INSTALLER, cpio::LINK | 0o777, to)];
            let i = of(&own).unwrap();
            assert_eq!((&i.program[..], i.conf), (&b"own"[..], None));
        }
    }
}
