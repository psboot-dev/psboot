//! Boot Loader Specification type 1 entries (loader/entries/*.conf) as systemd-boot reads them, and the order
//! it boots them in; the files they are in, and what else a system has, are psboot-core's to read.
mod pattern;
mod system;
mod uki;
pub mod unlisted;
mod version;
pub mod walk;

use crate::mkdir;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;
use pattern::glob;
#[cfg(feature = "std")]
use std::path::{Path, PathBuf};
pub use system::{System, kept_as, root_of, stateroot};
pub use uki::{TEXTS_MAX, VARS_MAX, fits, grub_vars, os_name, with_uki};
pub(crate) use uki::{has_grub_vars, type2};
pub use version::vercmp;

/// An entry: the keys psboot uses, as its file has them, and what its unified kernel image says of itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub title: Option<String>,
    pub version: Option<String>,
    pub machine_id: Option<String>,
    pub sort_key: Option<String>,
    /// Empty when it boots a unified kernel image, `efi`.
    pub linux: String,
    pub initrd: Vec<String>,
    pub efi: Option<String>,
    /// A line each.
    pub options: Vec<String>,
    /// The os-release in its UKI, when that is what it boots.
    pub osrel: Option<String>,
    /// The UKI's profile it boots, from 0, and that profile's ID=.
    pub profile: u32,
    pub profile_id: Option<String>,
    /// What to ask before it boots, as that profile's CONFIRM= has it: a reset to factory settings, say.
    pub confirm: Option<String>,
    /// Its file's boot counter: tries left, and done.
    pub tries: Option<(u32, u32)>,
    /// The UKI it boots from a URL (`uki-url`).
    pub uki_url: Option<String>,
    /// The UKI file it boots, when that is known without looking `efi` up: one found on its own, or fetched.
    #[cfg(feature = "std")]
    pub file: Option<PathBuf>,
    /// A DeviceTree for its kernel, and overlays over it.
    pub devicetree: Option<String>,
    pub overlays: Vec<String>,
    /// Credentials, extensions and addons for its UKI ([`crate::extra`]).
    pub extra: Vec<String>,
    /// Its id, when its file's name is not it: one of another loader's configuration, or found without an entry file
    /// ([`unlisted`]).
    pub id: Option<String>,
    /// The configuration it is from boots it when nothing is picked (`limine.conf`).
    pub default: bool,
    /// An EFI program that is not Linux (`efi` that names no UKI, `efi-next-boot`): the firmware starts it.
    pub program: bool,
    /// The program is a boot loader, which boots the entry of its own that LoaderEntryOneShot names so.
    pub one_shot: Option<String>,
    /// `efi-next-boot`: it starts after a restart.
    pub next_boot: bool,
    /// Its kernel or EFI program is not on its root: systemd-boot leaves such an entry out; psboot sorts it last
    /// and leaves it out of a disk's menu.
    pub missing: bool,
}

/// A file name's boot counter, `+LEFT[-DONE]` before its extension, as systemd-boot reads it: the name
/// without it, and the two.
pub fn counter(name: &str) -> (String, Option<(u32, u32)>) {
    let none = || (name.to_string(), None);
    let Some((stem, ext)) = name.rsplit_once('.') else { return none() };
    let Some((base, c)) = stem.rsplit_once('+') else { return none() };
    let num = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u32>().ok()).flatten();
    let tries = match c.split_once('-') {
        Some((l, d)) => num(l).zip(num(d)),
        None => num(c).map(|l| (l, 0)),
    };
    match tries {
        Some(t) => (format!("{base}.{ext}"), Some(t)),
        None => none(),
    }
}

/// The name its file is renamed to when it boots: a try fewer left, one more done.
pub fn next(name: &str) -> Option<String> {
    let (plain, (left, done)) = match counter(name) {
        (p, Some(t)) => (p, t),
        _ => return None,
    };
    let (base, ext) = plain.rsplit_once('.')?;
    Some(format!("{base}+{}-{}.{ext}", left.saturating_sub(1), done.saturating_add(1)))
}

