//! `psbootctl update`: the psboot on an ESP, and what comes with it, made a newer one.
use crate::{
    Opts, REMOVABLE, Result, comes_with, esp, given_esp, held, linux_with, loader_of, m1n1, put, read, refresh_self,
    source, whole,
};
use psboot_blk::{mounts::mount_of, probe::probe, root::Disks, root::Sysfs};
use psboot_core::{home, version};
use psboot_formats::pe;
use psboot_formats::uki::LINUX;
use std::fs;
use std::io::Cursor;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// U-Boot's shim, where psboot starts from it (psboot.efi beside it on the PS5, kernel-only boards).
const SHIM: &str = "psboot/uboot-shim";
/// m1n1's second stage with U-Boot in it, which starts psboot on a Mac: beside psboot.efi, and on the ESP.
const M1N1: [&str; 2] = ["boot.bin", "m1n1/boot.bin"];
/// The psboot.efi before the one beside it.
pub const BEFORE: &str = "psboot.efi.old";

/// [`LINUX`] before the one beside it.
pub fn linux_before(esp: &Path) -> PathBuf {
    esp.join(format!("{LINUX}.old"))
}

/// psboot's copies on the ESP.
pub fn copies(esp: &Path) -> Vec<PathBuf> {
    [crate::OWN, REMOVABLE]
        .iter()
        .map(|r| esp.join(r))
        .filter(|p| fs::read(p).is_ok_and(|b| loader_of(&b) == Some("psboot")))
        .collect()
}

/// What updates the psboot on an ESP; false where there is none.
type On<'a> = dyn Fn(&Path) -> Result<bool> + 'a;

pub fn update(o: &Opts, given: Option<&str>) -> Result {
    let (src, data) = source(given)?;
    let found = esp(o);
    let started = match given_esp(o) {
        Some(_) => None,
        None => home::started_from().or_else(|| found.is_err().then(on_root_disk).flatten()),
    };
    // An error of the outer Result: the ESP is not to be had.
    let on_started = |dev: &Path, on: &On| match found.as_ref().ok().filter(|e| is_on(e, dev)) {
        Some(e) => Ok(on(e)),
        None => crate::count::on_dev(dev, true, |top| Ok(on(top))),
    };
    let on_started = started.as_ref().map(|dev| move |on: &On| on_started(dev, on));
    update_first(o, on_started, &found, &|top| {
        if copies(top).is_empty() {
            return Ok(false);
        }
        update_on(top, &src, &data, &space(top)?, o.graceful)?;
        keep_logo(top);
        Ok(true)
    })
}

/// The system's logo on `esp` for psboot's menu, where that can be written.
pub fn keep_logo(esp: &Path) {
    if let Ok(s) = space(esp)
        && !s.read_only
    {
        crate::logo::keep(esp);
    }
}

/// The ESP with psboot on the disk of the system's root (/sysroot, an image's), for one that mounts none, where psboot
/// was started from elsewhere: a PS5's from /data.
fn on_root_disk() -> Option<PathBuf> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let root = fs::canonicalize(mount_of(&mountinfo, "/sysroot")?.dev).ok()?;
    let has = |top: &Path| Ok(!copies(top).is_empty());
    let fat = |d: &Path| probe(d).is_some_and(|f| f.kind == "vfat");
    Sysfs.colocated(&root, &|d| fat(d) && crate::count::on_dev(d, false, has) == Ok(true))
}

/// The ESP psboot was started from, else the one that is mounted: another system's may be, and have a psboot too.
fn update_first(
    o: &Opts,
    started: Option<impl FnOnce(&On) -> Result<Result<bool>>>,
    mounted: &Result<PathBuf>,
    on: &On,
) -> Result {
    if let Some(started) = started {
        match started(on) {
            Ok(done) => {
                if done? {
                    return Ok(());
                }
            }
            Err(e) => return not_now(o.graceful, e),
        }
    }
    let why = match mounted {
        Ok(e) if on(e)? => return Ok(()),
        Ok(e) if o.graceful => format!("psboot is not on {}", e.display()),
        Ok(e) => format!("psboot is not on {}: psbootctl install", e.display()),
        Err(e) => e.clone(),
    };
    not_now(o.graceful, why)
}

