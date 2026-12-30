//! What systemd-stub adds to a UKI it starts, which psboot adds to the UKIs it boots: the credentials and
//! extensions beside it as initrds under /.extra, and the SMBIOS OEM strings' kernel arguments.
use crate::chid::Machine;
use psboot_formats::cpio::{self, DIR, FILE};
use psboot_formats::extra::{
    self, CONFEXT, CREDENTIALS, GLOBAL_CONFEXT, GLOBAL_CREDENTIALS, GLOBAL_SYSEXT, SYSEXT, Target,
};
use psboot_formats::smbios;
use psboot_rt::log;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// The SMBIOS table, as the kernel gives it.
pub(crate) const DMI: &str = "/sys/firmware/dmi/tables/DMI";

/// What systemd-stub picks up beside `uki`, an archive per set that has files, each with the PCR it is measured
/// into: `<uki>.extra.d`'s credentials, sysexts and confexts, and its partition's loader/credentials and
/// loader/extensions.
pub fn initrd(uki: &Path) -> Vec<(u32, Vec<u8>)> {
    let own = extra_dir(uki);
    let global = |d: &str| partition(uki).map(|p| p.join("loader").join(d));
    let sets: [(Option<PathBuf>, &str, Option<&str>, &Target); 6] = [
        (Some(own.clone()), ".cred", None, &CREDENTIALS),
        (global("credentials"), ".cred", None, &GLOBAL_CREDENTIALS),
        (Some(own.clone()), ".raw", Some(".confext.raw"), &SYSEXT),
        (global("extensions"), ".raw", Some(".confext.raw"), &GLOBAL_SYSEXT),
        (Some(own), ".confext.raw", None, &CONFEXT),
        (global("extensions"), ".confext.raw", None, &GLOBAL_CONFEXT),
    ];
    // For all of them: the archives, and the initrd they are copied to, are in memory.
    let mut room = psboot_rt::room();
    let mut v = vec![];
    for (dir, suffix, not, t) in sets {
        let files = dir.map(|d| named(&d, suffix, not)).unwrap_or_default();
        match archive(t, &files, &mut room) {
            Ok(b) => v.extend(b.map(|b| (t.pcr, b))),
            Err(e) => log!("{}: not passed on: {e}", t.dir),
        }
    }
    v
}

/// The archive of `files` in `t`'s directory, each file read into its place; None when it has none. A file with more than
/// `room` bytes, or that does not read, is left out; `room` is what is left after it.
fn archive(t: &Target, files: &[(String, PathBuf)], room: &mut u64) -> io::Result<Option<Vec<u8>>> {
    let mut ino = 1;
    let mut b = t.dirs(&mut ino)?;
    let mut any = false;
    for (name, path) in files {
        any |= add(&mut b, path, room, |len| t.file(&mut ino, name, len));
    }
    b.extend(cpio::EMPTY);
    Ok(any.then_some(b))
}

/// Adds the file `path` to the archive `b`, after what `head` has for one of its size; whether it did.
fn add(b: &mut Vec<u8>, path: &Path, room: &mut u64, head: impl FnOnce(u64) -> io::Result<Vec<u8>>) -> bool {
    let at = b.len();
    let read = || {
        let f = psboot_rt::open_file(path, libc::O_NOFOLLOW)?;
        let len = f.metadata()?.len();
        if len > *room {
            return Err(io::Error::other(format!("{} MiB, more than the memory free for it", len >> 20)));
        }
        let h = head(len)?;
        b.reserve_exact(h.len() + len as usize + 3);
        b.extend(h);
        if f.take(len).read_to_end(b)? as u64 != len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        b.resize(b.len().next_multiple_of(4), 0);
        *room -= len;
        Ok(())
    };
    let read = read().inspect_err(|e| log!("{}: left out: {e}", path.display()));
    if read.is_err() {
        b.truncate(at);
    }
    read.is_ok()
}

