//! Whether the method can install an image on a backend, asked before anything is erased: `METHOD backends` says what
//! each backend needs of an image, and an image in an image store has its files here to look in.
use crate::root::Root;
use crate::runtime::Runtime;
use crate::{Res, live, log};
use psboot_formats::cpio;
use psboot_images::oci;
use psboot_squashfs::blob::{Blob, Io, Tar};
use psboot_squashfs::layer::{self, Read};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

/// Before a need's path: in the image's initramfs.
const INITRAMFS: &str = "initramfs:";
/// The initramfs beside the image's kernel.
const INITRAMFS_FILE: &str = "usr/lib/modules/*/initramfs.img";
/// The largest initramfs read, as it is in the image.
const INITRAMFS_MAX: u64 = 512 << 20;

/// A file a backend needs of an image, and what it is.
#[derive(Debug, PartialEq)]
struct Need<'a> {
    path: &'a str,
    what: &'a str,
}

/// `METHOD backends`' lines, `NAME` or `NAME PATH WHAT`: each backend with its needs, in the method's order.
fn parse(text: &str) -> Vec<(&str, Vec<Need<'_>>)> {
    let mut all: Vec<(&str, Vec<Need>)> = vec![];
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (name, need) = l.split_once(' ').unwrap_or((l, ""));
        let i = all.iter().position(|b| b.0 == name).unwrap_or_else(|| {
            all.push((name, vec![]));
            all.len() - 1
        });
        if !need.is_empty() {
            let (path, what) = need.split_once(' ').unwrap_or((need, need));
            all[i].1.push(Need { path, what });
        }
    }
    all
}

/// Refuses `image` on r's backend when the method has no such backend, or the image lacks what it needs. A method of
/// contract 3 does not say, and a registry's image is looked in once it is written ([`check_tree`]).
pub fn check(runtime: &Runtime, image: &str, shared_esp: Option<&str>, r: &Root) -> Res {
    let Some(text) = runtime.backends(shared_esp)? else { return Ok(()) };
    let (all, name) = (parse(&text), r.backend.name());
    let Some((_, needs)) = all.iter().find(|b| b.0 == name) else {
        let has: Vec<_> = all.iter().map(|b| b.0).collect();
        return Err(format!("the installer runtime installs no image on {name}, only on {}", has.join(", ")));
    };
    if needs.is_empty() {
        return Ok(());
    }
    let Some(l) = &r.stored.image else {
        let what: Vec<_> = needs.iter().map(|n| n.what).collect();
        log(&format!("{name} needs {} in the image: looked for once it is written", what.join(" and ")));
        return Ok(());
    };
    log(&format!("looking in {image} for what {name} needs"));
    match lacks(&l.dir, &l.image, needs) {
        Ok(None) => Ok(()),
        Ok(Some(n)) => Err(refusal(&all, image, name, n)),
        Err(e) => {
            log(&format!("{e}: whether {image} has what {name} needs is not known"));
            Ok(())
        }
    }
}

fn refusal(all: &[(&str, Vec<Need>)], image: &str, name: &str, n: &Need) -> String {
    let other = all.iter().find(|b| b.1.is_empty());
    let other = other.map_or(String::new(), |b| format!("; install it on {}", b.0));
    format!("{image} cannot be installed on {name}: it has no {} ({}){other}", n.what, n.path)
}

/// [`check`] for a registry's image, in the tree the method installed from it, before the root counts as installed.
pub fn check_tree(runtime: &Runtime, image: &str, tree: &Path, shared_esp: Option<&str>, r: &Root) -> Res {
    if r.stored.image.is_some() {
        return Ok(());
    }
    let Some(text) = runtime.backends(shared_esp)? else { return Ok(()) };
    let (all, name) = (parse(&text), r.backend.name());
    let needs = all.iter().find(|b| b.0 == name).map_or(&[][..], |b| &b.1);
    match tree_lacks(tree, needs) {
        Ok(None) => Ok(()),
        Ok(Some(n)) => Err(refusal(&all, image, name, n)),
        Err(e) => {
            log(&format!("{e}: whether {image} has what {name} needs is not known"));
            Ok(())
        }
    }
}

/// The first of `needs` that an installed `tree` does not have.
fn tree_lacks<'a>(tree: &Path, needs: &'a [Need<'a>]) -> Res<Option<&'a Need<'a>>> {
    for n in needs {
        let has = match n.path.strip_prefix(INITRAMFS) {
            None => find(tree, n.path).is_some(),
            Some(path) => {
                let f = find(tree, INITRAMFS_FILE).ok_or("no initramfs beside the kernel")?;
                let b = fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                initramfs_has(&b, path).map_err(|e| format!("the initramfs: {e}"))?
            }
        };
        if !has {
            return Ok(Some(n));
        }
    }
    Ok(None)
}

