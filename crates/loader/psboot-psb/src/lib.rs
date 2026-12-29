//! Plugins: `.psb` cpio archives (zstd or not) in psboot's own directory, unpacked into its root. Under Secure
//! Boot an unsigned one may only bring modules, features, themes, icons, fonts and pads.
use psboot_core::cpio::{under, unpack_without_links};
use psboot_core::{kexec, tpm};
use psboot_formats::cpio;
use psboot_formats::psb::{Unmenued, unmenued};
use psboot_rt::{CONNECTIONS, KEYS, SHARE, THEME, log};
use psboot_sig as sig;
use std::borrow::Cow;
use std::fs;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// A file here names a feature a plugin turns on and lists modules to load that no device asks for.
const FEATURES: &str = "etc/psboot/features";
const MODULES: [&str; 2] = ["lib/modules", "usr/lib/modules"];
/// The directories under psboot's share directory that an unsigned plugin may fill under Secure Boot.
const UNSIGNED_SHARE: [&str; 4] = ["themes", "icons", "fonts", "pads"];
// The most bytes taken of each kind of file from psboot's directory.
const PAD_MAX: u64 = 16 << 10;
const THEME_NAME_MAX: u64 = 64 << 10;
const CONNECTIONS_MAX: u64 = 1 << 20;
const KEYS_MAX: u64 = 64 << 10;
const THEME_FILE_MAX: u64 = 16 << 20;
const FONT_MAX: u64 = 8 << 20;

/// The archives unpacked so far, by file name.
static DONE: Mutex<Vec<String>> = Mutex::new(vec![]);
/// Those read: a disk looked at again is not to have them measured again.
static SEEN: Mutex<Vec<Seen>> = Mutex::new(vec![]);
/// Those left out, by file name, and why.
static LEFT_OUT: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);
/// Those read and measured, for [`rest`] to unpack; of one name the first that can be. Locked while `rest` does.
static WAITING: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(vec![]);

/// A file read: its name, its length and time, by which it is known without reading it, and its bytes' hash.
struct Seen {
    name: String,
    stat: (u64, Option<SystemTime>),
    hash: u64,
}

/// Unpacks the plugins in `dirs`, psboot's own, into `/`, but those with modules for another kernel; returns
/// the ones that were new. Themes, icon packs, PF2 fonts, pad profiles, the theme's name, connection.json and
/// authorized_keys there are copied to where psboot looks for them, the first directory's winning.
/// `unmenued`: those that say a boot without a menu needs nothing of them are only read and measured, as PCR 12 is
/// to be the same with and without one, until [`rest`].
pub fn load(dirs: &[PathBuf], unmenued: bool) -> Vec<String> {
    load_into(dirs, Path::new("/"), &kernel(), unmenued, measure)
}

/// Unpacks the plugins that wait; returns them.
pub fn rest() -> Vec<String> {
    rest_into(Path::new("/"), &kernel())
}

fn rest_into(root: &Path, kver: &str) -> Vec<String> {
    let mut waiting = WAITING.lock().unwrap();
    let done = |name: &String| DONE.lock().unwrap().contains(name);
    let new = waiting.drain(..).filter(|(name, file)| !done(name) && take(name, file, root, kver));
    new.map(|(name, _)| name).collect()
}

/// Unpacks the plugin `name`; whether it could be.
fn take(name: &str, file: &[u8], root: &Path, kver: &str) -> bool {
    match unpack_checked(file, root, kver) {
        Ok(()) => {
            log!("plugin {name}");
            DONE.lock().unwrap().push(name.into());
            true
        }
        Err(e) => {
            leave(name, &e);
            false
        }
    }
}

/// Once for each reason: a file that does not read is met again at each look.
fn leave(name: &str, why: &io::Error) {
    let left = (name.to_string(), why.to_string());
    let mut all = LEFT_OUT.lock().unwrap();
    if !all.contains(&left) {
        log!("plugin {name} left out: {why}");
        all.push(left);
    }
}

/// The plugins left out, by file name, and why; not one that another file of its name took the place of.
pub fn left_out() -> Vec<(String, String)> {
    let done = DONE.lock().unwrap();
    LEFT_OUT.lock().unwrap().iter().filter(|(name, _)| !done.contains(name)).cloned().collect()
}