/// The archives of the files an entry names for its UKI (`extra`), its addons aside, as systemd-boot makes and measures
/// them.
pub fn of_entry(files: &[PathBuf]) -> Vec<(u32, Vec<u8>)> {
    let mut room = psboot_rt::room();
    let mut sets = extra::ENTRY.map(|(_, t, _)| (t, vec![]));
    let mut ino = 1;
    for path in files.iter().filter(|p| !is_addon(p)) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let len = fs::metadata(path).map_or(0, |m| m.len());
        let Some(n) = extra::of_entry(&name, len) else {
            log!("{}: left out: no credential, sysext or confext", path.display());
            continue;
        };
        let (t, b) = &mut sets[n];
        add(b, path, &mut room, |len| Ok([t.dirs(&mut ino)?, t.file(&mut ino, &name, len)?].concat()));
    }
    let some = sets.into_iter().filter(|(_, b)| !b.is_empty());
    some.map(|(t, b)| (t.pcr, [&b, cpio::EMPTY].concat())).collect()
}

fn is_addon(path: &Path) -> bool {
    path.to_string_lossy().to_ascii_lowercase().ends_with(extra::ADDON)
}

/// A UKI's own sections systemd-stub hands the system as files in /.extra, in its order.
const EMBEDDED: [(&str, &str); 4] = [
    (".pcrsig", ".extra/tpm2-pcr-signature.json"),
    (".pcrpkey", ".extra/tpm2-pcr-public-key.pem"),
    (".osrel", ".extra/os-release"),
    (".profile", ".extra/profile"),
];

/// An archive for each of [`EMBEDDED`] that profile `n` of `uki` has, one after the other. None is measured as
/// an archive: the signature of the PCRs is no input to them, the rest is in PCR 11 as sections.
pub fn embedded(uki: &Path, n: u32) -> Vec<u8> {
    let mut v = vec![];
    let Ok(mut f) = psboot_rt::open_file(uki, 0) else { return v };
    for (section, name) in EMBEDDED {
        let b = match crate::uki::section(&mut f, n, section, psboot_rt::room().min(u32::MAX.into())) {
            Ok(Some(b)) => b,
            Ok(None) => continue,
            Err(e) => {
                log!("{}: {section} not passed on: {e}", uki.display());
                continue;
            }
        };
        let entries = [cpio::Entry::new(".extra", DIR | 0o555, &[]), cpio::Entry::new(name, FILE | 0o444, &b)];
        match cpio::write(entries) {
            Ok(a) => v.extend(a),
            Err(e) => log!("{name}: not passed on: {e}"),
        }
    }
    v
}

/// What the addons beside a UKI bring, each list in the order systemd-stub loads them.
#[derive(Default, PartialEq, Debug)]
pub struct Addons {
    /// Their command lines, joined: for the end of the UKI's, before the SMBIOS one.
    pub cmdline: String,
    /// DeviceTrees: the last is the one installed.
    pub trees: Vec<Vec<u8>>,
    /// Microcode: for the front of the initrd, the last first.
    pub ucode: Vec<Vec<u8>>,
    /// Initrds: for its end.
    pub initrds: Vec<Vec<u8>>,
}

impl Addons {
    pub fn is_empty(&self) -> bool {
        *self == Addons::default()
    }
}