/// The name a counted entry's file gets once its boot is good, as systemd-bless-boot gives it: without the counter.
#[cfg(feature = "std")]
pub fn good(file: &Path) -> Option<PathBuf> {
    let (plain, tries) = counter(file.file_name()?.to_str()?);
    tries.map(|_| file.with_file_name(plain))
}

/// The name it gets when it is bad: no tries left, the ones done kept.
#[cfg(feature = "std")]
pub fn bad(file: &Path) -> Option<PathBuf> {
    let (plain, (_, done)) = match counter(file.file_name()?.to_str()?) {
        (p, Some(t)) => (p, t),
        _ => return None,
    };
    let (base, ext) = plain.rsplit_once('.')?;
    let to = if done > 0 { format!("{base}+0-{done}.{ext}") } else { format!("{base}+0.{ext}") };
    Some(file.with_file_name(to))
}

/// Where type 1 entries are: the first of these on a root that is there, its /boot or an ESP or XBOOTLDR.
pub const ENTRY_DIRS: [&str; 2] = ["boot/loader/entries", "loader/entries"];
/// Where type 2 entries (UKIs found on their own) are: every one of these that is there, each file once, where
/// type 1 entries come from the first of [`ENTRY_DIRS`] only.
pub const UKI_DIRS: [&str; 2] = ["boot/EFI/Linux", "EFI/Linux"];
/// The most of an entry file that is read.
pub const ENTRY_MAX: u64 = 64 << 10;

/// This machine's architecture as UEFI names it, which an entry's `architecture` must be for it to be shown.
pub const ARCH: &str = if cfg!(target_arch = "aarch64") { "aa64" } else { "x64" };

/// The keys that say what an entry boots: an entry has one of them, maybe more than once.
const LOADERS: [&str; 5] = ["linux", "uki", "uki-url", "efi", "efi-next-boot"];

/// [`parse_with`] without LoaderDeviceURL, and nothing said of a key it ignores.
pub fn parse(text: &str) -> Result<Option<Entry>, String> {
    parse_with(text, || None, |_| {})
}

/// Type 1, as systemd-boot reads it (boot_entry_add_type1): `uki` is read as `efi`, `efi-next-boot` is an `efi` that
/// is not Linux whatever it names, the last of a key that is given twice counts, `initrd`, `options`, `extra`
/// and `devicetree-overlay` add up. Two of `LOADERS` (`linux` and `uki`, say) make a bad entry. A `uki-url` of
/// `:<name>` is `<name>` beside the URL psboot came from (LoaderDeviceURL, from `device_url`). None: an entry for
/// another architecture, or one beside a URL when psboot came from none. A value it ignores goes to `warn`.
pub fn parse_with(
    text: &str,
    mut device_url: impl FnMut() -> Option<String>,
    mut warn: impl FnMut(String),
) -> Result<Option<Entry>, String> {
    let mut e = Entry::default();
    let mut boots: Option<&str> = None;
    for (k, v) in key_values(text) {
        if LOADERS.contains(&k) {
            if let Some(was) = boots.filter(|was| *was != k) {
                return Err(format!("both {was} and {k}"));
            }
            boots = Some(k);
        }
        let v = v.to_string();
        match k {
            "title" => e.title = Some(v),
            "version" => e.version = Some(v),
            "machine-id" => e.machine_id = Some(v),
            "sort-key" => e.sort_key = Some(v),
            "linux" => e.linux = v,
            "initrd" => e.initrd.push(v),
            "efi" | "uki" | "efi-next-boot" => {
                e.next_boot = k == "efi-next-boot";
                e.program = e.next_boot;
                e.efi = Some(v);
            }
            "options" => e.options.push(v),
            "extra" => e.extra.push(v),
            "profile" => match number(&v) {
                Some(n) => e.profile = n,
                None => warn(format!("profile {v}: not a number, ignored")),
            },
            "uki-url" => match beside(&v, device_url().as_deref()) {
                Some(u) => e.uki_url = Some(u),
                None => return Ok(None),
            },
            "devicetree" => e.devicetree = Some(v),
            "devicetree-overlay" => e.overlays.extend(v.split_whitespace().map(String::from)),
            "architecture" if !v.eq_ignore_ascii_case(ARCH) => return Ok(None),
            _ => {}
        }
    }
    match boots {
        None => Err("neither linux nor uki nor efi nor uki-url".into()),
        Some(_) => Ok(Some(e)),
    }
}