/// A file of `tree` that `pattern` stands for ([`matches`]).
fn find(tree: &Path, pattern: &str) -> Option<PathBuf> {
    let (start, end) = pattern.split_once('*').unwrap_or((pattern, ""));
    if start == pattern {
        return Some(tree.join(pattern)).filter(|p| p.exists());
    }
    let dir = start.rsplit_once('/').map_or("", |d| d.0);
    let below = end.split_once('/').map_or("", |e| e.1);
    let names = fs::read_dir(tree.join(dir)).into_iter().flatten().flatten();
    names
        .map(|e| Path::new(dir).join(e.file_name()).join(below).components().collect::<PathBuf>())
        .find(|p| p.to_str().is_some_and(|p| matches(pattern, p)) && tree.join(p).exists())
        .map(|p| tree.join(p))
}

/// The first of `needs` that `image`, the layout `dir`'s, does not have.
fn lacks<'a>(dir: &Path, image: &oci::Image, needs: &'a [Need<'a>]) -> Res<Option<&'a Need<'a>>> {
    let mut f = Files { needs, found: vec![false; needs.len()], initramfs: BTreeSet::new(), unread: None };
    live::read_layers(dir, image, &mut f)?;
    for (n, found) in needs.iter().zip(f.found) {
        match n.path.starts_with(INITRAMFS) {
            _ if found => {}
            // Without one the image's initramfs is in a UKI, which is not looked in.
            true if f.initramfs.is_empty() => return Err("no initramfs beside the kernel".into()),
            true if f.unread.is_some() => return Err(f.unread.unwrap()),
            _ => return Ok(Some(n)),
        }
    }
    Ok(None)
}

/// What the layers have of `needs`.
struct Files<'a> {
    needs: &'a [Need<'a>],
    found: Vec<bool>,
    /// The initramfs files seen: an upper layer's copy is the image's.
    initramfs: BTreeSet<String>,
    /// Why one was not looked in.
    unread: Option<String>,
}

impl layer::Keep for Files<'_> {
    fn wants(&mut self, p: &str) -> bool {
        for (n, found) in self.needs.iter().zip(&mut self.found) {
            *found |= matches(n.path, p);
        }
        let release = p.strip_prefix("usr/lib/modules/").and_then(|r| r.strip_suffix("/initramfs.img"));
        self.needs.iter().any(|n| n.path.starts_with(INITRAMFS))
            && release.is_some_and(|r| !r.contains('/'))
            && self.initramfs.insert(p.into())
    }

    fn fits(&mut self, size: u64) -> Result<(), String> {
        if size > INITRAMFS_MAX {
            return Err(format!("an initramfs of {} MiB", size >> 20));
        }
        Ok(())
    }

    fn got(&mut self, _: &str, data: Vec<u8>) {
        for (n, found) in self.needs.iter().zip(&mut self.found) {
            let Some(path) = n.path.strip_prefix(INITRAMFS).filter(|_| !*found) else { continue };
            match initramfs_has(&data, path) {
                Ok(has) => *found = has,
                Err(e) => self.unread = Some(format!("the initramfs: {e}")),
            }
        }
    }

    fn room(&mut self) -> Result<(), String> {
        if psboot_registry::CANCEL.load(Ordering::Relaxed) { Err("cancelled".into()) } else { Ok(()) }
    }
}

/// Whether `path` is `pattern`, in which one `*` stands for any characters of a name.
fn matches(pattern: &str, path: &str) -> bool {
    let Some((start, end)) = pattern.split_once('*') else { return pattern == path };
    let between = path.strip_prefix(start).and_then(|p| p.strip_suffix(end));
    between.is_some_and(|b| !b.contains('/'))
}