fn kernel() -> String {
    fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string()
}

/// The directories in `dir`, or its `.psb` files, in name order; none of them hidden or a link, nor `dir` one.
fn list(dir: &Path, dirs: bool) -> Vec<PathBuf> {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    let mut v: Vec<PathBuf> = psboot_rt::listed(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| if dirs { t.is_dir() } else { t.is_file() }))
        .map(|e| e.path())
        .filter(|p| dirs || p.extension().is_some_and(|e| e == "psb"))
        .collect();
    v.sort();
    v
}

fn load_into(
    dirs: &[PathBuf],
    root: &Path,
    kver: &str,
    menuless: bool,
    mut measure: impl FnMut(&[u8]) -> io::Result<()>,
) -> Vec<String> {
    // A directory's own, then those of the directories in it, no deeper.
    let below = |d: &PathBuf| [d.clone()].into_iter().chain(list(d, true));
    let files: Vec<PathBuf> = dirs.iter().flat_map(below).flat_map(|d| list(&d, false)).collect();
    let mut room = psboot_rt::room();
    for dir in dirs {
        own_files(dir, root, &mut room);
    }
    let mut new = vec![];
    for f in files {
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Ok(m) = fs::symlink_metadata(&f) else { continue };
        let stat = (m.len(), m.modified().ok());
        if SEEN.lock().unwrap().iter().any(|s| s.name == name && s.stat == stat) {
            continue;
        }
        let file = match psboot_rt::read_file(&f, psboot_rt::room()) {
            Ok(b) => b,
            Err(e) => {
                leave(&name, &e);
                continue;
            }
        };
        let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(&file);
        let had = {
            let mut seen = SEEN.lock().unwrap();
            let had = seen.iter().any(|s| s.name == name && s.hash == hash);
            seen.push(Seen { name: name.clone(), stat, hash });
            had
        };
        if had {
            continue;
        }
        // Also one whose name another has: whether that one can be unpacked is not known while it waits, and what is
        // measured is not to depend on it.
        if let Err(e) = measure(&file) {
            leave(&name, &e);
            continue;
        }
        let mut waiting = WAITING.lock().unwrap();
        if DONE.lock().unwrap().contains(&name) {
            continue;
        }
        let waits = menuless && unmenued(&file) == Some(Unmenued::Nothing);
        if waits || waiting.iter().any(|(n, _)| *n == name) {
            waiting.push((name, file));
            continue;
        }
        drop(waiting);
        if take(&name, &file, root, kver) {
            new.push(name);
        }
    }
    new
}

/// The loose files of psboot's directory `dir` copied under `root` where psboot looks for them, unless there; the
/// themes and icon packs `room` bytes in all.
fn own_files(dir: &Path, root: &Path, room: &mut u64) {
    for d in ["themes", "icons"] {
        for from in list(&dir.join(d), true) {
            let name = from.file_name().unwrap_or_default();
            let to = root.join(SHARE).join(d).join(name);
            if !to.exists() && copy(&from, &to, room).is_ok() {
                log!("{d}: {}", name.to_string_lossy());
            }
        }
    }
    // The PF2 fonts of a BURG themes tree, beside it as in BURG's own directory, and game pads' profiles: a file
    // each.
    for (d, cap) in [("fonts", FONT_MAX), ("pads", PAD_MAX)] {
        let from = dir.join(d);
        let plain = fs::symlink_metadata(&from).is_ok_and(|m| m.is_dir());
        for e in psboot_rt::listed(from).into_iter().flatten().filter(|_| plain) {
            let name = e.file_name();
            let font = Path::new(&name).extension().is_some_and(|x| x == "pf2");
            if (font || d == "pads") && copy_small(&e.path(), &root.join(SHARE).join(d).join(&name), cap, 0o644) && font
            {
                log!("fonts: {}", name.to_string_lossy());
            }
        }
    }
    // The theme's name, Bluetooth pairings and Wi-Fi networks, and the keys psboot.remote= lets in.
    for (to, cap, mode) in
        [(THEME, THEME_NAME_MAX, 0o644), (CONNECTIONS, CONNECTIONS_MAX, 0o600), (KEYS, KEYS_MAX, 0o600)]
    {
        let to = Path::new(to);
        copy_small(
            &dir.join(to.file_name().unwrap_or_default()),
            &root.join(to.strip_prefix("/").unwrap_or(to)),
            cap,
            mode,
        );
    }
}

