//! `psbootctl setup [ROOT]`: the system here, or the one mounted on ROOT, made ready for the machine psboot.efi is for, by
//! `setup [ROOT]` of the platform's installer in it.
use crate::{Opts, Result, copies, esp, read, source};
use psboot_core::uki;
use psboot_formats::cpio;
use std::ffi::CStr;
use std::fs;
use std::io::{Cursor, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::PathBuf;
use std::process::Command;

/// The installer and its config in psboot's initramfs (docs/contracts.md, the `install` set).
const INSTALLER: &str = "usr/lib/psboot/psboot-install";
const CONF: &str = "etc/psboot/install.conf";
/// More than any initramfs of psboot's.
const MAX: u64 = 512 << 20;

pub fn setup(o: &Opts, root: Option<&str>) -> Result {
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
    c.arg("setup").args(root).args(o.force.then_some("--force"));
    match c.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("the installer: {s}")),
        Err(e) => Err(format!("the installer: {e}")),
    }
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
        false => format!("{}: no platform's, whose installer this would run", seen.join(", ")),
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

#[cfg(test)]
mod tests {
    use super::*;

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
