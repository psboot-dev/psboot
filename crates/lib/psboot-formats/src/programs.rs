//! The EFI programs that psboot offers without an entry file: those systemd-boot has, and the boot loaders left over
//! ([`loaders`]). Their ids, and their files by their paths from the top.
use crate::bls::{ARCH, UKI_DIRS, walk};
use crate::io;
use crate::uki::{self, Source};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// macOS' loader.
pub const OSX: &str = "auto-osx";
/// The EFI shell beside the boot loader, [`shell`].
pub const SHELL: &str = "auto-efi-shell";
/// The loader for removable media beside it, [`removable`], when it is [`another`].
pub const REMOVABLE: &str = "auto-efi-default";
const DEFAULT_LOADER: &str = "EFI Default Loader";

/// Their titles and icons in the menu.
pub fn shown(id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        OSX => Some(("macOS", "macos")),
        SHELL => Some(("EFI Shell", "efi-shell")),
        REMOVABLE => Some((DEFAULT_LOADER, "disk")),
        _ => None,
    }
}

pub fn shell() -> String {
    format!("shell{ARCH}.efi")
}

pub fn removable() -> String {
    format!("EFI/BOOT/BOOT{ARCH}.efi")
}

/// Whether `path` is one that psboot has an entry for where it is to have one.
pub fn found(path: &str) -> bool {
    let path = path.trim_start_matches('/');
    [WINDOWS, &shell(), &removable()].iter().any(|p| path.eq_ignore_ascii_case(p))
}

/// Whether [`removable`] is neither what `started` psboot, by its paths as the firmware names them, nor psboot itself,
/// nor shim before it.
pub fn another<'a>(started: impl IntoIterator<Item = &'a str>, is_psboot: impl Fn(&str) -> bool) -> bool {
    let file = removable();
    !started.into_iter().any(|s| plain(s) == plain(&file))
        && !is_psboot(&file)
        && !is_psboot(&format!("EFI/BOOT/grub{ARCH}.efi"))
}

/// Windows' boot loader.
pub const WINDOWS: &str = "EFI/Microsoft/Boot/bootmgfw.efi";
/// The [`loaders`] that are looked for without a boot option of the firmware's too: id, title, icon and file.
const KNOWN: [(&str, &str, &str, &str); 1] = [("auto-windows", "Windows", "windows", WINDOWS)];

/// A boot loader that psboot has no entries of: the firmware starts it, after a restart.
#[derive(Clone, Debug, PartialEq)]
pub struct Loader {
    /// systemd-boot's where it has one; else `auto-`, by which `bootctl` takes it for no entry file's, and its path.
    pub id: String,
    pub title: String,
    /// The name of its icon: its directory's, as rEFInd goes by.
    pub icon: String,
    pub file: String,
}

/// `path` as the firmware or an entry names it, from the top, to compare.
fn plain(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches('/').to_lowercase()
}

impl Loader {
    fn new(file: &str, title: &str) -> Loader {
        let file = file.replace('\\', "/").trim_start_matches('/').to_string();
        // What systemd takes in an id.
        let not_in_id = |c: char| !c.is_ascii_alphanumeric() && !"+-_.@".contains(c);
        let dir = file.rsplit('/').nth(1).unwrap_or_default();
        Loader {
            id: format!("auto-{}", file.to_lowercase().replace(not_in_id, "-")),
            title: if title.trim().is_empty() { file.clone() } else { title.into() },
            icon: dir.to_lowercase(),
            file,
        }
    }
}

/// Which boot loader an EFI program is.
#[derive(PartialEq)]
enum Kind {
    /// It starts the `grub<arch>.efi` beside it, whatever that is.
    Shim,
    /// psboot, or one whose configuration psboot reads; or fwupd's, which only fwupd starts.
    Handled,
    Other,
}

fn kind(f: &mut impl Source) -> io::Result<Kind> {
    let all = uki::sections(f)?;
    let mut text = |name| all.iter().find(|s| s.name == name).and_then(|s| uki::text(f, s).ok()).unwrap_or_default();
    let magic = text(".sdmagic");
    // "#### LoaderInfo: <name> <version> ####", which bootctl looks for in psboot-stub: not a second time here.
    let info = magic.split(' ').nth(2).unwrap_or_default();
    // `mods` are GRUB's modules, in one older than SBAT.
    if ["psboot", "systemd-boot"].iter().any(|l| info.starts_with(l)) || all.iter().any(|s| s.name == "mods") {
        return Ok(Kind::Handled);
    }
    let sbat = text(".sbat");
    let is = |names: &[&str]| sbat.lines().any(|l| names.contains(&l.split([',', '.']).next().unwrap_or_default()));
    Ok(match () {
        _ if is(&["shim"]) || all.iter().any(|s| s.name == ".vendor_") => Kind::Shim,
        _ if is(&["grub", "systemd-boot", "fwupd-efi"]) => Kind::Handled,
        _ => Kind::Other,
    })
}