/// systemd-stub's addons for profile `n` of `uki`: `*.addon.efi` in its partition's loader/addons, then in
/// `<uki>.extra.d`, by name, then those of its entry's `given`. Left out: one `trusted` refuses (the firmware loads none Secure Boot does not
/// trust), a UKI, one for another kernel release (.uname) than the UKI's. Their DeviceTrees are for `machine`.
pub fn addons(
    uki: &Path,
    n: u32,
    given: &[PathBuf],
    machine: &Machine,
    trusted: &dyn Fn(&Path, &[u8]) -> bool,
) -> Addons {
    let mut a = Addons::default();
    let uname = psboot_rt::open_file(uki, 0).and_then(|mut f| crate::uki::section(&mut f, n, ".uname", 1 << 16));
    let uname = uname.ok().flatten().map(|u| String::from_utf8_lossy(&u).trim_end_matches('\0').trim().to_string());
    let mut cmdline = vec![];
    // For both directories: what they bring is in memory together.
    let mut room = psboot_rt::room();
    let dirs = partition(uki).map(|p| p.join("loader/addons")).into_iter().chain([extra_dir(uki)]);
    let mut given: Vec<_> = given.iter().filter(|p| is_addon(p)).map(|p| (name_of(p), p.clone())).collect();
    given.sort_by(|a, b| a.0.cmp(&b.0));
    given.dedup_by(|a, b| a.0 == b.0);
    for files in dirs.map(|d| named(&d, extra::ADDON, None)).chain([given]) {
        for (path, b) in picked(files, &mut room) {
            if !name_of(&path).is_ascii() || !trusted(&path, &b) {
                continue;
            }
            let x = match crate::uki::addon(&b, machine) {
                Ok(x) => x,
                Err(e) => {
                    log!("{}: left out: {e}", path.display());
                    continue;
                }
            };
            if uname.is_some() && x.uname.is_some() && x.uname != uname {
                log!("{}: left out: for kernel {}", path.display(), x.uname.unwrap_or_default());
                continue;
            }
            cmdline.extend(x.cmdline.map(|c| mangle(&c)));
            a.trees.extend(x.dtb);
            a.ucode.extend(x.ucode);
            a.initrds.extend(x.initrd);
        }
    }
    a.cmdline = mangle(&cmdline.join(" "));
    a
}

/// A command line as systemd-stub takes one: without white space or control characters at its ends, those
/// inside it spaces.
fn mangle(s: &str) -> String {
    let space = |c: char| c <= ' ' || c == '\x7f';
    s.trim_matches(space).chars().map(|c| if space(c) { ' ' } else { c }).collect()
}

/// The partition `uki` is on: what its EFI directory is in.
fn partition(uki: &Path) -> Option<&Path> {
    uki.ancestors().find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("EFI"))).and_then(Path::parent)
}

/// `<uki>.extra.d`, of the name without a boot counter (`+3-0`).
fn extra_dir(uki: &Path) -> PathBuf {
    let name = psboot_formats::bls::counter(&uki.file_name().unwrap_or_default().to_string_lossy()).0;
    uki.with_file_name(format!("{name}.extra.d"))
}

/// The files of `dir` named `*<suffix>` but not `*<not>`, by name, hidden ones aside. Not through a link: the UKI's
/// path has none ([`crate::rooted::real`]), so one in `dir`'s may lead out of its root.
fn named(dir: &Path, suffix: &str, not: Option<&str>) -> Vec<(String, PathBuf)> {
    if dir.canonicalize().ok().as_deref() != Some(dir) {
        return vec![];
    }
    let mut v: Vec<_> = psboot_rt::listed(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok().map(|n| (n, e.path())))
        .filter(|(n, p)| {
            let lower = n.to_ascii_lowercase();
            lower.ends_with(suffix) && not.is_none_or(|x| !lower.ends_with(x)) && p.is_file()
        })
        .collect();
    v.sort();
    v
}

fn name_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// `files` with their bytes. One with more than `room`, or that does not read, is left out; `room` is what is left
/// after them.
fn picked(files: Vec<(String, PathBuf)>, room: &mut u64) -> Vec<(PathBuf, Vec<u8>)> {
    let mut read = |(_, p): (String, PathBuf)| {
        let b = psboot_rt::read_file(&p, (*room).min(u32::MAX.into()))
            .inspect_err(|e| log!("{}: left out: {e}", p.display()))
            .ok()?;
        *room -= b.len() as u64;
        Some((p, b))
    };
    files.into_iter().filter_map(&mut read).collect()
}

/// The machine's SMBIOS OEM string io.systemd.stub.kernel-cmdline-extra=, for the end of a UKI's command line.
pub fn smbios_cmdline() -> Option<String> {
    let t = fs::read(DMI).ok()?;
    oem_string(&t, "io.systemd.stub.kernel-cmdline-extra=").map(|s| mangle(&s)).filter(|s| !s.is_empty())
}

/// The machine's SMBIOS OEM string io.systemd.boot.loglevel=, systemd-boot's log level before loader.conf's.
pub fn smbios_loglevel() -> Option<String> {
    oem_string(&fs::read(DMI).ok()?, "io.systemd.boot.loglevel=")
}

