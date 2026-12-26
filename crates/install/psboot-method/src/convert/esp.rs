//! The composefs boot files of one root on an ESP, which other systems may share.
use super::moving::remove;
use crate::sys::{Res, log, with_mounted};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

const KERNELS: &str = "EFI/Linux";

/// What on an ESP is one root's. All are paths on it as it is mounted.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Owned {
    pub(super) entries: Vec<PathBuf>,
    /// The kernels and initrds that no other entry names.
    pub(super) files: Vec<PathBuf>,
}

/// An entry's linux or initrd file, if it stays inside the ESP at m.
fn esp_file(m: &Path, f: &str) -> Option<PathBuf> {
    let rel = Path::new(f.trim().trim_start_matches('/'));
    rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)).then(|| m.join(rel))
}

/// The values of the entry's lines with one of `keys`.
fn values<'a>(text: &'a str, keys: &'a [&str]) -> impl Iterator<Item = &'a str> {
    text.lines()
        .filter_map(|l| l.trim_start().split_once(char::is_whitespace))
        .filter(|l| keys.contains(&l.0))
        .map(|l| l.1)
}

/// Whether the entry starts a composefs deployment on the root of file system `uuid`.
fn starts(text: &str, uuid: &str) -> bool {
    let has = |f: &dyn Fn(&str) -> bool| values(text, &["options"]).any(|o| o.split_whitespace().any(f));
    has(&|w| w.starts_with("composefs=") || w.starts_with("composefs.digest="))
        && has(&|w| w.strip_prefix("root=UUID=") == Some(uuid))
}

/// A FAT's names are the same in either case.
fn folded(p: &Path) -> String {
    p.components().collect::<PathBuf>().to_string_lossy().to_lowercase()
}

/// What on the ESP at `m` belongs to the composefs install on the root of file system `uuid`, and the directories
/// of bootc's kernels that no entry names, which an install that stopped leaves.
pub(super) fn owned(m: &Path, uuid: &str) -> Res<Owned> {
    let (mut mine, mut theirs) = (Owned::default(), HashSet::new());
    for dir in ["loader/entries", "loader/entries.staged"] {
        let files = fs::read_dir(m.join(dir)).into_iter().flatten().flatten().map(|e| e.path());
        for e in files.filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("conf"))) {
            let text = fs::read(&e).map_err(|x| format!("{}: {x}", e.display()))?;
            let text = String::from_utf8_lossy(&text);
            let ours = starts(&text, uuid);
            let named = values(&text, &["linux", "initrd", "efi", "uki"]).filter_map(|f| esp_file(m, f));
            match ours {
                true => mine.files.extend(named),
                false => theirs.extend(named.map(|f| folded(&f))),
            }
            if ours {
                mine.entries.push(e);
            }
        }
    }
    for d in fs::read_dir(m.join(KERNELS)).into_iter().flatten().flatten() {
        let bootcs = d.file_name().to_string_lossy().to_lowercase().starts_with("bootc_composefs-");
        let within = format!("{}/", folded(&d.path()));
        if bootcs && d.path().is_dir() && !theirs.iter().any(|f| f.starts_with(&within)) {
            mine.files.extend(fs::read_dir(d.path()).into_iter().flatten().flatten().map(|f| f.path()));
        }
    }
    let mut seen = HashSet::new();
    mine.files.retain(|f| f.is_file() && !theirs.contains(&folded(f)) && seen.insert(folded(f)));
    Ok(mine)
}

/// Deletes [`owned`] from the ESP at `m`, and the directories that leaves empty.
fn drop_owned(m: &Path, uuid: &str) -> Res {
    let Owned { entries, files } = owned(m, uuid)?;
    // The entries last: a run that is cut short finds the rest by them.
    for f in files.iter().chain(&entries) {
        remove(f)?;
        // The kernel's directory goes too when it held only that kernel.
        if let Some(d) = f.parent().filter(|d| *d != m && !d.ends_with("loader/entries")) {
            let _ = fs::remove_dir(d);
        }
    }
    Ok(())
}