/// The boot loaders on a partition, psboot's `own` or another, that nothing in psboot's menu stands for: the known ones,
/// those of the firmware's boot `options` there (file, description), and the one for removable media, which psboot's own
/// has as [`REMOVABLE`]. `open` gives a file and its size; `boots`: an entry boots it; `limines`: there are entries
/// of a Limine configuration, so that Limine is none of them.
pub fn loaders<F: Source>(
    own: bool,
    options: impl IntoIterator<Item = (String, String)>,
    open: impl Fn(&str) -> Option<(F, u64)>,
    boots: impl Fn(&str) -> bool,
    limines: impl Fn() -> bool,
) -> Vec<Loader> {
    let kind = |f: &mut F| match kind(f)? {
        Kind::Other if limines() && walk::is_limine(f)?[0] => Ok(Kind::Handled),
        k => io::Result::Ok(k),
    };
    let known =
        KNOWN.map(|(id, title, icon, file)| Loader { id: id.into(), icon: icon.into(), ..Loader::new(file, title) });
    let options = options.into_iter().map(|(file, desc)| Loader::new(&file, &desc));
    let default = plain(&removable());
    let last = (!own).then(|| Loader { icon: "disk".into(), ..Loader::new(&removable(), DEFAULT_LOADER) });
    let mut found: Vec<(Loader, u64)> = vec![];
    for l in known.into_iter().chain(options.filter(|l| plain(&l.file) != default)).chain(last) {
        let file = plain(&l.file);
        let uki = UKI_DIRS.iter().any(|d| file.strip_prefix(&d.to_lowercase()).is_some_and(|f| f.starts_with('/')));
        if uki || boots(&l.file) || found.iter().any(|(f, _)| plain(&f.file) == file) {
            continue;
        }
        let Some((mut f, size)) = open(&l.file) else { continue };
        // What a system's setup made the default one is a copy of its own.
        if file == default && found.iter().any(|(_, n)| *n == size) {
            continue;
        }
        let kind = match kind(&mut f) {
            Ok(Kind::Shim) => {
                let dir = l.file.rsplit_once('/').map_or("", |(dir, _)| dir);
                open(&format!("{dir}/grub{ARCH}.efi")).and_then(|(mut f, _)| kind(&mut f).ok())
            }
            k => k.ok(),
        };
        if kind == Some(Kind::Other) {
            found.push((l, size));
        }
    }
    found.into_iter().map(|(l, _)| l).collect()
}

/// Whether two paths are of one file.
pub fn same(a: &str, b: &str) -> bool {
    plain(a) == plain(b)
}

