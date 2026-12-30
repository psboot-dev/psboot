//! Credentials and extensions for a UKI's system, under /.extra: the archives systemd-stub makes of the files beside a
//! UKI, and systemd-boot of those an entry names (`extra`), byte for byte, as they are measured.
use crate::cpio::{DIR, FILE, header_as};
use crate::io;
use alloc::format;
use alloc::vec::Vec;

/// Where they go, with which modes, and the PCR their archive is measured into: systemd's cpio targets.
#[derive(Debug, PartialEq)]
pub struct Target {
    pub dir: &'static str,
    dir_mode: u32,
    mode: u32,
    pub pcr: u32,
}

const fn secret(dir: &'static str) -> Target {
    Target { dir, dir_mode: 0o500, mode: 0o400, pcr: 12 }
}

const fn open(dir: &'static str, pcr: u32) -> Target {
    Target { dir, dir_mode: 0o555, mode: 0o444, pcr }
}

pub const CREDENTIALS: Target = secret(".extra/credentials");
pub const GLOBAL_CREDENTIALS: Target = secret(".extra/global_credentials");
pub const SYSEXT: Target = open(".extra/sysext", 13);
pub const GLOBAL_SYSEXT: Target = open(".extra/global_sysext", 13);
pub const CONFEXT: Target = open(".extra/confext", 12);
pub const GLOBAL_CONFEXT: Target = open(".extra/global_confext", 12);

/// What an entry's `extra` files are by the end of their names, in the order of their archives in the initrd, and what
/// systemd-boot calls each as it measures it.
pub const ENTRY: [(&str, Target, &str); 3] = [
    (".cred", CREDENTIALS, "Entry credentials initrd"),
    (".sysext.raw", SYSEXT, "Entry system extension initrd"),
    (".confext.raw", CONFEXT, "Entry configuration extension initrd"),
];

/// An `extra` that is an addon for the UKI.
pub const ADDON: &str = ".addon.efi";

/// The most bytes of one, as systemd-boot takes it.
const MAX: u64 = 1536 << 20;

/// Which of [`ENTRY`] a file of an entry is; None for one that systemd-boot leaves out.
pub fn of_entry(name: &str, len: u64) -> Option<usize> {
    let lower = name.to_ascii_lowercase();
    let fits = name.is_ascii() && name.len() <= 255 && (1..=MAX).contains(&len);
    ENTRY.iter().position(|(end, ..)| lower.ends_with(end)).filter(|_| fits)
}

impl Target {
    /// Its directories, as an archive starts, from inode `ino`, the next one after it.
    pub fn dirs(&self, ino: &mut u32) -> io::Result<Vec<u8>> {
        Ok([next(ino, ".extra", DIR | 0o555, 0)?, next(ino, self.dir, DIR | self.dir_mode, 0)?].concat())
    }

    /// What goes before the `len` bytes of the file `name`, which end at a multiple of 4.
    pub fn file(&self, ino: &mut u32, name: &str, len: u64) -> io::Result<Vec<u8>> {
        next(ino, &format!("{}/{name}", self.dir), FILE | self.mode, len)
    }
}

fn next(ino: &mut u32, name: &str, mode: u32, len: u64) -> io::Result<Vec<u8>> {
    let h = header_as(*ino, name, mode, len)?;
    *ino += 1;
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entrys_files() {
        let of = |name| of_entry(name, 1).map(|n| ENTRY[n].1.dir);
        assert_eq!([of("a.cred"), of("A.CRED")], [Some(".extra/credentials"); 2]);
        assert_eq!([of("a.sysext.raw"), of("a.confext.raw")], [Some(".extra/sysext"), Some(".extra/confext")]);
        assert_eq!([of("a.raw"), of("\u{e9}.cred"), of("a.addon.efi"), of_entry("a.cred", 0).map(|_| "")], [None; 4]);
    }
}