/// Whether the initramfs `b` has the file `path`: in a cpio archive at its start, or in what is compressed after it.
fn initramfs_has(mut b: &[u8], path: &str) -> Res<bool> {
    while b.starts_with(b"0707") {
        let (entries, rest) = cpio::first(b).map_err(|e| e.to_string())?;
        if entries.iter().any(|e| e.name.trim_start_matches("./") == path) {
            return Ok(true);
        }
        b = &rest[rest.iter().position(|&c| c != 0).unwrap_or(rest.len())..];
    }
    let media = match b {
        [] => return Ok(false),
        [0x1f, 0x8b, ..] => "gzip",
        [0x28, 0xb5, 0x2f, 0xfd, ..] => "zstd",
        _ => return Err("compressed as neither gzip nor zstd".into()),
    };
    // Only a name in the archive ends in a NUL.
    let name = [path.as_bytes(), b"\0"].concat();
    let mut r = Tar::new(media, Blob::new(Io(b)))?;
    let (mut buf, mut have) = (vec![0u8; 256 << 10], 0);
    loop {
        let n = r.read(&mut buf[have..])?;
        if n == 0 {
            return Ok(false);
        }
        have += n;
        if buf[..have].windows(name.len()).any(|w| w == name) {
            return Ok(true);
        }
        let keep = have.min(name.len() - 1);
        buf.copy_within(have - keep..have, 0);
        have = keep;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::Layout;

    /// What psboot-method says for an ESP of its own.
    pub(crate) const NEEDS: &str = "ostree\n\
        composefs usr/lib/systemd/boot/efi/systemd-boot*.efi systemd-boot\n\
        composefs initramfs:usr/lib/bootc/initramfs-setup bootc's initramfs-setup, which mounts the root\n";
    const SETUP: &str = "usr/lib/bootc/initramfs-setup";

    #[test]
    fn needs() {
        let all = parse(NEEDS);
        assert_eq!(all.iter().map(|b| (b.0, b.1.len())).collect::<Vec<_>>(), [("ostree", 0), ("composefs", 2)]);
        assert_eq!(all[1].1[1].path, format!("{INITRAMFS}{SETUP}"));
        assert_eq!(all[1].1[1].what, "bootc's initramfs-setup, which mounts the root");
        assert_eq!(parse("x a/b\n\n"), [("x", vec![Need { path: "a/b", what: "a/b" }])]);

        assert!(matches("a/systemd-boot*.efi", "a/systemd-bootx64.efi") && matches("a/b", "a/b"));
        for p in ["a/systemd-bootx64.efi.signed", "a/systemd-boot/x.efi", "b/systemd-bootx64.efi"] {
            assert!(!matches("a/systemd-boot*.efi", p), "{p}");
        }
        assert!(!matches("aXb*bXc", "aXbXc"));
    }

    fn compressed(tool: &str, b: &[u8]) -> Vec<u8> {
        psboot_test::standin::pipe(&std::env::temp_dir(), tool, &["-c"], b)
    }

    fn cpio_of(names: &[&str], data: &[u8]) -> Vec<u8> {
        cpio::write(names.iter().map(|n| cpio::Entry::new(n, cpio::FILE | 0o755, data))).unwrap()
    }

    #[test]
    fn initramfs_files() {
        // The path as a unit in it has it, no file of that name.
        let without = cpio_of(&["init"], format!("ExecStart=/{SETUP} setup-root\n").as_bytes());
        // Across the reads' ends.
        let far = cpio_of(&["init", SETUP], &vec![b'x'; (256 << 10) - 250]);
        let early = [cpio_of(&["kernel/x86/microcode/GenuineIntel.bin"], b"ucode"), vec![0; 512]].concat();
        for tool in ["gzip", "zstd"] {
            assert_eq!(initramfs_has(&compressed(tool, &far), SETUP), Ok(true), "{tool}");
            assert_eq!(initramfs_has(&[&early[..], &compressed(tool, &far)].concat(), SETUP), Ok(true), "{tool}");
            assert_eq!(initramfs_has(&[&early[..], &compressed(tool, &without)].concat(), SETUP), Ok(false), "{tool}");
        }
        assert_eq!(initramfs_has(&far, SETUP), Ok(true));
        assert_eq!(initramfs_has(&early, SETUP), Ok(false));
        assert!(initramfs_has(&[&early[..], b"\xfd7zXZ\0"].concat(), SETUP).is_err());
    }

    /// A stored image with `files`, its kernel's initramfs a hard link as in a layer made from an ostree commit.
    pub(crate) fn stored(dir: &Path, files: &[(&str, &[u8])]) -> Layout {
        let _ = fs::remove_dir_all(dir);
        for (p, b) in files {
            let p = dir.join("1").join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b).unwrap();
        }
        let ostree = dir.join("1/sysroot/ostree/repo/objects/ab");
        fs::create_dir_all(&ostree).unwrap();
        let initramfs = dir.join("1").join(IMG);
        if initramfs.exists() {
            fs::hard_link(initramfs, ostree.join("img.file")).unwrap();
        }
        let digest = live::tests::layout_of(dir, Some("CONFIG_X=y"), true);
        Layout::standin(dir, &dir.join("layout"), &digest)
    }

    pub(crate) const IMG: &str = "usr/lib/modules/6.9.1/initramfs.img";

    #[test]
    fn what_an_image_lacks() {
        let dir = std::env::temp_dir().join(format!("psboot-install-backends-{}", std::process::id()));
        let boot = ("usr/lib/systemd/boot/efi/systemd-bootx64.efi", &b"MZ"[..]);
        let (with, without) =
            (compressed("zstd", &cpio_of(&[SETUP], b"")), compressed("zstd", &cpio_of(&["init"], b"")));
        let all = parse(NEEDS);
        let lacking = |files: &[(&str, &[u8])]| {
            let l = stored(&dir, files);
            let path = |r: Res<Option<&Need>>| r.map(|n| n.map(|n| n.path.to_string()));
            let r = path(lacks(&l.dir, &l.image, &all[1].1));
            assert_eq!(path(tree_lacks(&dir.join("1"), &all[1].1)), r);
            r
        };
        assert_eq!(lacking(&[boot, (IMG, &with)]), Ok(None));
        assert_eq!(lacking(&[(IMG, &with)]), Ok(Some("usr/lib/systemd/boot/efi/systemd-boot*.efi".into())));
        assert_eq!(lacking(&[boot, (IMG, &without)]), Ok(Some("initramfs:usr/lib/bootc/initramfs-setup".into())));
        assert_eq!(lacking(&[boot]), Err("no initramfs beside the kernel".into()));
        assert!(lacking(&[boot, (IMG, b"\x02!L\x18")]).is_err_and(|e| e.contains("neither gzip nor zstd")));
        fs::remove_dir_all(&dir).unwrap();
    }
}