/// A regular file of at most `cap` bytes copied to `to` with `mode`, unless `to` is there; whether it was.
fn copy_small(from: &Path, to: &Path, cap: u64, mode: u32) -> bool {
    use std::os::unix::fs::OpenOptionsExt;
    if to.exists() {
        return false;
    }
    let Ok(b) = psboot_rt::read_file(from, cap) else { return false };
    let new = |to| fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(to);
    to.parent().is_some_and(|d| fs::create_dir_all(d).is_ok())
        && new(to).and_then(|mut f| io::Write::write_all(&mut f, &b)).is_ok()
}

/// [`unpack`] as this machine's Secure Boot has it.
fn unpack_checked(file: &[u8], root: &Path, kver: &str) -> io::Result<()> {
    unpack(file, root, kver, kexec::locked_down(), sig::verify)
}

/// Unpacks a plugin, `locked` saying whether Secure Boot holds and `verify` checking a signature.
fn unpack(
    file: &[u8],
    root: &Path,
    kver: &str,
    locked: bool,
    verify: impl Fn(&[u8], &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let (b, s) = psboot_formats::psb::split(file);
    if let (true, Some(s)) = (locked, s) {
        verify(b, s).map_err(|e| io::Error::other(format!("its signature: {e}")))?;
    }
    let zstd = b.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]);
    let b = if zstd { Cow::Owned(psboot_core::unzstd(b, psboot_rt::room())?) } else { Cow::Borrowed(b) };
    if !b.starts_with(b"070701") {
        return Err(io::Error::other("not a cpio archive"));
    }
    let entries = cpio::read(&b)?;
    if let Some(k) = other_kernel(&entries, kver) {
        return Err(io::Error::other(format!("its modules are for {k}, this kernel is {kver}")));
    }
    // Under Secure Boot, only what a Secure Boot key signed or the kernel checks.
    if locked && s.is_none() {
        if !entries.iter().all(data) {
            return Err(io::Error::other(
                "under Secure Boot an unsigned one has only modules, features, themes, icons, fonts and pads",
            ));
        }
        // A link there before, a signed plugin's say, would take its files elsewhere.
        return unpack_without_links(&entries, root).map(|_| ());
    }
    psboot_core::cpio::unpack(&entries, root).map(|_| ())
}

/// The whole file into PCR 12 when there is a TPM, before anything reads it; one that cannot be is left out.
/// Not into systemd's 13 for extensions: a plugin is code, which a secret sealed to PCRs 11 and 12 is to notice.
fn measure(file: &[u8]) -> io::Result<()> {
    if !tpm::there() {
        return Ok(());
    }
    tpm::extend(tpm::KERNEL_CONFIG, file).map_err(|e| io::Error::other(format!("cannot measure it into the TPM: {e}")))
}

/// The kernel that the first of `entries` with modules for another kernel than `kver` has them for.
fn other_kernel(entries: &[cpio::Entry], kver: &str) -> Option<String> {
    let root = Path::new("/");
    entries.iter().find_map(|e| {
        let p = under(root, e.name)?;
        let k = MODULES.iter().find_map(|d| p.strip_prefix(root.join(d)).ok())?.components().next()?;
        k.as_os_str().to_str().filter(|&k| k != kver).map(String::from)
    })
}

/// Directories, and files the kernel checks (modules) or that are no code: features and the kinds of
/// [`UNSIGNED_SHARE`]. Firmware runs on the devices and a keymap makes what is typed for a passphrase.
fn data(e: &cpio::Entry) -> bool {
    if e.mode & 0o170000 == cpio::DIR {
        return true;
    }
    let root = Path::new("/");
    let Some(p) = under(root, e.name).filter(|_| e.mode & 0o170000 == cpio::FILE) else { return false };
    let below = |d: &Path| p.strip_prefix(root.join(d)).is_ok_and(|r| r.components().next().is_some());
    MODULES.iter().chain(&[FEATURES]).map(Path::new).any(below)
        || UNSIGNED_SHARE.iter().any(|d| below(&Path::new(SHARE).join(d)))
}