fn not_now(graceful: bool, why: String) -> Result {
    if !graceful {
        return Err(why);
    }
    println!("{why}: nothing updated");
    Ok(())
}

/// Whether `dir` is on the file system of the device `dev`.
pub fn is_on(dir: &Path, dev: &Path) -> bool {
    fs::metadata(dir).is_ok_and(|d| fs::metadata(dev).is_ok_and(|m| m.rdev() == d.dev()))
}

/// What a file system has free, in bytes, and its block's size.
struct Space {
    free: u64,
    block: u64,
    read_only: bool,
}

fn space(p: &Path) -> Result<Space> {
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return Err(format!("{}: {}", p.display(), std::io::Error::last_os_error()));
    }
    let block = (s.f_frsize as u64).max(1);
    Ok(Space { free: s.f_bavail as u64 * block, block, read_only: s.f_flag & libc::ST_RDONLY != 0 })
}

/// A file to write, and what to say then.
struct File {
    to: PathBuf,
    data: Vec<u8>,
    said: String,
    /// Left out where there is no room for it.
    spare: bool,
}

impl File {
    fn new(to: PathBuf, data: Vec<u8>, said: String) -> File {
        File { to, data, said, spare: false }
    }
}

/// The room to write `files` in their order, each beside the one it then replaces, with a block for its name.
fn room<'a>(files: impl Iterator<Item = &'a File>, block: u64) -> u64 {
    let blocks = |bytes: u64| (bytes.div_ceil(block) * block) as i64;
    let (mut used, mut most) = (0, 0);
    for f in files {
        used += blocks(f.data.len() as u64) + block as i64;
        most = most.max(used);
        used -= blocks(fs::metadata(&f.to).map_or(0, |m| m.len()));
    }
    most as u64
}