/// Deletes the composefs install's entries on the ESP and the kernels that only they name: those of the root of file
/// system `uuid`, no other system's.
pub(super) fn drop_composefs_boot(esp: &str, uuid: &str) -> Res {
    with_mounted(esp, |m| {
        drop_owned(m, uuid)?;
        log(&format!("{esp}: no kernels and entries of a composefs install on this root are left"));
        Ok(())
    })
}

/// Whether an ESP that the conversion formatted still has no loader.
pub(super) fn no_loader(esp: &str) -> bool {
    let mut loader = true;
    let read = crate::sys::with_mounted_as(esp, &["-o", "ro"], |m| {
        loader = has_loader(m);
        Ok(())
    });
    read.is_ok() && !loader
}

fn has_loader(m: &Path) -> bool {
    let files = fs::read_dir(m.join("EFI/BOOT")).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.is_file()).any(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("efi")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esp_files() {
        let m = Path::new("/mnt");
        assert_eq!(esp_file(m, " /EFI/Linux/a/vmlinuz "), Some(m.join("EFI/Linux/a/vmlinuz")));
        assert_eq!(esp_file(m, "./initrd"), Some(m.join("initrd")));
        assert_eq!(esp_file(m, "/../etc/shadow"), None);
        assert_eq!(esp_file(m, "EFI/../../etc/shadow"), None);
    }

    #[test]
    fn only_this_roots() {
        let m = std::env::temp_dir().join(format!("psboot-method-owned-{}", std::process::id()));
        let _ = fs::remove_dir_all(&m);
        let write = |p: &str, t: &str| {
            fs::create_dir_all(m.join(p).parent().unwrap()).unwrap();
            fs::write(m.join(p), t).unwrap();
        };
        let entry = |dir: &str, root: &str| {
            format!(
                "title x\nlinux /EFI/Linux/{dir}/vmlinuz\ninitrd /EFI/Linux/{dir}/initrd\n\
                 options root=UUID={root} rw composefs=ab\n"
            )
        };
        for d in ["bootc_composefs-a", "bootc_composefs-b", "bootc_composefs-both", "bootc_composefs-left"] {
            write(&format!("EFI/Linux/{d}/vmlinuz"), "k");
            write(&format!("EFI/Linux/{d}/initrd"), "i");
        }
        write("EFI/BOOT/BOOTX64.EFI", "psboot");
        write("loader/entries/a.conf", &entry("bootc_composefs-a", "A"));
        write("loader/entries/a-both.conf", &entry("bootc_composefs-both", "A"));
        write("loader/entries.staged/a.conf", &entry("bootc_composefs-a", "A"));
        write("loader/entries/b.conf", &entry("bootc_composefs-b", "B"));
        write("loader/entries/b-both.conf", &entry("BOOTC_composefs-both", "B"));
        write("loader/entries/plain.conf", "linux /EFI/Linux/plain\noptions root=UUID=A\n");
        assert_eq!(owned(&m, "A").unwrap().entries.len(), 3);
        drop_owned(&m, "A").unwrap();
        for gone in [
            "EFI/Linux/bootc_composefs-a",
            "EFI/Linux/bootc_composefs-left",
            "loader/entries/a.conf",
            "loader/entries/a-both.conf",
            "loader/entries.staged",
        ] {
            assert!(!m.join(gone).exists(), "{gone}");
        }
        for kept in [
            "EFI/Linux/bootc_composefs-b/initrd",
            "EFI/Linux/bootc_composefs-both/vmlinuz",
            "loader/entries/b.conf",
            "loader/entries/b-both.conf",
            "loader/entries/plain.conf",
        ] {
            assert!(m.join(kept).is_file(), "{kept}");
        }
        assert!(has_loader(&m));
        assert_eq!(owned(&m, "A"), Ok(Owned::default()));
        fs::remove_dir_all(m.join("EFI/BOOT")).unwrap();
        assert!(!has_loader(&m));
        fs::remove_dir_all(&m).unwrap();
    }
}
