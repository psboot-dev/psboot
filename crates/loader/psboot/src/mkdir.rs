//! `psboot.mkdir=` ([`psboot_formats::mkdir`]) for an entry that psboot's Linux boots.
use crate::{Boot, Plugin, bls, failed_boot, log, scratch};
use psboot_formats::mkdir::{KEY, archive, names};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub struct Mkdir;

/// `initrd` and the archive for `names` after it, in `dir`.
fn added(initrd: &Path, names: &[&str], dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let more = dir.join(scratch::MKDIR_ARCHIVE);
    fs::write(&more, archive(names)?)?;
    bls::joined(&[initrd.into(), more], &dir.join(scratch::MKDIR))
}

impl Plugin for Mkdir {
    fn name(&self) -> &'static str {
        "mkdir"
    }

    fn options(&self) -> &'static [&'static str] {
        &["mkdir"]
    }

    /// As psboot's own option says, else the entry's.
    fn prepare(&self, b: &mut Boot) {
        let entry = || b.options.iter().rev().find_map(|a| a.strip_prefix(KEY)).map(String::from);
        let Some(value) = psboot_core::option("mkdir").or_else(entry).filter(|v| !v.is_empty()) else { return };
        let names = match names(&value) {
            Ok(n) => n,
            Err(e) => return log!("{e}"),
        };
        if !psboot_core::cpio::has_init(&b.initrd).unwrap_or(true) {
            return log!("{KEY}{value}: {} has no initramfs to make it in", b.title);
        }
        b.initrd = added(&b.initrd, &names, Path::new(psboot_rt::SCRATCH))
            .unwrap_or_else(|e| failed_boot(format!("{KEY}{value}: {e}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_the_entrys_initramfs() {
        let d = std::env::temp_dir().join(format!("psboot-mkdir-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("initrd"), "12345").unwrap();
        let out = fs::read(added(&d.join("initrd"), &["nix"], &d.join("scratch")).unwrap()).unwrap();
        assert_eq!(out, [b"12345\0\0\0", &archive(&["nix"]).unwrap()[..]].concat());
        fs::remove_dir_all(d).unwrap();
    }
}