/// psboot's copies on `esp`, and what starts them, from `src`, whose bytes are `data`, and the files beside it. All is
/// read before anything is written.
fn update_on(esp: &Path, src: &Path, data: &[u8], space: &Space, graceful: bool) -> Result {
    let new = version_of(data);
    let split = !whole(data);
    let (from, linux) = if split { linux_with(src)? } else { Default::default() };
    let (mut left, mut older) = (false, vec![]);
    for p in copies(esp) {
        let have = read(&p)?;
        let had = version_of(&have);
        if have == data {
            println!("{}: the same", p.display());
            continue;
        }
        let why = if let Some(t) = held(esp).filter(|_| p.ends_with(crate::OWN)) {
            format!("{t} keeps it ({t} update)")
        } else if let Some(m) = other_machine(&have, data) {
            format!("psboot for {m}, which {} is not", src.display())
        } else if !version::newer(&new, &had) {
            format!("{had} there, not older than {new}")
        } else if signed(&have) && !signed(data) {
            format!("signed for Secure Boot, which {} is not", src.display())
        } else if split && linux.is_none() && (whole(&have) || esp.join(LINUX).is_file()) {
            format!("psboot's Linux would be another's: no {}", from.display())
        } else if signed(&have) && linux.as_ref().is_some_and(|b| !signed(b)) {
            format!("signed for Secure Boot, which {} is not", from.display())
        } else {
            older.push((p, have, had));
            continue;
        };
        left = true;
        println!("{}: {why}: left", p.display());
    }
    let wrote = !older.is_empty();
    let mut files = vec![];
    if !left {
        // First, so that a psboot of this version has it: only with one, since update-m1n1 may make its own.
        if wrote {
            files.extend(boot_bin(esp, src)?);
        }
        let (shim, to) = (comes_with(src, "uboot-shim", "psboot"), esp.join(SHIM));
        if shim.is_file() && to.is_file() {
            files.extend(changed(&shim, to)?);
        }
    }
    // Before the psboot.efi that reads it; an ESP it was left out of stays without.
    let to = esp.join(LINUX);
    let had = if to.is_file() { Some(read(&to)?) } else { None };
    let wanted = if had.is_some() { !left } else { older.iter().any(|(_, have, _)| whole(have)) };
    if let Some(b) = linux.filter(|b| wanted && had.as_ref() != Some(b)) {
        if let Some(had) = had {
            let old = linux_before(esp);
            let said = format!("{}: the one before", old.display());
            files.push(File { spare: true, ..File::new(old, had, said) });
        }
        let said = format!("{}: psboot's Linux from {}", to.display(), from.display());
        files.push(File::new(to, b, said));
    }
    for (p, have, had) in older {
        let old = p.with_file_name(BEFORE);
        let said = format!("{}: psboot {had}, the one before", old.display());
        files.push(File { spare: true, ..File::new(old, have, said) });
        let said = format!("{}: psboot {new} from {} (was {had})", p.display(), src.display());
        files.push(File::new(p, data.to_vec(), said));
    }
    if !left {
        files.extend(newer_plugins(esp, src, wrote)?);
        no_wifi(esp, src).into_iter().for_each(|l| println!("{l}"));
    }
    if files.is_empty() {
        return Ok(());
    }
    if space.read_only {
        return not_now(graceful, format!("{}: mounted read-only", esp.display()));
    }
    let without = room(files.iter().filter(|f| !f.spare), space.block);
    if room(files.iter(), space.block) > space.free {
        if without > space.free {
            let kib = |b: u64| b.div_ceil(1024);
            let (need, free) = (kib(without), kib(space.free));
            return Err(format!("{}: {need} KiB needed, {free} KiB free: nothing written", esp.display()));
        }
        files.retain(|f| !f.spare);
        println!("{}: no room to keep the psboot before as .old", esp.display());
    }
    for f in files {
        put(&f.to, &f.data)?;
        println!("{}", f.said);
    }
    if wrote {
        refresh_self(data);
    }
    Ok(())
}

/// Whether a PE32+ file has a certificate table, as a signed one does.
pub fn signed(b: &[u8]) -> bool {
    let size = |h: pe::Headers| b.get(h.opt + 0x94..h.opt + 0x98).filter(|_| h.opt_size >= 0x98);
    pe::Headers::read(b).and_then(size).is_some_and(|s| s != [0; 4])
}

/// `to` made the file `from`, where it is not.
fn changed(from: &Path, to: PathBuf) -> Result<Option<File>> {
    let b = read(from)?;
    let said = format!("{}: from {}", to.display(), from.display());
    Ok((read(&to)? != b).then(|| File::new(to, b, said)))
}

/// boot.bin on the ESP made the one beside `src`, when both are there, with the settings it has; the one it was is
/// kept as boot.bin.old, as Asahi's update-m1n1 does. A Mac with a wrong one starts macOS only: where there is doubt it
/// stays as it is.
fn boot_bin(esp: &Path, src: &Path) -> Result<Vec<File>> {
    let (from, to) = (src.with_file_name(M1N1[0]), esp.join(M1N1[1]));
    if !from.is_file() || !to.is_file() {
        return Ok(vec![]);
    }
    let was = read(&to)?;
    let (b, settings) = match m1n1::merged(&read(&from)?, &was) {
        Ok(m) => m,
        Err(why) => {
            println!("{}: left as it is: {why}", to.display());
            return Ok(vec![]);
        }
    };
    if b == was {
        return Ok(vec![]);
    }
    let mut said = format!("{}: from {} (the one before it: boot.bin.old)", to.display(), from.display());
    for s in settings {
        said.push_str(&format!("\n  with its setting {s}"));
    }
    let old = to.with_file_name("boot.bin.old");
    let kept = format!("{}: the one before", old.display());
    Ok(vec![File::new(old, was, kept), File::new(to, b, said)])
}