/// Files and directories, no links and none hidden, none over 16 MB, `room` bytes in all.
fn copy(from: &Path, to: &Path, room: &mut u64) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for e in psboot_rt::listed(from)? {
        let (t, dst) = (e.file_type()?, to.join(e.file_name()));
        if t.is_dir() {
            copy(&e.path(), &dst, room)?;
        } else if t.is_file() && e.metadata()?.len() <= THEME_FILE_MAX {
            *room = room.checked_sub(e.metadata()?.len()).ok_or_else(|| io::Error::other("too large"))?;
            fs::copy(e.path(), dst)?;
        }
    }
    Ok(())
}

/// Whether the initramfs or a plugin has the feature.
pub fn has(feature: &str) -> bool {
    Path::new("/").join(FEATURES).join(feature).exists()
}

/// The modules the feature loads whatever the devices: words of its file, `#` to the line's end left out.
pub fn modules(feature: &str) -> Vec<String> {
    let text = fs::read_to_string(Path::new("/").join(FEATURES).join(feature)).unwrap_or_default();
    text.lines().flat_map(|l| l.split('#').next().unwrap_or_default().split_whitespace()).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_formats::cpio::{DIR as D, Entry, FILE};

    /// Held by a test that leaves plugins waiting for a menu: the next one takes them all.
    static WAITS: Mutex<()> = Mutex::new(());

    #[test]
    fn loads_once_and_for_its_kernel() {
        let dir = std::env::temp_dir().join(format!("psboot-psb-{}", std::process::id()));
        let (dirs, root) = ([dir.join("esp/EFI/psboot"), dir.join("esp/psboot")], dir.join("root"));
        let (top, second) = (&dirs[0], &dirs[1]);
        fs::create_dir_all(top.join("plugins/deeper")).unwrap();
        fs::create_dir_all(second.join("plugins")).unwrap();
        let ko = b"\x7fELF";
        let net = cpio::write([
            Entry::new("etc/psboot/features", D | 0o755, &[]),
            Entry::new("etc/psboot/features/net", FILE | 0o644, b"af_packet # always\n"),
            Entry::new("lib/modules/6.1.0/kernel/r8169.ko", FILE | 0o644, ko),
        ])
        .unwrap();
        let z = ruzstd::encoding::compress_to_vec(&net[..], ruzstd::encoding::CompressionLevel::Fastest);
        fs::write(top.join("10-net.psb"), z).unwrap();
        let old = cpio::write([Entry::new("lib/modules/5.0.0/kernel/x.ko", FILE | 0o644, ko)]).unwrap();
        fs::write(top.join("20-old.psb"), old).unwrap();
        fs::write(top.join("README"), "not a plugin").unwrap();
        fs::write(top.join("30-junk.psb"), "not one either").unwrap();
        fs::write(top.join("._10-net.psb"), "macOS").unwrap();
        // One directory down and no deeper, through no link, a name once.
        for to in ["plugins/40-below.psb", "plugins/deeper/50-deeper.psb", "../../psboot/plugins/10-net.psb"] {
            fs::copy(top.join("10-net.psb"), top.join(to)).unwrap();
        }
        fs::copy(top.join("10-net.psb"), second.join("60-second.psb")).unwrap();
        std::os::unix::fs::symlink("plugins/deeper", top.join("linked")).unwrap();
        std::os::unix::fs::symlink("plugins/40-below.psb", top.join("70-linked.psb")).unwrap();
        fs::create_dir_all(top.join("themes/dark/icons")).unwrap();
        fs::write(top.join("themes/dark/icons/fedora.svg"), "<svg/>").unwrap();
        fs::write(top.join("theme"), "dark\n").unwrap();
        fs::create_dir_all(top.join("fonts/dir.pf2")).unwrap();
        fs::write(top.join("fonts/helvB27.pf2"), "PFF2").unwrap();
        fs::write(top.join("fonts/font.lst"), "helvB27.pf2:Helvetica Bold 27\n").unwrap();
        std::os::unix::fs::symlink("/dev/zero", top.join("fonts/zero.pf2")).unwrap();
        fs::create_dir_all(second.join("fonts")).unwrap();
        fs::write(second.join("fonts/helvB27.pf2"), "second").unwrap();
        fs::write(second.join("fonts/unifont.pf2"), "unifont").unwrap();
        fs::create_dir_all(top.join("pads")).unwrap();
        fs::write(top.join("pads/mine"), "id *\nsouth A\n").unwrap();
        std::os::unix::fs::symlink("/dev/zero", top.join("pads/zero")).unwrap();
        // Links into psboot's own root: a tree to copy, a file without an end.
        std::os::unix::fs::symlink("/", top.join("themes/all")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", top.join("connection.json")).unwrap();
        for t in ["dark", "light"] {
            fs::create_dir_all(second.join("themes").join(t)).unwrap();
            fs::write(second.join("themes").join(t).join("theme.toml"), "").unwrap();
        }
        fs::write(second.join("theme"), "light\n").unwrap();
        fs::write(second.join("connection.json"), "{}").unwrap();
        fs::write(second.join("authorized_keys"), "ssh-ed25519 AAAA me\n").unwrap();
        // Whatever is read is measured, once and before it is looked at; what cannot be is left out.
        let mut measured = vec![];
        let mut measure = |b: &[u8]| {
            measured.push(b.to_vec());
            if b == b"unmeasured" { Err(io::Error::other("TPM error")) } else { Ok(()) }
        };
        fs::write(top.join("35-tpm.psb"), "unmeasured").unwrap();
        assert_eq!(
            load_into(&dirs, &root, "6.1.0", false, &mut measure),
            ["10-net.psb", "40-below.psb", "60-second.psb"]
        );
        assert_eq!(fs::read(root.join("lib/modules/6.1.0/kernel/r8169.ko")).unwrap(), ko);
        assert!(!root.join("lib/modules/5.0.0").exists());
        assert!(root.join(SHARE).join("themes/dark/icons/fedora.svg").exists());
        // The first directory with a theme of that name, a theme's name or pairings.
        assert!(!root.join(SHARE).join("themes/dark/theme.toml").exists());
        assert!(root.join(SHARE).join("themes/light/theme.toml").exists());
        assert_eq!(fs::read_to_string(root.join("etc/psboot/theme")).unwrap(), "dark\n");
        assert_eq!(fs::read_to_string(root.join(SHARE).join("pads/mine")).unwrap(), "id *\nsouth A\n");
        assert!(!root.join(SHARE).join("pads/zero").exists());
        // Fonts: PF2 files alone, no link, the first directory's winning.
        let fonts = root.join(SHARE).join("fonts");
        assert_eq!(fs::read_to_string(fonts.join("helvB27.pf2")).unwrap(), "PFF2");
        assert_eq!(fs::read_to_string(fonts.join("unifont.pf2")).unwrap(), "unifont");
        for gone in ["font.lst", "zero.pf2", "dir.pf2"] {
            assert!(!fonts.join(gone).exists(), "{gone}");
        }
        assert_eq!(fs::read_to_string(root.join("etc/psboot/connection.json")).unwrap(), "{}");
        assert_eq!(fs::read_to_string(root.join("etc/psboot/authorized_keys")).unwrap(), "ssh-ed25519 AAAA me\n");
        use std::os::unix::fs::PermissionsExt;
        let mode = |f: &str| fs::metadata(root.join("etc/psboot").join(f)).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode("connection.json"), mode("authorized_keys")), (0o600, 0o600));
        assert!(load_into(&dirs, &root, "6.1.0", false, &mut measure).is_empty());
        let file = |f: &str| fs::read(top.join(f)).unwrap();
        let read = ["10-net.psb", "20-old.psb", "30-junk.psb", "35-tpm.psb", "plugins/40-below.psb"].map(file);
        assert_eq!(measured, [&read[..], &[file("10-net.psb")]].concat());
        assert!(!root.join(SHARE).join("themes/all").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn waits_for_a_menu() {
        let _waits = WAITS.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("psboot-psb-waits-{}", std::process::id()));
        let (dirs, root) = ([dir.join("psboot")], dir.join("root"));
        fs::create_dir_all(&dirs[0]).unwrap();
        let mut files = vec![];
        for (name, says) in [("all", None), ("linux", Some(Unmenued::Linux)), ("nothing", Some(Unmenued::Nothing))] {
            let file = format!("etc/psboot/features/waits-{name}");
            let b = cpio::write([Entry::new(&file, FILE | 0o644, b"")]).unwrap();
            let z = ruzstd::encoding::compress_to_vec(&b[..], ruzstd::encoding::CompressionLevel::Fastest);
            files.push([z, says.map(Unmenued::frame).unwrap_or_default()].concat());
            fs::write(dirs[0].join(format!("waits-{name}.psb")), files.last().unwrap()).unwrap();
        }
        let there = |name: &str| root.join(FEATURES).join(name).exists();
        let mut measured = vec![];
        let mut load = |menuless| {
            load_into(&dirs, &root, "6.1.0", menuless, |b: &[u8]| {
                measured.push(b.to_vec());
                Ok(())
            })
        };
        assert_eq!(load(true), ["waits-all.psb", "waits-linux.psb"]);
        assert!(there("waits-linux") && !there("waits-nothing"));
        // Not read again, and unpacked once.
        assert!(load(true).is_empty() && load(false).is_empty());
        assert_eq!(rest_into(&root, "6.1.0"), ["waits-nothing.psb"]);
        assert!(there("waits-nothing") && rest_into(&root, "6.1.0").is_empty());
        assert_eq!(measured, files);
        fs::remove_dir_all(dir).unwrap();
    }

    /// The first of a name is for another kernel: the second is loaded, and as much is measured, with a menu or not.
    #[test]
    fn the_next_of_a_name() {
        let _waits = WAITS.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("psboot-psb-next-{}", std::process::id()));
        let mut measured = vec![];
        for menuless in [false, true] {
            let (name, d) = (format!("next-{menuless}.psb"), dir.join(menuless.to_string()));
            let (dirs, root) = ([d.join("psboot")], d.join("root"));
            fs::create_dir_all(dirs[0].join("plugins")).unwrap();
            for (to, kver) in [("", "5.0.0"), ("plugins", "6.1.0"), ("plugins/later", "6.1.0")] {
                let ko = format!("lib/modules/{kver}/x.ko");
                let b = cpio::write([Entry::new(&ko, FILE | 0o644, to.as_bytes())]).unwrap();
                let z = ruzstd::encoding::compress_to_vec(&b[..], ruzstd::encoding::CompressionLevel::Fastest);
                let at = if to == "plugins/later" { d.join("psboot/z") } else { dirs[0].join(to) };
                fs::create_dir_all(&at).unwrap();
                fs::write(at.join(&name), [z, Unmenued::Nothing.frame()].concat()).unwrap();
            }
            let mut all = vec![];
            let measure = |b: &[u8]| {
                all.push(b.to_vec());
                Ok(())
            };
            let mut new = load_into(&dirs, &root, "6.1.0", menuless, measure);
            assert_eq!(new.is_empty(), menuless);
            new.extend(rest_into(&root, "6.1.0"));
            assert_eq!(new, [name.clone()]);
            assert_eq!(fs::read_to_string(root.join("lib/modules/6.1.0/x.ko")).unwrap(), "plugins");
            assert!(left_out().iter().all(|(n, _)| *n != name));
            measured.push(all);
        }
        assert_eq!(measured[0].len(), 3);
        assert_eq!(measured[0], measured[1]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unsigned_data() {
        let f = |name| Entry::new(name, FILE | 0o644, b"");
        for (name, ok) in [
            ("lib/modules/6.1.0/kernel/x.ko", true),
            ("usr/share/psboot/themes/dark/theme.toml", true),
            ("usr/share/psboot/pads/mine", true),
            ("usr/share/psboot/keymaps/de", false),
            ("/usr/share/psboot//./keymaps/de", false),
            ("usr/lib/psboot/plugins/x.so", false),
            ("usr/lib/modules/6.1.0/kernel/x.ko", true),
            ("etc/psboot/features/net", true),
            ("usr/share/psboot-x/run", false),
            ("etc/psboot/features.d/x", false),
            ("lib/modules-x/x.ko", false),
            ("usr/share/psboot", false),
            ("usr/share/psboot/icons/fedora.svg", true),
            ("usr/share/psboot/fonts/unifont.pf2", true),
            ("usr/share/psboot/themes", false),
            ("usr/share/psboot/firmware/x.bin", false),
            ("usr/share/psboot/x", false),
            ("usr/share/psboot/../../x", false),
            ("lib/modules/../../usr/lib/psboot/plugins/x.so", false),
        ] {
            assert_eq!(data(&f(name)), ok, "{name}");
        }
        assert!(data(&Entry::new("usr/share/psboot/keymaps", D | 0o755, &[])));
        assert!(data(&Entry::new(".", D | 0o755, &[])));
    }

    #[test]
    fn under_secure_boot() {
        let dir = std::env::temp_dir().join(format!("psboot-psb-locked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let theme = Entry::new("usr/share/psboot/themes/dark/theme.toml", FILE | 0o644, b"");
        let so = Entry::new("usr/lib/psboot/plugins/x.so", FILE | 0o755, b"\x7fELF");
        let data = cpio::write([theme.clone()]).unwrap();
        let code = cpio::write([theme, so]).unwrap();
        let signed = |b: &[u8]| psboot_formats::psb::append(b, b"signature");
        let good = |_: &[u8], s: &[u8]| if s == b"signature" { Ok(()) } else { Err(io::Error::other("forged")) };
        let bad = |_: &[u8], _: &[u8]| Err(io::Error::other("no trusted key signed it"));
        let run = |name: &str, file: &[u8], locked, verify: &dyn Fn(&[u8], &[u8]) -> io::Result<()>| {
            let root = dir.join(name);
            (unpack(file, &root, "6.1.0", locked, verify), root)
        };
        let (so, toml) = ("usr/lib/psboot/plugins/x.so", "usr/share/psboot/themes/dark/theme.toml");

        let (r, root) = run("unsigned-data", &data, true, &bad);
        assert!(r.is_ok() && root.join(toml).exists(), "{r:?}");
        let (r, root) = run("unsigned-code", &code, true, &good);
        assert!(r.is_err() && !root.join(so).exists() && !root.join(toml).exists(), "{r:?}");
        let (r, root) = run("signed-forged", &signed(&code), true, &bad);
        assert!(r.unwrap_err().to_string().starts_with("its signature: "));
        assert!(!root.join(toml).exists());
        let (r, root) = run("signed", &signed(&code), true, &good);
        assert!(r.is_ok() && root.join(so).exists() && root.join(toml).exists(), "{r:?}");
        // Without Secure Boot the signature is not looked at.
        let (r, root) = run("open", &signed(&code), false, &bad);
        assert!(r.is_ok() && root.join(so).exists(), "{r:?}");

        // A link in the root, there before, takes an unsigned plugin's files nowhere.
        let (root, elsewhere) = (dir.join("linked"), dir.join("elsewhere"));
        fs::create_dir_all(root.join("usr/share")).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("usr/share/psboot")).unwrap();
        assert!(unpack(&data, &root, "6.1.0", true, bad).is_err());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn modules_for_another_kernel() {
        let f = |name| Entry::new(name, FILE | 0o644, b"");
        let other = |names: &[&'static str]| other_kernel(&names.iter().map(|&n| f(n)).collect::<Vec<_>>(), "6.1.0");
        assert_eq!(other(&["lib/modules/6.1.0/x.ko", "usr/lib/modules/6.1.0/y.ko"]), None);
        assert_eq!(other(&["lib/modules", "usr/lib/modules/", "lib/modules-x/5.0/x.ko"]), None);
        assert_eq!(other(&["usr/lib/modules/5.0.0/x.ko"]), Some("5.0.0".into()));
        for name in ["/lib/modules//./5.0.0/x.ko", "./lib/modules/5.0.0/x.ko", "./usr/./lib/modules/5.0.0/x.ko"] {
            assert_eq!(other(&[name]).as_deref(), Some("5.0.0"), "{name}");
        }
    }
}