/// Gives the second and later ones of an id a number: `auto-windows-2`.
pub fn number<'a>(all: impl IntoIterator<Item = &'a mut String>) {
    let mut seen: Vec<String> = vec![];
    for id in all {
        seen.push(id.clone());
        let n = seen.iter().filter(|s| *s == id).count();
        if n > 1 {
            *id += &format!("-{n}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PE file with these sections.
    fn pe(sections: &[(&str, &str)]) -> Vec<u8> {
        let mut b = vec![0; 64];
        b[..2].copy_from_slice(b"MZ");
        b[0x3c] = 64;
        b.extend(b"PE\0\0");
        b.extend([0x64, 0x86, sections.len() as u8, 0]);
        b.extend([0; 12]);
        b.extend([0, 0, 0, 0]);
        let data = b.len() + 40 * sections.len();
        let (mut table, mut texts) = (vec![], vec![]);
        for (name, text) in sections {
            let mut s = [0; 40];
            s[..name.len()].copy_from_slice(name.as_bytes());
            for (at, v) in [(8, text.len()), (16, text.len()), (20, data + texts.len())] {
                s[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
            }
            table.extend(s);
            texts.extend(text.bytes());
        }
        b.extend(table);
        b.extend(texts);
        b
    }

    #[test]
    fn what_is_left_over() {
        let sbat = |name: &str| pe(&[(".sbat", &format!("sbat,1,SBAT Version\n{name},1,x\n{name}.fedora,1,x\n"))]);
        let magic = |info: &str| pe(&[(".sdmagic", &format!("#### LoaderInfo: {info} 1 ####"))]);
        let second = |dir: &str| format!("{dir}/grub{ARCH}.efi");
        let files = [
            (WINDOWS.into(), pe(&[(".text", "windows")])),
            ("EFI/refind/shim.efi".into(), sbat("shim")),
            (second("EFI/refind"), pe(&[(".text", "refind")])),
            ("EFI/fedora/shim.efi".into(), sbat("shim")),
            (second("EFI/fedora"), sbat("grub")),
            ("EFI/debian/grub.efi".into(), pe(&[("mods", "")])),
            ("EFI/systemd/systemd-boot.efi".into(), magic("systemd-boot")),
            ("EFI/psboot/psboot.efi".into(), magic("psboot")),
            ("EFI/fedora/fwupd.efi".into(), sbat("fwupd-efi")),
            ("EFI/Linux/a.efi".into(), magic("systemd-stub")),
            ("vmlinuz".into(), pe(&[])),
            ("vmlinuz-lts".into(), pe(&[])),
            ("not.efi".into(), b"#!/bin/sh".to_vec()),
            (removable(), pe(&[(".text", "windows")])),
        ];
        let open = |f: &str| {
            let b = &files.iter().find(|(name, _)| same(name, f))?.1;
            Some((std::io::Cursor::new(b.clone()), b.len() as u64))
        };
        let first = files.iter().filter(|(f, _)| !f.contains(ARCH));
        let options = first.map(|(f, _)| (format!("\\{}", f.replace('/', "\\").to_uppercase()), format!("the {f}")));
        let options: Vec<_> = options.chain([("\\gone.efi".into(), "gone".into())]).collect();
        let ids = |own, options: &[(String, String)]| -> Vec<(String, String)> {
            let boots = |f: &str| same(f, "/vmlinuz-lts");
            loaders(own, options.to_vec(), open, boots, || false).into_iter().map(|l| (l.id, l.title)).collect()
        };
        let s = |id: &str, title: &str| (id.to_string(), title.to_string());
        let all = [
            s("auto-windows", "Windows"),
            s("auto-efi-refind-shim.efi", "the EFI/refind/shim.efi"),
            s("auto-vmlinuz", "the vmlinuz"),
        ];
        // The default loader is a copy of Windows'.
        assert_eq!(ids(false, &options), all);
        assert_eq!(ids(true, &[]), all[..1]);
        let stick = |f: &str| same(f, &removable()).then(|| (std::io::Cursor::new(pe(&[])), 1));
        let one = loaders(false, [], stick, |_| false, || true);
        assert_eq!((one.len(), &one[0].title[..], &one[0].icon[..]), (1, DEFAULT_LOADER, "disk"));
        assert!(loaders(true, [], stick, |_| false, || true).is_empty());
        // Limine is left over where no entry is from its configuration.
        let limine = |_: &str| Some((std::io::Cursor::new(pe(&[(".data", "++CONFIG_B2SUM_SIGNATURE++")])), 1));
        assert_eq!([false, true].map(|has| loaders(false, [], limine, |f| same(f, WINDOWS), || has).len()), [1, 0]);
    }

    #[test]
    fn ids_that_repeat() {
        let mut all = [Loader::new("\\EFI\\a b\\ü.efi", ""), Loader::new("/x.efi", "X"), Loader::new("x.efi", "Y")];
        number(all.iter_mut().map(|l| &mut l.id));
        assert_eq!(all.each_ref().map(|l| &l.id[..]), ["auto-efi-a-b--.efi", "auto-x.efi", "auto-x.efi-2"]);
        assert_eq!((&all[0].title[..], &all[0].icon[..]), ("EFI/a b/ü.efi", "a b"));
    }

    #[test]
    fn another_loader_for_removable_media() {
        let upper = format!("\\EFI\\BOOT\\BOOT{}.EFI", ARCH.to_uppercase());
        assert!(another(["\\EFI\\Linux\\psboot.efi"], |_| false) && !another([&upper[..]], |_| false));
        assert!(!another([], |p| p == removable()) && !another([], |p| p.contains("/grub")));
    }
}