/// The machine a psboot.efi is for, when it names one.
pub fn machine_of(b: &[u8]) -> Option<String> {
    version::word(&mut Cursor::new(b), version::MACHINE)
}

/// The machine the psboot.efi `have` is for, when it names one and `new` is not for that one.
pub fn other_machine(have: &[u8], new: &[u8]) -> Option<String> {
    machine_of(have).filter(|m| machine_of(new).as_ref() != Some(m))
}

/// The plugins on the ESP, where psboot reads them: psboot's directory and the ones in it.
pub fn plugins(esp: &Path) -> Vec<PathBuf> {
    let list = |d: &Path| psboot_rt::listed(d).into_iter().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let top = list(&esp.join("psboot"));
    let mut v: Vec<PathBuf> = top.iter().filter(|p| p.is_dir()).flat_map(|d| list(d)).chain(top.clone()).collect();
    v.retain(|p| p.extension().is_some_and(|x| x == "psb") && p.is_file());
    v.sort();
    v
}

/// Each plugin on the ESP made the one of its name that comes with `src`, which the psboot there loads: none is added. One
/// without a file there is left, and named when `said`.
fn newer_plugins(esp: &Path, src: &Path, said: bool) -> Result<Vec<File>> {
    let mut files = vec![];
    for to in plugins(esp) {
        let from = comes_with(src, &to.file_name().unwrap().to_string_lossy(), "psboot/plugins");
        if from.is_file() {
            files.extend(changed(&from, to)?);
        } else if said {
            println!("{}: no {} to update it from: left", to.display(), from.display());
        }
    }
    Ok(files)
}

/// That psboot has no Wi-Fi on `esp`: its plugin only comes with `src`.
fn no_wifi(esp: &Path, src: &Path) -> Option<String> {
    let from = comes_with(src, &format!("psboot-{}-wifi.psb", std::env::consts::ARCH), "psboot/plugins");
    let there = plugins(esp).iter().any(|p| p.to_string_lossy().ends_with("wifi.psb"));
    let how = "psbootctl install --plugins";
    (from.is_file() && !there)
        .then(|| format!("{}: no Wi-Fi plugin: {how} {} (signed, under Secure Boot)", esp.display(), from.display()))
}