/// An entry file's or loader.conf's keys and values as systemd-boot's line_get_key_value reads them: lines end at a
/// CR or LF; the key ends at a space or tab; a value is what follows those, without the quotes around it.
pub(crate) fn key_values(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let blank = |c: char| c == ' ' || c == '\t';
    text.split(['\n', '\r']).map(move |l| l.trim_matches(blank)).filter(|l| !l.starts_with('#')).filter_map(move |l| {
        let (k, v) = l.split_once(blank)?;
        let v = v.trim_start_matches(blank);
        Some((k, unquote(v)))
    })
}

pub(crate) fn unquote(v: &str) -> &str {
    match v.chars().next() {
        Some(q @ ('"' | '\'')) if v.ends_with(q) => v.get(1..v.len() - 1).unwrap_or_default(),
        _ => v,
    }
}

/// A `profile`: digits only, below u32::MAX.
fn number(v: &str) -> Option<u32> {
    let digits = !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| v.parse().ok()).flatten().filter(|n| *n < u32::MAX)
}

/// `url`, or for `:<name>` `<name>` beside `origin`; None without one.
fn beside(url: &str, origin: Option<&str>) -> Option<String> {
    let Some(name) = url.strip_prefix(':') else { return Some(url.into()) };
    let origin = origin?;
    // The directory ends at the last `/` after the authority; an origin with no path is its own directory.
    let path = origin.find("://").map_or(0, |i| i + 3);
    let sep = if path > 0 && !origin[path..].contains('/') { "/" } else { "" };
    let dir = &origin[..origin.rfind('/').filter(|&i| i >= path).map_or(origin.len(), |i| i + 1)];
    Some(format!("{dir}{sep}{name}"))
}

/// Whether a file of a directory of entries is one as systemd-boot takes them, by its `name` (lowercase): ending
/// in .`ext`, and not hidden or `auto-` (its own entries' names).
pub fn entry_file(name: &str, ext: &str) -> bool {
    name.strip_suffix(ext).is_some_and(|s| s.ends_with('.')) && !name.starts_with('.') && !name.starts_with("auto-")
}

/// What systemd-boot orders an entry by (boot_entry_compare), worked out once.
struct Rank<'a> {
    missing: bool,
    dead: bool,
    sort_key: Option<&'a str>,
    machine_id: Option<&'a str>,
    version: &'a str,
    profile: u32,
    /// Its id without a profile: the file name, lowercase, without a boot counter.
    id: String,
    /// A UKI's profile after the first, found on its own.
    profiled: Option<u32>,
    tries: Option<(u32, u32)>,
}

impl<'a> Rank<'a> {
    fn of(name: &str, e: &'a Entry) -> Self {
        Rank {
            missing: e.missing,
            dead: e.tries.is_some_and(|(left, _)| left == 0),
            sort_key: e.sort_key.as_deref(),
            machine_id: e.machine_id.as_deref(),
            version: e.version.as_deref().unwrap_or_default(),
            profile: e.profile,
            id: counter(name).0.to_lowercase(),
            profiled: (!profile_by(name, e).is_empty()).then_some(e.profile),
            tries: e.tries,
        }
    }

