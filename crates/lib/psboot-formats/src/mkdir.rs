//! `psboot.mkdir=`: directories at the top of an entry's root that its image has none of and the system cannot make, the
//! root being read-only (`/nix` on a bootc system). A systemd unit in the initramfs makes them, on composefs in an overlay
//! over it.
use crate::cpio::{DIR, Entry, FILE, LINK, write};
use crate::io;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Its key, as an entry's options have it.
pub const KEY: &str = "psboot.mkdir=";

const HOME: &str = "usr/lib/psboot-mkdir";
const UNITS: &str = "usr/lib/systemd/system";
const UNIT: &str = "psboot-mkdir.service";

/// The names in `value` (`/nix,/snap`) without their `/`; an error for what is no directory's name at the top, or one
/// that a shell reads as something else.
pub fn names(value: &str) -> Result<Vec<&str>, String> {
    let name = |v: &str| {
        let n = v.strip_prefix('/').map(|n| n.strip_suffix('/').unwrap_or(n)).filter(|n| {
            n.starts_with(|c: char| c.is_ascii_alphanumeric())
                && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        });
        n.is_some()
    };
    match value.split(',').find(|v| !name(v)) {
        Some(bad) => Err(format!("{KEY}{value}: {bad:?} is no directory at the top of the root, as /nix is")),
        None => Ok(value.split(',').map(|v| v.trim_matches('/')).collect()),
    }
}

/// The archive that goes after the entry's initrd.
pub fn archive(names: &[&str]) -> io::Result<Vec<u8>> {
    let list = names.join(" ") + "\n";
    let wants = format!("{UNITS}/initrd.target.wants");
    let named = |dir: &str, file: &str| format!("{dir}/{file}");
    write([
        Entry::new(HOME, DIR | 0o755, &[]),
        Entry::new(&named(HOME, "mkdir.sh"), FILE | 0o644, include_bytes!("mkdir/mkdir.sh")),
        Entry::new(&named(HOME, "names"), FILE | 0o644, list.as_bytes()),
        Entry::new(&named(UNITS, UNIT), FILE | 0o644, include_bytes!("mkdir/psboot-mkdir.service")),
        Entry::new(&wants, DIR | 0o755, &[]),
        Entry::new(&named(&wants, UNIT), LINK | 0o777, named("..", UNIT).as_bytes()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_at_the_top_only() {
        assert_eq!(names("/nix").unwrap(), ["nix"]);
        assert_eq!(names("/nix/,/a.b-c_1").unwrap(), ["nix", "a.b-c_1"]);
        for bad in ["", "/", "nix", "/nix,", "/nix//", "/a/b", "/..", "/.x", "/-p", "/$x", "/a b"] {
            assert!(names(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_units_script_and_its_names() {
        let a = archive(&["nix", "snap"]).unwrap();
        let files = crate::cpio::read(&a).unwrap();
        let text = |name: &str| core::str::from_utf8(files.iter().find(|e| e.name == name).unwrap().data).unwrap();
        assert_eq!(text("usr/lib/psboot-mkdir/names"), "nix snap\n");
        assert_eq!(text("usr/lib/systemd/system/initrd.target.wants/psboot-mkdir.service"), "../psboot-mkdir.service");
        let unit = text("usr/lib/systemd/system/psboot-mkdir.service");
        assert!(unit.contains("ExecStart=/bin/sh /usr/lib/psboot-mkdir/mkdir.sh\n"));
        assert!(text("usr/lib/psboot-mkdir/mkdir.sh").contains("${0%/*}/names"));
    }
}