/// A psboot.efi's version: its [`version::VERSION`] section, else its stub's LoaderInfo, which is Cargo's.
pub fn version_of(b: &[u8]) -> String {
    if let Some(v) = version::word(&mut Cursor::new(b), version::VERSION) {
        return v;
    }
    let m = b"#### LoaderInfo: psboot-stub ";
    let at = b.windows(m.len()).position(|w| w == m).map(|i| i + m.len());
    let rest = at.map(|i| &b[i..b.len().min(i + 64)]).unwrap_or_default();
    version::version(String::from_utf8_lossy(rest).split(' ').next().unwrap_or_default(), "")
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::OWN;
    use crate::m1n1::tests::boot_bin as bin_of;

    /// A psboot.efi of a stub of the version `stub` and `parts`.
    fn efi_on(stub: &str, parts: &[(&str, &str)]) -> Vec<u8> {
        let info = format!("#### LoaderInfo: psboot-stub {stub} ####");
        let mut stub = vec![0u8; 0x400];
        for (at, b) in [
            (0, &b"MZ"[..]),
            (0x3c, &[0x40]),
            (0x40, b"PE\0\0"),
            (0x54, &[0xf0]),
            (0x58, &[0x0b, 2]),
            (0x58 + 32, &[0, 0x10]),
            (0x58 + 36, &[0, 2]),
            (0x58 + 60, &[0, 4]),
            (0x3c0, info.as_bytes()),
        ] {
            stub[at..at + b.len()].copy_from_slice(b);
        }
        let own: &[(&str, &str)] =
            if parts.contains(&SPLIT) { &[] } else { &[(".osrel", "ID=psboot\n"), (".linux", "K")] };
        let parts: Vec<_> = parts.iter().chain(own).map(|(n, b)| (*n, b.as_bytes())).collect();
        pe::build(&stub, &parts).unwrap()
    }

    /// Of a psboot.efi without its Linux.
    pub const SPLIT: (&str, &str) = (".osrel", "ID=psboot\n");

    /// [`LINUX`] with this kernel.
    pub fn linux(kernel: &str) -> Vec<u8> {
        let parts = [(".osrel", &b"ID=psboot\n"[..]), (".linux", kernel.as_bytes())];
        pe::build(&pe::hollow("x86_64").unwrap(), &parts).unwrap()
    }

    pub fn efi(parts: &[(&str, &str)]) -> Vec<u8> {
        efi_on("0.1.0", parts)
    }

    fn sign(mut b: Vec<u8>) -> Vec<u8> {
        let table = pe::Headers::read(&b).unwrap().opt + 0x90;
        let at = (b.len() as u32).to_le_bytes();
        b[table..table + 4].copy_from_slice(&at);
        b[table + 4..table + 8].copy_from_slice(&8u32.to_le_bytes());
        b.extend([0; 8]);
        b
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("psbootctl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn update_is_newer_and_for_the_same_machine() {
        let d = tmp("update");
        let (own, shim, src) = (d.join("esp").join(OWN), d.join("esp").join(SHIM), d.join("lib/psboot.efi"));
        put(&d.join("lib/uboot-shim"), b"new").unwrap();
        let o = Opts { esp: Some(d.join("esp")), ..Default::default() };
        let (v1, v2) = ((version::VERSION, "0.2.0"), (version::VERSION, "0.2.1"));
        let (ps5, asahi) = ((version::MACHINE, "ps5"), (version::MACHINE, "asahi"));
        // What is there, what it is updated from, and whether it is.
        let cases = [
            (efi(&[]), efi(&[v1]), true),
            (efi(&[v2]), efi(&[v1]), false),
            (efi(&[v1]), efi(&[v2]), true),
            (efi(&[v1, ps5]), efi(&[v2, ps5]), true),
            (efi(&[v2, ps5]), efi(&[v1, ps5]), false),
            (efi(&[v1, ps5]), efi(&[v2]), false),
            (efi(&[v1, ps5]), efi(&[v2, asahi]), false),
            (efi(&[v1]), efi(&[v2, ps5]), true),
            // A prerelease's stub without the section.
            (efi_on("0.2.0-pre.0", &[]), efi(&[v1]), true),
            (efi(&[v1]), efi_on("0.2.0-pre.0", &[]), false),
            // One signed with someone's own key.
            (sign(efi(&[v1])), efi(&[v2]), false),
            (sign(efi(&[v1])), sign(efi(&[v2])), true),
            (efi(&[v1]), sign(efi(&[v2])), true),
        ];
        for (i, (there, from, updated)) in cases.iter().enumerate() {
            let _ = fs::remove_file(own.with_file_name(BEFORE));
            put(&own, there).unwrap();
            put(&shim, b"old").unwrap();
            put(&src, from).unwrap();
            update(&o, src.to_str()).unwrap();
            assert_eq!(read(&own).unwrap() == *from, *updated, "{i}");
            assert_eq!(read(&shim).unwrap() == b"new", *updated, "{i}");
            assert_eq!(fs::read(own.with_file_name(BEFORE)).ok().as_ref(), updated.then_some(there), "{i}");
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn psboots_linux_comes_with_it() {
        let d = tmp("linux");
        let (esp, src) = (d.join("esp"), d.join("zip").join(REMOVABLE));
        let (own, there, from) = (esp.join(OWN), esp.join(LINUX), d.join("zip").join(LINUX));
        let o = Opts { esp: Some(esp.clone()), ..Default::default() };
        let split = |v: &str| efi(&[(version::VERSION, v), SPLIT]);
        let run = |v: &str| {
            put(&src, &split(v)).unwrap();
            update(&o, src.to_str()).unwrap();
            (read(&own).unwrap() == split(v), fs::read(&there).ok())
        };
        // One file on the ESP: without the second beside the new one it stays.
        put(&own, &efi(&[(version::VERSION, "0.2.0")])).unwrap();
        assert_eq!(run("0.2.1"), (false, None));
        put(&from, &linux("1")).unwrap();
        assert_eq!(run("0.2.1"), (true, Some(linux("1"))));
        // Its own newer one, and one that only the first file lacks.
        put(&from, &linux("2")).unwrap();
        assert_eq!(run("0.2.1"), (true, Some(linux("2"))));
        assert_eq!(read(&linux_before(&esp)).unwrap(), linux("1"));
        // Left out, it stays out.
        fs::remove_file(&there).unwrap();
        assert_eq!(run("0.2.2"), (true, None));
        // Of two copies one stays: it may read the file there.
        let boot = esp.join(REMOVABLE);
        put(&there, &linux("1")).unwrap();
        put(&boot, &split("0.3.0")).unwrap();
        assert_eq!(run("0.2.3"), (true, Some(linux("1"))));
        // A copy that was one file gets it where none is.
        fs::remove_file(&there).unwrap();
        put(&own, &efi(&[(version::VERSION, "0.2.0")])).unwrap();
        assert_eq!(run("0.2.3"), (true, Some(linux("2"))));
        fs::remove_file(&boot).unwrap();
        // Another's file by the name is an error before anything is written.
        put(&there, &linux("2")).unwrap();
        put(&from, b"MZ").unwrap();
        put(&src, &split("0.2.4")).unwrap();
        assert!(update(&o, src.to_str()).unwrap_err().ends_with("not psboot's Linux"));
        assert_eq!(read(&own).unwrap(), split("0.2.3"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn what_is_installed_and_removed() {
        let d = tmp("install");
        let (esp, src) = (d.join("esp"), d.join("lib/psboot.efi"));
        let o = |no_linux| Opts { esp: Some(esp.clone()), removable: true, no_linux, ..Default::default() };
        let there = || esp.join(LINUX).is_file();
        put(&src, &efi(&[(version::VERSION, "0.2.1"), SPLIT])).unwrap();
        assert!(crate::install(&o(false), src.to_str()).unwrap_err().contains("--no-linux"));
        assert!(!esp.join(REMOVABLE).exists());
        put(&src.with_file_name(LINUX.rsplit('/').next().unwrap()), &linux("1")).unwrap();
        crate::install(&o(false), src.to_str()).unwrap();
        assert!(there() && esp.join(REMOVABLE).is_file());
        // The psboot in EFI/BOOT still reads it.
        crate::remove(&o(false)).unwrap();
        assert!(there());
        crate::install(&o(true), src.to_str()).unwrap();
        assert!(!there());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn what_another_tool_keeps_is_left_to_it() {
        let d = tmp("kept");
        let (esp, src) = (d.join("esp"), d.join("lib/psboot.efi"));
        let o = Opts { esp: Some(esp.clone()), force: true, ..Default::default() };
        let v = |v: &str| efi(&[(version::VERSION, v)]);
        put(&esp.join(OWN), &v("0.2.0")).unwrap();
        put(&esp.join("psboot/kept-by"), b"psboot-bios\n").unwrap();
        put(&src, &v("0.2.1")).unwrap();
        update(&o, src.to_str()).unwrap();
        let said = |r: Result, command: &str| assert!(r.unwrap_err().ends_with(&format!(": psboot-bios {command}")));
        said(crate::install(&o, src.to_str()), "install");
        said(crate::remove(&o), "remove");
        assert_eq!(read(&esp.join(OWN)).unwrap(), v("0.2.0"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn boot_bin_comes_with_a_newer_psboot() {
        let d = tmp("m1n1");
        let (esp, src) = (d.join("esp"), d.join("lib/psboot.efi"));
        let (own, bin) = (esp.join(REMOVABLE), esp.join(M1N1[1]));
        let v = |v: &str| efi(&[(version::VERSION, v), (version::MACHINE, "asahi")]);
        let o = Opts { esp: Some(esp.clone()), ..Default::default() };
        let run = |from: &str| {
            put(&src, &v(from)).unwrap();
            update(&o, src.to_str()).unwrap();
        };
        put(&d.join("lib/boot.bin"), &bin_of("v2.0.1", "new", "")).unwrap();
        put(&own, &v("0.2.1")).unwrap();
        // None there: none is added.
        run("0.2.2");
        assert!(!bin.exists() && read(&own).unwrap() == v("0.2.2"));
        // Someone's own, left by the same psboot and an older one.
        let mine = bin_of("v2.0.0", "own", "display=x\n");
        put(&bin, &mine).unwrap();
        run("0.2.2");
        run("0.2.1");
        assert_eq!(read(&bin).unwrap(), mine);
        run("0.2.3");
        let old = esp.join("m1n1/boot.bin.old");
        let with = bin_of("v2.0.1", "new", "display=x\n");
        assert_eq!((read(&bin).unwrap(), read(&old).unwrap()), (with.clone(), mine.clone()));
        // The same again: the one before is still that.
        run("0.2.4");
        assert_eq!((read(&bin).unwrap(), read(&old).unwrap()), (with, mine));
        // One that is not understood stays, and psboot is updated.
        put(&bin, b"own").unwrap();
        run("0.2.5");
        assert_eq!((read(&bin).unwrap(), read(&own).unwrap()), (b"own".to_vec(), v("0.2.5")));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn nothing_is_written_without_room_for_all() {
        let d = tmp("room");
        let (esp, src) = (d.join("esp"), d.join("lib/psboot.efi"));
        let (own, bin) = (esp.join(REMOVABLE), esp.join(M1N1[1]));
        let v = |v: &str| efi(&[(version::VERSION, v)]);
        let (old, new) = (v("0.2.0"), v("0.2.1"));
        let (was, b) = (bin_of("v2.0.0", "own", ""), bin_of("v2.0.1", "new", ""));
        put(&d.join("lib/boot.bin"), &b).unwrap();
        put(&own, &old).unwrap();
        put(&bin, &was).unwrap();
        let run = |free: u64, read_only: bool, graceful: bool| {
            update_on(&esp, &src, &new, &Space { free, block: 1, read_only }, graceful)
        };
        // boot.bin.old, boot.bin beside the one it replaces, psboot.efi beside its own; a block for each name.
        let need = (was.len() + b.len() - was.len() + new.len() + 3) as u64;
        assert!(run(need - 1, false, true).unwrap_err().ends_with("nothing written"));
        assert!(run(u64::MAX, true, false).unwrap_err().ends_with("mounted read-only"));
        run(u64::MAX, true, true).unwrap();
        assert_eq!((read(&own).unwrap(), read(&bin).unwrap()), (old.clone(), was.clone()));
        assert!(!bin.with_file_name("boot.bin.old").exists());
        run(need, false, true).unwrap();
        assert_eq!((read(&own).unwrap(), read(&bin).unwrap()), (new.clone(), b));
        assert_eq!(read(&bin.with_file_name("boot.bin.old")).unwrap(), was);
        assert!(!own.with_file_name(BEFORE).exists());
        put(&own, &old).unwrap();
        run((old.len() + new.len() + 2) as u64, false, true).unwrap();
        assert_eq!(read(&own.with_file_name(BEFORE)).unwrap(), old);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_esp_psboot_was_started_from_goes_first() {
        let (a, b) = (Path::new("/started"), PathBuf::from("/mounted"));
        // Which of the two has psboot, whether the first can be had, and which is updated.
        let run = |has: &[&Path], there: bool, graceful: bool| {
            let done = std::cell::RefCell::new(vec![]);
            let on = |p: &Path| {
                let yes = has.contains(&p);
                yes.then(|| done.borrow_mut().push(p.to_path_buf()));
                Ok(yes)
            };
            let started = |on: &On| if there { Ok(on(a)) } else { Err("read-only".to_string()) };
            let o = Opts { graceful, ..Default::default() };
            let r = update_first(&o, Some(started), &Ok(b.clone()), &on);
            (r.is_ok(), done.into_inner())
        };
        assert_eq!(run(&[a, &b], true, false), (true, vec![a.into()]));
        assert_eq!(run(&[&b], true, false), (true, vec![b.clone()]));
        assert_eq!(run(&[a, &b], false, false), (false, vec![]));
        assert_eq!(run(&[a, &b], false, true), (true, vec![]));
        assert_eq!((run(&[], true, false), run(&[], true, true)), ((false, vec![]), (true, vec![])));
        // An error of the update itself is one with --graceful too.
        let o = Opts { graceful: true, ..Default::default() };
        let fails = |_: &Path| Err("written in part".to_string());
        assert!(update_first(&o, Some(|on: &On| Ok(on(a))), &Ok(b.clone()), &fails).is_err());
    }

    #[test]
    fn plugins_on_the_esp_are_refreshed_and_none_is_added() {
        let d = tmp("plugins");
        let (esp, src) = (d.join("esp"), d.join("lib/psboot.efi"));
        for (f, b) in [
            ("esp/psboot/plugins/a.psb", "old"),
            ("esp/psboot/b.psb", "old"),
            ("esp/psboot/c.psb", "mine"),
            ("esp/psboot/plugins/._a.psb", "macOS"),
        ] {
            put(&d.join(f), b.as_bytes()).unwrap();
        }
        for f in ["lib/a.psb", "lib/b.psb", "lib/new.psb"] {
            put(&d.join(f), b"new").unwrap();
        }
        let files = newer_plugins(&esp, &src, true).unwrap();
        let to: Vec<_> =
            files.iter().map(|f| (f.to.strip_prefix(&esp).unwrap().to_str().unwrap(), &f.data[..])).collect();
        assert_eq!(to, [("psboot/b.psb", &b"new"[..]), ("psboot/plugins/a.psb", b"new")]);
        assert_eq!(plugins(&esp).len(), 3);
        // Wi-Fi's is named while it is only beside psboot.efi.
        assert_eq!(no_wifi(&esp, &src), None);
        let wifi = format!("psboot-{}-wifi.psb", std::env::consts::ARCH);
        put(&d.join("lib").join(&wifi), b"new").unwrap();
        assert!(no_wifi(&esp, &src).unwrap().contains(&wifi));
        put(&esp.join("psboot").join(&wifi), b"old").unwrap();
        assert_eq!(no_wifi(&esp, &src), None);
        // The release's zip, unpacked, has them in psboot/plugins.
        let src = d.join("zip").join(REMOVABLE);
        for f in ["a.psb", &wifi] {
            put(&d.join("zip/psboot/plugins").join(f), b"zip").unwrap();
        }
        let files = newer_plugins(&esp, &src, true).unwrap();
        assert_eq!(files.iter().map(|f| &f.data[..]).collect::<Vec<_>>(), [b"zip", b"zip"]);
        fs::remove_file(esp.join("psboot").join(&wifi)).unwrap();
        assert!(no_wifi(&esp, &src).unwrap().contains("zip/psboot/plugins/"));
        fs::remove_dir_all(&d).unwrap();
    }
}