    /// Entries whose kernel is not there last, then those without tries left; those with a sort-key first, by it,
    /// machine-id, newest version and profile; then by id, newest first; a UKI's profiles in order; then one without a
    /// counter, the most tries left, the fewest done. The order is total: sort_by panics on another.
    fn cmp(&self, o: &Self) -> Ordering {
        let keyed = || match (self.sort_key, o.sort_key) {
            (Some(a), Some(b)) => a
                .cmp(b)
                .then(self.machine_id.cmp(&o.machine_id))
                .then_with(|| vercmp(o.version, self.version))
                .then(self.profile.cmp(&o.profile)),
            _ => Ordering::Equal,
        };
        let tries = || match (self.tries, o.tries) {
            (Some((la, da)), Some((lb, db))) => lb.cmp(&la).then(da.cmp(&db)),
            (a, b) => a.is_some().cmp(&b.is_some()),
        };
        self.missing
            .cmp(&o.missing)
            .then(self.dead.cmp(&o.dead))
            .then(self.sort_key.is_none().cmp(&o.sort_key.is_none()))
            .then_with(keyed)
            .then_with(|| vercmp(&o.id, &self.id))
            .then(self.profiled.cmp(&o.profiled))
            .then_with(tries)
    }
}

/// Entries, each with its file, in boot order: the first boots unless another is picked.
#[cfg(feature = "std")]
pub fn sort(v: &mut Vec<(PathBuf, Entry)>) {
    sort_by(v, |p| file_name(p));
}

/// [`sort`] for files `F`, `name` giving a file's name.
pub fn sort_by<F: Default>(v: &mut Vec<(F, Entry)>, name: impl Fn(&F) -> String) {
    let order = {
        let ranks: Vec<Rank> = v.iter().map(|(f, e)| Rank::of(&name(f), e)).collect();
        let mut order: Vec<usize> = (0..v.len()).collect();
        order.sort_by(|&a, &b| ranks[a].cmp(&ranks[b]));
        order
    };
    *v = order.into_iter().map(|i| core::mem::take(&mut v[i])).collect();
}

/// The entries of a directory's files, by name and text, in boot order, as psboot takes them when it has no more
/// to go on: no kernel looked up (none is `missing`), no UKI read, no GRUB variables, no LoaderDeviceURL. The
/// first boots unless another is picked.
#[cfg(feature = "std")]
pub fn ordered<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<(PathBuf, Entry)> {
    let mut v: Vec<(PathBuf, Entry)> = files
        .into_iter()
        .filter(|(name, _)| entry_file(&name.to_lowercase(), "conf"))
        .filter_map(|(name, text)| {
            let mut e = parse(text).ok()??;
            e.tries = counter(name).1;
            Some((PathBuf::from(name), e))
        })
        .collect();
    sort(&mut v);
    v
}

/// The files an entry boots, as it names them; none for one it fetches.
pub fn entry_files(e: &Entry) -> Vec<String> {
    if e.uki_url.is_some() {
        return vec![];
    }
    if e.linux.is_empty() {
        return e.efi.iter().cloned().collect();
    }
    [&e.linux].into_iter().chain(&e.initrd).chain(e.devicetree.as_ref()).cloned().collect()
}

/// Its kernel arguments, its `options` lines split.
pub fn words(e: &Entry) -> impl Iterator<Item = &str> {
    e.options.iter().flat_map(|v| v.split_whitespace())
}

/// Windows' loader: BitLocker may open its disk only where the firmware starts it.
const WINDOWS: &str = "bootmgfw.efi";

/// Why [`plain`] says no to an entry with [`Entry::confirm`].
pub const ASKS: &str = "the entry asks before it boots";

/// That psboot-stub starts `e` itself, a kernel, UKI or EFI program of the disk; else why not.
pub fn plain(e: &Entry) -> Result<(), &'static str> {
    if e.uki_url.is_some() {
        return Err("the entry's UKI is on the network");
    }
    if e.next_boot {
        return Err("the entry asks for a restart");
    }
    if e.confirm.is_some() {
        return Err(ASKS);
    }
    if e.program && e.efi.as_ref().is_some_and(|f| f.to_lowercase().ends_with(WINDOWS)) {
        return Err("the entry starts Windows");
    }
    // Only a kernel's initrds take the archive for it: a UKI's stub has its own.
    let given = |w: &str| {
        !e.linux.is_empty()
            && !e.initrd.is_empty()
            && w.strip_prefix(mkdir::KEY).is_some_and(|v| mkdir::names(v).is_ok())
    };
    if words(e).any(|w| w.starts_with("psboot.") && !given(w)) {
        return Err("the entry has an option for psboot");
    }
    Ok(())
}