/// The SMBIOS structures systemd-boot measures into PCR 1 ([`smbios::measured`]).
pub fn smbios_measured() -> Vec<Vec<u8>> {
    fs::read(DMI).map(|t| smbios::measured(&t)).unwrap_or_default()
}

/// The first of [`smbios::oem_strings`].
fn oem_string(t: &[u8], prefix: &str) -> Option<String> {
    smbios::oem_strings(t, prefix).next().map(crate::uki::decoded)
}

/// Whether this is a virtual machine, as systemd-boot tells: the CPU says it runs under a hypervisor, or
/// SMBIOS does.
pub fn virtual_machine() -> bool {
    let cpu = fs::read_to_string("/proc/cpuinfo")
        .is_ok_and(|c| c.lines().any(|l| l.starts_with("flags") && l.split_whitespace().any(|f| f == "hypervisor")));
    cpu || fs::read(DMI).is_ok_and(|t| smbios::virtual_machine(&t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addons_share_the_room() {
        let d = std::env::temp_dir().join(format!("psboot-addons-room-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let d = d.canonicalize().unwrap();
        for (n, len) in [("a", 6), ("b", 5), ("c", 4)] {
            fs::write(d.join(format!("{n}.addon.efi")), vec![0; len]).unwrap();
        }
        let mut room = 10;
        let all = named(&d, ".addon.efi", None);
        let names: Vec<_> = picked(all, &mut room).iter().map(|(p, _)| name_of(p)).collect();
        assert_eq!((names, room), (vec!["a.addon.efi".to_string(), "c.addon.efi".into()], 0));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn beside_a_uki() {
        let d = std::env::temp_dir().join(format!("psboot-extras-{}", std::process::id()));
        let own = d.join("EFI/Linux/fedora.efi.extra.d");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(d.join("loader/credentials")).unwrap();
        fs::create_dir_all(d.join("loader/extensions")).unwrap();
        for (f, data) in [
            ("EFI/Linux/fedora.efi.extra.d/b.cred", "B"),
            ("EFI/Linux/fedora.efi.extra.d/a.cred", "A"),
            ("EFI/Linux/fedora.efi.extra.d/tools.sysext.raw", "S"),
            ("EFI/Linux/fedora.efi.extra.d/etc.confext.raw", "C"),
            ("EFI/Linux/fedora.efi.extra.d/notes.txt", "-"),
            ("loader/credentials/g.cred", "G"),
            ("loader/extensions/old.raw", "O"),
        ] {
            fs::write(d.join(f), data).unwrap();
        }
        let sets = initrd(&d.join("EFI/Linux/fedora+2-1.efi"));
        let got: Vec<_> = sets
            .iter()
            .map(|(pcr, b)| {
                let e = cpio::read(b).unwrap();
                (*pcr, e.iter().map(|e| (e.name.to_string(), e.mode, String::from_utf8_lossy(e.data).into())).collect())
            })
            .collect();
        let set = |pcr, dir: &str, dir_mode, files: &[(&str, u32, &str)]| {
            let head = [(".extra", DIR | 0o555, ""), (dir, DIR | dir_mode, "")];
            let all = head.iter().chain(files).map(|&(n, m, d)| (n.to_string(), m, d.to_string()));
            (pcr, all.collect::<Vec<(String, u32, String)>>())
        };
        let want = [
            set(
                12,
                ".extra/credentials",
                0o500,
                &[(".extra/credentials/a.cred", FILE | 0o400, "A"), (".extra/credentials/b.cred", FILE | 0o400, "B")],
            ),
            set(12, ".extra/global_credentials", 0o500, &[(".extra/global_credentials/g.cred", FILE | 0o400, "G")]),
            set(13, ".extra/sysext", 0o555, &[(".extra/sysext/tools.sysext.raw", FILE | 0o444, "S")]),
            set(13, ".extra/global_sysext", 0o555, &[(".extra/global_sysext/old.raw", FILE | 0o444, "O")]),
            set(12, ".extra/confext", 0o555, &[(".extra/confext/etc.confext.raw", FILE | 0o444, "C")]),
        ];
        assert_eq!(got, want);
        assert!(!initrd(&d.join("EFI/Linux/other.efi")).is_empty(), "the global ones");
        fs::remove_dir_all(d.join("loader")).unwrap();
        // Not through a link, which may lead out of the root.
        std::os::unix::fs::symlink(&own, d.join("EFI/Linux/other.efi.extra.d")).unwrap();
        std::os::unix::fs::symlink(d.join("EFI/Linux"), d.join("loader")).unwrap();
        fs::create_dir_all(d.join("EFI/Linux/credentials")).unwrap();
        fs::write(d.join("EFI/Linux/credentials/g.cred"), "G").unwrap();
        assert!(initrd(&d.join("EFI/Linux/other.efi")).is_empty());
        fs::remove_file(d.join("loader")).unwrap();
        assert!(initrd(&d.join("EFI/Linux/other.efi")).is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_archive_as_cpio_writes_it() {
        let d = std::env::temp_dir().join(format!("psboot-extras-archive-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let files = [("a", "12345"), ("b", ""), ("c", "123")].map(|(n, data)| {
            fs::write(d.join(n), data).unwrap();
            (n.to_string(), d.join(n))
        });
        let want = |files: &[(&str, &[u8])]| {
            let dirs = [(".extra", 0o555), (CREDENTIALS.dir, 0o500)];
            let dirs = dirs.map(|(n, m)| cpio::Entry::new(n, DIR | m, &[]));
            let files = files.iter().map(|(n, data)| cpio::Entry::new(n, FILE | 0o400, data));
            Some(cpio::write(dirs.into_iter().chain(files)).unwrap())
        };
        let of = |mut room| archive(&CREDENTIALS, &files, &mut room).unwrap();
        let (a, b, c) = (".extra/credentials/a", ".extra/credentials/b", ".extra/credentials/c");
        assert_eq!(of(8), want(&[(a, b"12345"), (b, b""), (c, b"123")]));
        assert_eq!(of(7), want(&[(a, b"12345"), (b, b"")]), "the room is for all of them");
        assert_eq!(archive(&CREDENTIALS, &[], &mut 8).unwrap(), None);
        fs::remove_dir_all(d).unwrap();
    }

    /// Each file after its directories, the inodes counted in the entry's order, as systemd-boot packs them.
    #[test]
    fn an_entrys_archives() {
        let d = std::env::temp_dir().join(format!("psboot-extras-entry-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let names = ["a.cred", "x.confext.raw", "b.cred", "empty.cred", "z.addon.efi", "notes.txt", "gone.cred"];
        let files = names.map(|n| d.join(n));
        files[..6].iter().for_each(|f| fs::write(f, if f.ends_with("empty.cred") { "" } else { "12345" }).unwrap());
        let sets = of_entry(&files);
        let inodes = |b: &[u8]| {
            let mut at: Vec<_> = b.windows(6).enumerate().filter(|(_, w)| w == b"070701").map(|(i, _)| i).collect();
            at.pop();
            at.into_iter()
                .map(|i| String::from_utf8_lossy(&b[i + 12..i + 14]).into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let got: Vec<_> = sets.iter().map(|(pcr, b)| (*pcr, cpio::read(b).unwrap().len(), inodes(b))).collect();
        assert_eq!(got, [(12, 6, "01 02 03 07 08 09".into()), (12, 3, "04 05 06".into())]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn addons_and_own_sections() {
        let d = std::env::temp_dir().join(format!("psboot-addons-{}", std::process::id()));
        let fake = |parts: &[(&str, &[u8])], to: &str| {
            let (p, to) = (crate::uki::tests::fake(&d, parts), d.join(to));
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::rename(p, to).unwrap();
        };
        fs::create_dir_all(&d).unwrap();
        fake(&[(".linux", b"K"), (".uname", b"6.1\0"), (".pcrsig", b"{}"), (".osrel", b"ID=x\n")], "EFI/Linux/a+3.efi");
        fake(&[(".cmdline", b"g=2\0"), (".ucode", b"U2")], "loader/addons/b.addon.efi");
        fake(&[(".cmdline", b" g=1\tx \0"), (".ucode", b"U1"), (".initrd", b"I1")], "loader/addons/A.ADDON.EFI");
        let own = "EFI/Linux/a.efi.extra.d";
        fake(&[(".cmdline", b"own=1\0"), (".dtb", b"DT"), (".uname", b"6.1\0")], &format!("{own}/z.addon.efi"));
        // Left out: for another kernel, refused, a UKI, hidden, not an addon by name, without a section of use.
        fake(&[(".cmdline", b"other=1\0"), (".uname", b"6.2\0")], &format!("{own}/other.addon.efi"));
        fake(&[(".cmdline", b"no=1\0")], &format!("{own}/refused.addon.efi"));
        fake(&[(".linux", b"K"), (".cmdline", b"uki=1\0")], &format!("{own}/uki.addon.efi"));
        fake(&[(".cmdline", b"hidden=1\0")], &format!("{own}/.hidden.addon.efi"));
        fake(&[(".cmdline", b"efi=1\0")], &format!("{own}/plain.efi"));
        fake(&[(".sbat", b"sbat")], &format!("{own}/empty.addon.efi"));
        let uki = d.join("EFI/Linux/a+3.efi");
        let a = addons(&uki, 0, &[], &Machine::Ids(vec![]), &|p, _| !p.ends_with("refused.addon.efi"));
        let want = Addons {
            cmdline: "g=1 x g=2 own=1".into(),
            trees: vec![b"DT".to_vec()],
            ucode: vec![b"U1".to_vec(), b"U2".to_vec()],
            initrds: vec![b"I1".to_vec()],
        };
        assert_eq!(a, want);
        assert!(
            !a.is_empty()
                && addons(&d.join("EFI/Linux/none.efi"), 0, &[], &Machine::Ids(vec![]), &|_, _| false).is_empty()
        );
        let b = embedded(&uki, 0);
        let e: Vec<_> = cpio::read(&b).unwrap().iter().map(|e| (e.name.to_string(), e.mode, e.data.to_vec())).collect();
        let dir = (".extra".to_string(), DIR | 0o555, vec![]);
        let sig = (".extra/tpm2-pcr-signature.json".to_string(), FILE | 0o444, b"{}".to_vec());
        let rel = (".extra/os-release".to_string(), FILE | 0o444, b"ID=x\n".to_vec());
        assert_eq!(e, [dir.clone(), sig, dir, rel]);
        assert!(embedded(&d.join("EFI/Linux/none.efi"), 0).is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn oem_strings() {
        let mut t = vec![1, 4, 0, 0, b'x', 0, 0];
        t.extend([11, 5, 1, 0, 2]);
        t.extend(b"other=1\0io.systemd.stub.kernel-cmdline-extra=quiet a=b\0\0");
        t.extend([127, 4, 2, 0, 0, 0]);
        assert_eq!(oem_string(&t, "io.systemd.stub.kernel-cmdline-extra=").as_deref(), Some("quiet a=b"));
        assert_eq!(oem_string(&t, "none="), None);
        assert_eq!(oem_string(b"\x0b\x04\0\0x=\xc3\xa9\xff\xf0\x9f\x98\xba!\0\0", "x=").as_deref(), Some("\u{e9}!"));
        assert_eq!(oem_string(&t[..9], "x"), None);
        assert!(!smbios::virtual_machine(&t));
        assert_eq!(
            smbios::measured(&t),
            [
                b"\x01\x04\0\0x\0\0".to_vec(),
                b"\x0b\x05\x01\x00\x02other=1\0io.systemd.stub.kernel-cmdline-extra=quiet a=b\0\0".to_vec()
            ]
        );
        let mut one = vec![1u8, 0x19];
        one.extend([7; 0x17]);
        one.extend([0, 0]);
        assert_eq!(smbios::measured(&one)[0][0x18], 0);
        let mut v = vec![0u8, 0x14];
        v.extend([0; 0x11]);
        v.push(1 << 4);
        v.extend([0, 0]);
        assert!(smbios::virtual_machine(&v));
    }
}