pub fn options(e: &Entry) -> Vec<String> {
    words(e).map(String::from).collect()
}

#[cfg(feature = "std")]
fn file_name(file: &Path) -> String {
    file.file_name().unwrap_or_default().to_string_lossy().into()
}

/// The entry's id as systemd-boot gives it, in LoaderEntries: its file's name, lowercase, and a UKI's profile
/// after the first, as `@<ID=>` or `@<number>`.
#[cfg(feature = "std")]
pub fn loader_id(file: &Path, e: &Entry) -> String {
    loader_id_by(&file_name(file), e)
}

/// [`loader_id`] by the file's name.
pub fn loader_id_by(name: &str, e: &Entry) -> String {
    if let Some(id) = &e.id {
        return id.clone();
    }
    (counter(name).0 + &profile_by(name, e)).to_lowercase()
}

/// A UKI's profile after the first, as its id has it: `@<ID=>` or `@<number>`; empty for any other.
#[cfg(feature = "std")]
pub fn profile(file: &Path, e: &Entry) -> String {
    profile_by(&file_name(file), e)
}

/// [`profile`] by the file's name.
fn profile_by(name: &str, e: &Entry) -> String {
    if e.profile == 0 || name.rsplit_once('.').is_none_or(|(_, x)| !x.eq_ignore_ascii_case("efi")) {
        return String::new();
    }
    format!("@{}", e.profile_id.clone().unwrap_or_else(|| e.profile.to_string()))
}

/// psboot's id of the entry in the file `name`, where nothing knows a better one: that name without its counter and
/// extension, and a UKI's profile after the first.
pub fn id_by(name: &str, e: &Entry) -> String {
    if let Some(id) = &e.id {
        return id.clone();
    }
    let plain = counter(name).0;
    let stem = plain.rsplit_once('.').map_or(&plain[..], |(stem, _)| stem);
    stem.to_string() + &profile_by(name, e)
}

/// Where the entry that GRUB's `default` of `want` names is in `v`, `name` giving a file's name: by its file's name
/// without the extension, its title, or its number, in the order GRUB lists such entries, one without its kernel
/// aside. GRUB knows no UKIs.
pub fn grub_named<F>(v: &[(F, Entry)], name: impl Fn(&F) -> String, want: &str) -> Option<usize> {
    let stem = |n: &str| n.rsplit_once('.').filter(|(_, x)| x.eq_ignore_ascii_case("conf")).map(|(s, _)| s.to_string());
    let there = v.iter().enumerate().filter(|(_, (_, e))| !e.missing);
    let names = there.filter_map(|(i, (f, _))| Some((i, stem(&name(f))?, stem(&counter(&name(f)).0)?)));
    let mut names: Vec<(usize, String, String)> = names.collect();
    if let Ok(n) = want.parse::<usize>() {
        names.sort_by(|a, b| vercmp(&b.2, &a.2));
        return names.get(n).map(|(i, ..)| *i);
    }
    let is = |(i, file, plain): &&(usize, String, String)| {
        file == want || plain == want || v[*i].1.title.as_deref() == Some(want)
    };
    names.iter().find(is).map(|(i, ..)| *i)
}

/// Whether the entry with psboot's `id` and systemd-boot's [`loader_id`] is `want`: the one, or the other
/// case aside, which may be a glob.
pub fn named(id: &str, loader_id: &str, want: &str) -> bool {
    id == want || glob(want.to_lowercase().as_bytes(), loader_id.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_entries() {
        let p = |t: &str| plain(&parse_with(t, || None, |_| {}).unwrap().unwrap());
        assert_eq!(p("linux /k\ninitrd /i\noptions root=UUID=1 quiet"), Ok(()));
        assert_eq!(p("linux /k\ndevicetree /d\noptions $tuned_params"), Ok(()));
        assert_eq!(p("linux /k\ninitrd /i\noptions psboot.mkdir=/nix"), Ok(()));
        for t in [
            "uki-url http://h/u",
            "efi-next-boot /p.efi",
            "linux /k\noptions psboot.kernel=x",
            "linux /k\noptions psboot.mkdir=/nix",
            "linux /k\ninitrd /i\noptions psboot.mkdir=/a/b",
            "efi /u.efi\noptions psboot.mkdir=/nix",
        ] {
            assert!(p(t).is_err(), "{t}");
        }
        // Another program than a UKI, but Windows.
        let program = |f: &str| plain(&Entry { efi: Some(f.into()), program: true, ..Default::default() });
        assert!(program("/shell.efi").is_ok() && program("/EFI/Microsoft/Boot/BOOTMGFW.EFI").is_err());
    }

    #[test]
    fn uki_url_and_devicetree() {
        assert_eq!(beside(":b.efi", Some("http://h/d/a.efi")).unwrap(), "http://h/d/b.efi");
        assert_eq!(beside("https://x/y.efi", None).unwrap(), "https://x/y.efi");
        assert_eq!(beside(":b.efi", None), None);
        assert_eq!(beside(":b.efi", Some("http://h")).unwrap(), "http://h/b.efi");
        assert_eq!(beside(":b.efi", Some("http://h/")).unwrap(), "http://h/b.efi");
        assert_eq!(parse("uki-url :b.efi\n"), Ok(None), "hidden, as systemd-boot hides it");
        let e = parse("uki-url http://h/a.efi\ndevicetree /dtb/x.dtb\ndevicetree-overlay /a.dtbo /b.dtbo")
            .unwrap()
            .unwrap();
        assert_eq!(e.uki_url.as_deref(), Some("http://h/a.efi"));
        assert_eq!((e.devicetree.as_deref(), e.overlays.len()), (Some("/dtb/x.dtb"), 2));
        assert!(entry_files(&e).is_empty());
    }

    #[test]
    fn as_systemd_boot_names_them() {
        let f = &loader_id(Path::new("/mnt/loader/entries/os_Fedora-44-1.conf"), &Entry::default());
        assert!(named("abc", f, "os_fedora-44-1.conf") && named("abc", f, "os_*-1.conf"));
        assert!(named("abc", f, "abc") && !named("abc", f, "os_fedora") && !named("abc", f, "*-2.conf"));
        // A UKI's profiles after the first: by their ID=, else their number; not an entry file's.
        let uki = Path::new("/mnt/EFI/Linux/Fedora.efi");
        let p = |n, id: Option<&str>| Entry { profile: n, profile_id: id.map(String::from), ..Default::default() };
        assert_eq!(
            [loader_id(uki, &p(0, Some("a"))), loader_id(uki, &p(1, Some("rescue"))), loader_id(uki, &p(2, None))],
            ["fedora.efi", "fedora.efi@rescue", "fedora.efi@2"]
        );
        assert_eq!(loader_id(Path::new("/l/e.conf"), &p(1, None)), "e.conf");
    }

    #[test]
    fn keys_the_parser_does_not_know() {
        let e = parse("# a comment\ntitle\tA UKI #1\n  # indented\nuki /EFI/os/a.efi\nprofile 1\nsort-key fedora-0\n");
        let e = e.unwrap().unwrap();
        assert_eq!(e.efi.as_deref(), Some("/EFI/os/a.efi"));
        assert_eq!(e.title.as_deref(), Some("A UKI #1"));
        assert_eq!(e.sort_key.as_deref(), Some("fedora-0"));
        assert!(e.linux.is_empty());
        // The last of a key, every initrd and options line; neither linux nor efi is no entry.
        let e = parse("linux /a\nlinux\t/k\ninitrd /i1\ninitrd /i2\noptions a#b\noptions c\nmachine-id m\n")
            .unwrap()
            .unwrap();
        assert_eq!(
            (e.linux.as_str(), e.initrd.len(), options(&e), e.machine_id.as_deref()),
            ("/k", 2, vec!["a#b".to_string(), "c".into()], Some("m"))
        );
        assert!(parse("title x\noptions y\n").is_err() && parse("linux\n").is_err());
        // Only systemd-boot's spellings of a key.
        let e = parse("linux /k\nmachine_id m\nsort_key s\nTitle T\n").unwrap().unwrap();
        assert_eq!((e.machine_id, e.sort_key, e.title), (None, None, None));
        // An entry for another architecture is hidden; one for this one, or for any, is not.
        let other = if ARCH == "x64" { "aa64" } else { "x64" };
        assert_eq!(parse(&format!("linux /k\narchitecture {other}\n")), Ok(None));
        let here = parse(&format!("linux /k\narchitecture {}\n", ARCH.to_uppercase())).unwrap();
        assert!(here.is_some() && parse("linux /k\n").unwrap().is_some());
    }

    #[test]
    fn lines_as_systemd_boot_reads_them() {
        let e = parse("title \"A title\"\r\nversion 'v1'\rlinux \t /k\t \noptions \"a b\" c\"\nsort-key \"\n").unwrap();
        let e = e.unwrap();
        assert_eq!((e.title.as_deref(), e.version.as_deref(), e.linux.as_str()), (Some("A title"), Some("v1"), "/k"));
        // The first and last character go when they are the same quote, inner ones or not; one alone is empty.
        assert_eq!((options(&e), e.sort_key.as_deref()), (vec!["a".to_string(), "b\"".into(), "c".into()], Some("")));
        assert_eq!(parse("title 'mixed\"\nlinux /k\n").unwrap().unwrap().title.as_deref(), Some("'mixed\""));
        // A key without a value is no line; a profile that is not a number leaves the one before.
        let e = parse("linux /k\ntitle\ntitle   \nprofile 2\nprofile x\nprofile -1\nprofile 4294967295\n").unwrap();
        assert_eq!(e.map(|e| (e.title, e.profile)), Some((None, 2)));
    }

    #[test]
    fn what_boots_it_once() {
        // Two keys that say what boots it: a bad entry, whichever comes first; the same key twice: the last.
        for two in [
            "linux /k\nuki /u.efi\n",
            "uki /u.efi\nlinux /k\n",
            "efi /a.efi\nuki /u.efi\n",
            "linux /k\nuki-url http://h/u.efi\n",
        ] {
            assert!(parse(two).is_err(), "{two}");
        }
        assert_eq!(parse("linux /k\nefi-next-boot /x.efi\n"), Err("both linux and efi-next-boot".into()));
        let next = parse("efi-next-boot /x.efi\n").unwrap().unwrap();
        assert_eq!((next.efi.as_deref(), next.program), (Some("/x.efi"), true));
        assert_eq!(parse("uki /a.efi\nuki /b.efi\n").unwrap().unwrap().efi.as_deref(), Some("/b.efi"));
        // Hidden for another architecture whatever came before; bad when the second loader comes first.
        let other = if ARCH == "x64" { "aa64" } else { "x64" };
        assert_eq!(parse(&format!("linux /k\narchitecture {other}\nuki /u.efi\n")), Ok(None));
        assert!(parse(&format!("linux /k\nuki /u.efi\narchitecture {other}\n")).is_err());
    }

    #[test]
    fn systemd_boot_order() {
        let e = |name: &str, text: &str| {
            let mut e = parse(&format!("linux /k\n{text}")).unwrap().unwrap();
            e.tries = counter(name).1;
            (PathBuf::from(name), e)
        };
        let mut v = vec![
            e("os-9.conf", "version 9"),
            e("dead+0-3.conf", "sort-key a"),
            e("os-10.conf", "version 1"),
            e("b-old.conf", "sort-key b\nversion 1.1"),
            e("b-new.conf", "sort-key b\nversion 1.10"),
            e("b-other.conf", "sort-key b\nmachine-id 2\nversion 9"),
            e("a.conf", "sort-key a\nversion 1"),
            e("t+1-2.conf", ""),
            e("t+1-1.conf", ""),
            e("t+3.conf", ""),
        ];
        sort(&mut v);
        let names: Vec<_> = v.iter().map(|(p, _)| p.to_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "a.conf",
                "b-new.conf",
                "b-old.conf",
                "b-other.conf",
                "t+3.conf",
                "t+1-1.conf",
                "t+1-2.conf",
                "os-10.conf",
                "os-9.conf",
                "dead+0-3.conf"
            ]
        );
    }

    /// Forty files of one id, whatever order the directory has them in.
    #[test]
    fn one_id_with_and_without_a_counter() {
        let file = |n: usize| match n % 4 {
            0 => format!("{}.conf", ["x", "X"][n / 4 % 2]),
            1 => format!("x+{n}.conf"),
            2 => format!("X+3-{n}.conf"),
            _ => format!("x+0-{n}.conf"),
        };
        let mut at = 7usize;
        let mut first = None;
        for _ in 0..200 {
            let mut v: Vec<(PathBuf, Entry)> = (0..40)
                .map(|n| {
                    let tries = counter(&file(n)).1;
                    (file(n).into(), Entry { linux: "/k".into(), tries, ..Default::default() })
                })
                .collect();
            for i in (1..v.len()).rev() {
                at = at.wrapping_mul(1_103_515_245).wrapping_add(12345);
                v.swap(i, (at >> 16) % (i + 1));
            }
            sort(&mut v);
            let tries: Vec<_> = v.iter().map(|(_, e)| e.tries).collect();
            assert_eq!((tries[0], tries[9], tries[10]), (None, None, Some((37, 0))));
            assert_eq!(first.get_or_insert_with(|| tries.clone()), &tries);
        }
    }

    #[test]
    fn ordered_as_files() {
        let files = [
            ("os-9.conf", "linux /k\nversion 9\n"),
            ("os-10.conf", "linux /k\nversion 1\n"),
            ("dead+0-3.conf", "linux /k\nsort-key a\n"),
            ("bootc_fedora-44-0.conf", "linux /k\nversion 44\nsort-key bootc-fedora-1\n"),
            ("bootc_fedora-44-1.conf", "linux /k\nversion 44\nsort-key bootc-fedora-0\n"),
            ("none.conf", "title no kernel\n"),
            (".hidden.conf", "linux /k\nsort-key 0\n"),
            ("auto-x.conf", "linux /k\nsort-key 0\n"),
            ("x.txt", "linux /k\nsort-key 0\n"),
            ("Upper.CONF", "linux /k\n"),
        ];
        let v = ordered(files);
        let names: Vec<_> = v.iter().map(|(p, e)| (p.to_str().unwrap(), e.tries)).collect();
        assert_eq!(
            names,
            [
                ("bootc_fedora-44-1.conf", None),
                ("bootc_fedora-44-0.conf", None),
                ("Upper.CONF", None),
                ("os-10.conf", None),
                ("os-9.conf", None),
                ("dead+0-3.conf", Some((0, 3)))
            ]
        );
        assert!(ordered([]).is_empty());
    }

    #[test]
    fn boot_counters() {
        assert_eq!(counter("a+3.conf"), ("a.conf".into(), Some((3, 0))));
        assert_eq!(counter("a-b+0-4.efi"), ("a-b.efi".into(), Some((0, 4))));
        assert_eq!([counter("a+x.conf").1, counter("a+3-.conf").1, counter("a.conf").1], [None, None, None]);
        assert_eq!(
            [next("a+3.conf"), next("a+1-2.conf"), next("a+0-3.conf")].map(Option::unwrap),
            ["a+2-1.conf", "a+0-3.conf", "a+0-4.conf"]
        );
    }
}
