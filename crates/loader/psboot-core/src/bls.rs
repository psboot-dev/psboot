//! Boot Loader Specification entries of a root: type 1 (loader/entries/*.conf) and type 2 (EFI/Linux/*.efi),
//! read and ordered as systemd-boot does ([`psboot_formats::bls`]); and what a root without any boots
//! ([`unlisted`]).
mod unlisted;

use crate::{rooted, uki};
use psboot_bootcfg::grub;
pub use psboot_formats::bls::root_of;
use psboot_formats::bls::{
    Entry, TEXTS_MAX, UKI_DIRS, counter, entry_file, entry_files, fits, grub_named, id_by, loader_id, named, next,
    walk, words,
};
use psboot_rt::{MNT, log};
use std::cell::{LazyCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Counts a boot of the entry in `file` as systemd-boot does: renames it to [`next`], and returns that. None
/// when it has no counter.
pub fn count_boot(file: &Path) -> Option<io::Result<PathBuf>> {
    let to = file.with_file_name(next(file.file_name()?.to_str()?)?);
    Some(rename_new(file, &to).map(|()| to))
}

/// Renames `from` to `to`, never over a file there.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
    let (f, t, cwd) = (c(from)?, c(to)?, libc::AT_FDCWD);
    if unsafe { libc::syscall(libc::SYS_renameat2, cwd, f.as_ptr(), cwd, t.as_ptr(), libc::RENAME_NOREPLACE) } == 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        // A file system that does not know the flag.
        e if e.raw_os_error() == Some(libc::EINVAL) => match fs::symlink_metadata(to) {
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(_) => fs::rename(from, to),
        },
        e => Err(e),
    }
}

/// The path of `file`, on the root mounted on `root`, as systemd-bless-boot is told it (LoaderBootCountPath):
/// from the top of the partition with `loader`.
pub fn loader_path(root: &Path, file: &Path) -> Option<String> {
    let rel = file.strip_prefix(top(root)).ok()?.to_string_lossy().into_owned();
    Some(format!("\\{}", rel.replace('/', "\\")))
}

/// The top of the boot partition on `root`: the root itself when it is one, else its /boot.
pub fn top(root: &Path) -> PathBuf {
    root.join(crate::fslayout::boot_top(root))
}

/// What a profile's CONDITION_ `key` is told ([`type2`]); psboot reads a disk's UKIs: no network boot. It does not
/// know confidential VMs.
fn state(key: &str) -> bool {
    match key {
        "CONDITION_TPM" => crate::tpm::there(),
        "CONDITION_SECUREBOOT" => crate::kexec::locked_down(),
        _ => false,
    }
}

/// The entry files of `dir` as systemd-boot takes them ([`entry_file`]), the case aside.
fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let named = |p: &Path| entry_file(&p.file_name().unwrap_or_default().to_string_lossy().to_lowercase(), ext);
    // Files only: a link may lead to a device that opening is enough to start (a watchdog).
    fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| named(p) && p.is_file()).collect())
        .unwrap_or_default()
}

/// The most of a grubenv that is read: grub-editenv makes one of 1 KiB.
const ENV_MAX: u64 = 64 << 10;

/// A root mounted on a directory, and its entries.
#[derive(Clone, Copy)]
pub struct Mounted<'a>(pub &'a Path);

/// The root psboot boots from, mounted on [`MNT`].
pub fn mounted() -> Mounted<'static> {
    Mounted(Path::new(MNT))
}

impl<'a> Mounted<'a> {
    /// Every entry, in boot order; of a file system without any, what it boots without ([`Mounted::unlisted`]).
    pub fn entries(self) -> Vec<(PathBuf, Entry)> {
        self.entries_listed(&mut TEXTS_MAX.clone()).0
    }

    /// [`Mounted::entries`], and whether they are its Boot Loader Specification entries, not [`Mounted::unlisted`]'s;
    /// `texts`: what is left of [`TEXTS_MAX`].
    pub(crate) fn entries_listed(self, texts: &mut usize) -> (Vec<(PathBuf, Entry)>, bool) {
        let tree = self.walked();
        let Ok(found) = walk::entries(&tree, texts);
        let (dir, unset) = tree.unset.into_inner();
        if !unset.is_empty() {
            let names = unset.iter().take(8).map(|n| format!("${n}")).collect::<Vec<_>>().join(" ");
            log!("{}: {names} of its entries is in no grubenv there, so empty", dir.display());
        }
        let own = |(f, e): (walk::Found<PathBuf>, Entry)| (f.at, Entry { file: f.boots.filter(|_| f.alone), ..e });
        let v: Vec<_> = found.into_iter().map(own).collect();
        if v.is_empty()
            && let Some((uuid, subvolume)) = crate::disk::whole(self.0)
        {
            let mut v = self.unlisted(&uuid, subvolume.as_deref());
            let len = |e: &Entry| entry_files(e).iter().chain(&e.options).chain(&e.title).map(String::len).sum();
            let n = v.iter().take_while(|(_, e)| fits(len(e), texts)).count();
            if n < v.len() {
                log!("{} entries of {} left out: {}", v.len() - n, self.0.display(), walk::TOO_MUCH);
                v.truncate(n);
            }
            return (v, false);
        }
        (v, true)
    }

    /// What it boots without Boot Loader Specification entries, as the file system `uuid` or its btrfs
    /// `subvolume`: the Linux entries of its GRUB configuration, else the kernels in its /boot.
    pub fn unlisted(self, uuid: &str, subvolume: Option<&str>) -> Vec<(PathBuf, Entry)> {
        unlisted::entries(self, uuid, subvolume)
    }

    /// Whether it has entries: the first one says so, and no more of them is read.
    pub fn found(self) -> bool {
        let ukis = |d: PathBuf| files(&d, "efi").iter().filter_map(|p| self.uki(p)).any(|p| uki::info(&p).is_ok());
        let tree = self.walked();
        let Ok(confs) = walk::confs(&tree);
        confs.iter().any(|(_, at)| matches!(walk::read(&tree, at), Ok(Some(_))))
            || confs.is_empty() && matches!(walk::limines(&tree, &mut TEXTS_MAX.clone()), Ok(v) if !v.is_empty())
            || UKI_DIRS.iter().filter_map(|d| self.real(d)).any(ukis)
    }

    fn walked(self) -> Walked<'a> {
        Walked { root: self, seen: RefCell::default(), unset: RefCell::default() }
    }

    /// `rel` on the root, through no link that leads out of it ([`rooted::real`]).
    pub fn real(self, rel: impl AsRef<Path>) -> Option<PathBuf> {
        rooted::real(self.0, rel).ok()
    }

    /// The file a UKI `listed` in its directory is, a link followed as the root has it.
    fn uki(self, listed: &Path) -> Option<PathBuf> {
        self.real(listed.strip_prefix(self.0).ok()?).filter(|f| f.is_file())
    }

    /// The text of GRUB's file `rel` on the root, or on the ESP of its disk where it is a link to that; None when it is
    /// not there or does not read.
    fn text(self, rel: &str) -> Option<String> {
        let Some(f) = self.real(rel).filter(|f| f.is_file()) else {
            // Only psboot mounts one for it: in the OS the ESP is mounted.
            let on_esp = self.on_esp(rel).filter(|_| self.0 == Path::new(MNT))?;
            return crate::disk::on_esp(self.0, &|esp| Mounted(esp).text(&on_esp));
        };
        let max = if rel.ends_with("grubenv") { ENV_MAX } else { grub::MAX };
        psboot_rt::read_text(&f, max).map_err(|e| log!("{}: {e}", f.display())).ok()
    }

    /// The path on the ESP that GRUB's file `rel` is a link to ([`grub::on_esp`]).
    fn on_esp(self, rel: &str) -> Option<String> {
        let (dir, name) = rel.rsplit_once('/')?;
        grub::on_esp(fs::read_link(self.real(dir)?.join(name)).ok()?.to_str()?).map(String::from)
    }

    /// The entry of `list`, the root's, that boots when none is asked for: the one Limine or GRUB would start, else the
    /// first. One out of tries or without its kernel is passed over.
    pub fn default(self, list: &[(PathBuf, Entry)]) -> usize {
        if let Some(at) = list.iter().position(|(_, e)| e.default && !e.missing) {
            return at;
        }
        let named = match list.first() {
            Some((cfg, _)) if cfg.file_name().is_some_and(|n| n == "grub.cfg") => {
                let uuid = crate::disk::whole(self.0).map(|w| w.0).unwrap_or_default();
                unlisted::default(self, cfg, &uuid, list)
            }
            _ => {
                let want = grub::bls_default(|p| Ok::<_, std::convert::Infallible>(self.text(p))).unwrap_or_default();
                let name = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                want.map(|w| (grub_named(list, name, &w), w)).map(|(at, w)| (w, at))
            }
        };
        let Some((want, at)) = named else { return 0 };
        at.filter(|&i| list[i].1.tries.is_none_or(|t| t.0 > 0)).unwrap_or_else(|| {
            log!("GRUB's default, {want}, is no entry that boots here; booting the first");
            0
        })
    }

    /// The kernel and initrd to kexec: the entry's, its initrds joined in order, or split out of its UKI, the
    /// files it writes for that in `scratch`.
    pub fn boot_files(self, conf: &Path, e: &Entry, scratch: &Path) -> Result<(PathBuf, PathBuf), String> {
        let missing = |what: &str| format!("{what} of {} not found", conf.display());
        if !e.linux.is_empty() {
            let kernel = self.resolve(&e.linux).ok_or_else(|| missing("kernel"))?;
            let initrds: Vec<PathBuf> = e
                .initrd
                .iter()
                .map(|i| self.resolve(i).ok_or_else(|| missing(&format!("initrd {i}"))))
                .collect::<Result<_, _>>()?;
            let initrd = match &initrds[..] {
                [one] => one.clone(),
                all => joined(all, &scratch.join("initrds")).map_err(|err| format!("{}: {err}", conf.display()))?,
            };
            return Ok((kernel, initrd));
        }
        let efi = self.uki_file(e).ok_or_else(|| missing("UKI"))?;
        psboot_rt::open_file(&efi, 0)
            .and_then(|mut f| uki::split_at(&mut f, scratch, e.profile))
            .map_err(|err| format!("{}: {err}", efi.display()))
    }

    /// The entry's UKI, when that is what it boots.
    pub fn uki_file(self, e: &Entry) -> Option<PathBuf> {
        if !e.linux.is_empty() {
            return None;
        }
        e.file.clone().or_else(|| self.resolve(e.efi.as_ref()?))
    }

    /// The same entry after updates: as a [`Layout`] knows it, else the file name; a UKI in EFI/Linux whose name
    /// one in boot/EFI/Linux has too, as EFI/Linux/<name>.
    pub fn entry_id(self, conf: &Path, e: &Entry) -> String {
        self.entry_ids()(conf, e)
    }

    /// [`Mounted::entry_id`] of several entries.
    pub fn entry_ids(self) -> impl Fn(&Path, &Entry) -> String {
        let plain = |p: &Path| counter(&p.file_name().unwrap_or_default().to_string_lossy()).0.to_lowercase();
        let top = self.real(UKI_DIRS[1]);
        // The UKIs in boot/EFI/Linux by their names.
        let boot = LazyCell::new(move || {
            let mut v = BTreeMap::<String, Vec<PathBuf>>::new();
            for f in files(&self.real(UKI_DIRS[0]).unwrap_or_default(), "efi") {
                v.entry(plain(&f)).or_default().push(f);
            }
            v
        });
        // Whether `file` is a UKI in EFI/Linux, and boot/EFI/Linux has another by its name, which systemd-boot names
        // as it does (an ESP's and an XBOOTLDR's).
        let namesake = move |file: &Path| {
            let id = |p: &Path| self.uki(p).as_deref().and_then(file_id);
            file.parent().is_some_and(|d| Some(d) == top.as_deref())
                && boot.get(&plain(file)).is_some_and(|others| others.iter().any(|o| id(o) != id(file)))
        };
        move |conf, e| {
            let args: Vec<&str> = words(e).collect();
            let name = conf.file_name().unwrap_or_default().to_string_lossy();
            let stem = || {
                let dir = if e.id.is_none() && namesake(conf) { format!("{}/", UKI_DIRS[1]) } else { String::new() };
                dir + &id_by(&name, e)
            };
            layout(|l| l.id(self.0, &args)).unwrap_or_else(stem)
        }
    }

    /// psboot.entry=: the entry of `list`, the root's, that `want` names ([`named`]); else [`Mounted::default`].
    pub fn pick<'l>(self, list: &'l [(PathBuf, Entry)], want: Option<&str>) -> Result<&'l (PathBuf, Entry), String> {
        let first = || list.get(self.default(list)).ok_or_else(|| "no BLS entries".to_string());
        let Some(want) = want else { return first() };
        let id = self.entry_ids();
        match list.iter().find(|(p, e)| named(&id(p, e), &loader_id(p, e), want)) {
            Some(x) => Ok(x),
            None => {
                log!("no BLS entry {want}; booting the default one");
                first()
            }
        }
    }

    /// The entry's tree: the root itself, unless a [`Layout`] says otherwise.
    pub fn tree(self, args: &[String]) -> PathBuf {
        self.0.join(tree_of(args).unwrap_or_default().trim_start_matches('/'))
    }

    /// A file an entry names, relative to /boot, which may be a directory of the root, as it is or as the
    /// root's btrfs subvolume moves it ([`crate::fslayout`]); found as the root sees it ([`rooted::real`]), never
    /// out of it.
    pub fn resolve(self, p: &str) -> Option<PathBuf> {
        self.resolve_in(p, crate::disk::subvolume(self.0).as_deref())
    }

    fn resolve_in(self, p: &str, subvolume: Option<&str>) -> Option<PathBuf> {
        let p = p.trim_start_matches('/');
        if Path::new(p).components().any(|c| c == std::path::Component::ParentDir) {
            return None;
        }
        let at = |p: &str| [Path::new("boot").join(p), p.into()];
        crate::fslayout::paths(p, subvolume).flat_map(at).filter_map(|p| self.real(p)).find(|f| f.is_file())
    }
}

/// A root as [`walk`] reads it: what is not to be had is left out, with a line in the log.
struct Walked<'a> {
    root: Mounted<'a>,
    /// The UKIs read: one in another directory too (boot/ is a link to the root, as on a /boot of its own) is one.
    seen: RefCell<BTreeSet<(u64, u64)>>,
    /// The directory of the entries with names that no grubenv sets, and these.
    unset: RefCell<(PathBuf, BTreeSet<String>)>,
}

impl walk::Tree for Walked<'_> {
    type At = PathBuf;
    type Open = fs::File;
    type Error = Infallible;

    fn list(&self, dir: &str, ext: &str) -> Result<Option<Vec<(String, PathBuf)>>, Infallible> {
        let name = |p: PathBuf| (p.file_name().unwrap_or_default().to_string_lossy().into_owned(), p);
        let dir = self.root.real(dir).filter(|d| d.is_dir());
        Ok(dir.map(|d| files(&d, ext).into_iter().map(name).collect()))
    }

    fn text(&self, at: &PathBuf, max: u64) -> Result<String, String> {
        psboot_rt::read_text(at, max).map_err(|e| e.to_string())
    }

    fn find(&self, path: &str) -> Result<Option<PathBuf>, Infallible> {
        Ok(self.root.resolve(path))
    }

    fn uki(&self, at: &PathBuf) -> Option<(PathBuf, String)> {
        let efi = format!("/{}", at.strip_prefix(self.root.0).ok()?.to_string_lossy());
        let file = self.root.uki(at)?;
        self.seen.borrow_mut().insert(file_id(&file)?).then_some((file, efi))
    }

    fn open(&self, at: &PathBuf) -> io::Result<fs::File> {
        psboot_rt::open_file(at, 0)
    }

    fn grubenv(&self) -> Result<Vec<(String, String)>, Infallible> {
        grub::grubenv(|p| Ok(self.root.text(p))).map(Option::unwrap_or_default)
    }

    fn state(&self, key: &str) -> bool {
        state(key)
    }

    fn is(&self, id: &str) -> bool {
        crate::disk::is(self.root.0, id)
    }

    fn left_out(&self, at: &PathBuf, _: walk::Left, why: &str) -> Result<(), Infallible> {
        log!("skipping {}: {why}", at.display());
        Ok(())
    }

    fn no_uki(&self, _: io::Error) -> Result<(), Infallible> {
        Ok(())
    }

    fn keeps_missing(&self) -> Result<bool, Infallible> {
        Ok(true)
    }

    fn unset(&self, at: &PathBuf, names: Vec<String>) {
        let name = |n: &String| n.len() <= 64 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let mut unset = self.unset.borrow_mut();
        unset.0 = at.parent().unwrap_or(at).into();
        unset.1.extend(names.into_iter().filter(name));
    }

    /// Of this boot.
    fn device_url(&self) -> Option<String> {
        psboot_rt::efivar::text("LoaderDeviceURL")
    }

    fn ignored(&self, what: &str) {
        log!("{what}");
    }
}

/// A file's device and inode: the same file by two names has the one.
fn file_id(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

/// `files` one after the other in `to`, each padded to 4 bytes, as the kernel reads concatenated cpio archives;
/// none is an empty archive, which kexec_file_load takes for no initrd.
pub fn joined(files: &[PathBuf], to: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(to.parent().unwrap_or(to))?;
    let mut out = fs::File::create(to)?;
    if files.is_empty() {
        out.write_all(psboot_formats::cpio::EMPTY)?;
    }
    for f in files {
        let n = io::copy(&mut psboot_rt::open_file(f, 0)?, &mut out)?;
        out.write_all(&[0; 3][..(n.next_multiple_of(4) - n) as usize])?;
    }
    Ok(to.to_path_buf())
}

/// How a system lays out what an entry boots on its root, as a plugin knows it.
pub trait Layout: Sync {
    /// The same entry after updates, from its kernel arguments.
    fn id(&self, root: &Path, args: &[&str]) -> Option<String>;
    /// The entry's tree, relative to the root.
    fn tree(&self, args: &[&str]) -> Option<String>;
    /// Names the tree [`Layout::read_tree`] mounts for the entry: entries with one name share the tree.
    fn mounted_tree(&self, _args: &[&str]) -> Option<String> {
        None
    }
    /// The trees on the root `top`, besides the root itself.
    fn trees(&self, _top: &Path) -> Vec<PathBuf> {
        vec![]
    }
    /// Calls `read` with the entry's tree on the root at `top` when the layout must mount the tree to read it, and
    /// unmounts the tree after. None when the tree is a directory or the layout does not know the entry.
    fn read_tree(&self, _top: &Path, _args: &[&str], _read: &mut dyn FnMut(&Path)) -> Option<io::Result<()>> {
        None
    }
    /// The entry's /var, relative to the root, when it is not the root's own.
    fn var(&self, _args: &[&str]) -> Option<String> {
        None
    }
    /// Every /var of the systems on the root `top`, besides the root's own.
    fn vars(&self, _top: &Path) -> Vec<PathBuf> {
        vec![]
    }
}

static LAYOUTS: Mutex<Vec<&'static dyn Layout>> = Mutex::new(Vec::new());

pub fn add_layout(l: &'static dyn Layout) {
    LAYOUTS.lock().unwrap().push(l);
}

fn layout<T>(f: impl Fn(&dyn Layout) -> Option<T>) -> Option<T> {
    LAYOUTS.lock().unwrap().iter().find_map(|l| f(*l))
}

/// [`Layout::trees`] of every layout.
pub fn trees(top: &Path) -> Vec<PathBuf> {
    LAYOUTS.lock().unwrap().iter().flat_map(|l| l.trees(top)).collect()
}

/// A btrfs subvolume, as rootflags= names it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Subvolume<'a> {
    Name(&'a str),
    Id(&'a str),
}

/// The subvolume the last rootflags= names, by its name when it has both.
pub fn subvolume_of(options: &[String]) -> Option<Subvolume<'_>> {
    subvolume_in(options.iter().rev().find_map(|a| a.strip_prefix("rootflags="))?)
}

/// The subvolume the mount options `flags` name, as [`subvolume_of`].
pub fn subvolume_in(flags: &str) -> Option<Subvolume<'_>> {
    let last = |key| flags.rsplit(',').find_map(|o| o.strip_prefix(key));
    last("subvol=").map(Subvolume::Name).or_else(|| last("subvolid=").map(Subvolume::Id))
}

/// The entry's tree relative to its root, as a [`Layout`] knows it.
pub fn tree_of(args: &[String]) -> Option<String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    layout(|l| l.tree(&args))
}

/// [`Layout::mounted_tree`] of the first layout that knows the entry.
pub fn mounted_tree_of(args: &[String]) -> Option<String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    layout(|l| l.mounted_tree(&args))
}

/// The entry's /var relative to its root, as a [`Layout`] knows it.
pub fn var_of(args: &[String]) -> Option<String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    layout(|l| l.var(&args))
}

/// Every /var on the root `top`: its own, then those each [`Layout`] knows.
pub fn vars(top: &Path) -> Vec<PathBuf> {
    let layouts = LAYOUTS.lock().unwrap().clone();
    std::iter::once(top.join("var")).chain(layouts.iter().flat_map(|l| l.vars(top))).collect()
}

/// [`Layout::read_tree`] of the first layout that mounts the entry's tree.
pub fn read_tree(top: &Path, args: &[String], read: &mut dyn FnMut(&Path)) -> Option<io::Result<()>> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let layouts = LAYOUTS.lock().unwrap().clone();
    layouts.iter().find_map(|l| l.read_tree(top, &args, read))
}

pub fn title(conf: &Path, e: &Entry) -> String {
    e.title.clone().unwrap_or_else(|| conf.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_formats::bls::{options, with_uki};

    #[test]
    fn the_last_root_and_its_subvolume() {
        let o = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(root_of(&o("root=UUID=a ro root=UUID=b")), Some("UUID=b"));
        assert_eq!(root_of(&o("ro noroot=x")), None);
        for (options, want) in [
            ("rootflags=subvol=@,compress=zstd:1", Some(Subvolume::Name("@"))),
            ("rootflags=subvol=@ rootflags=subvol=@b", Some(Subvolume::Name("@b"))),
            ("rootflags=subvolid=256", Some(Subvolume::Id("256"))),
            ("rootflags=subvolid=256,subvol=@", Some(Subvolume::Name("@"))),
            ("rootflags=subvol=@ rootflags=noatime", None),
        ] {
            assert_eq!(subvolume_of(&o(options)), want, "{options}");
        }
    }

    #[test]
    fn entry_file_names() {
        let d = root(
            "names",
            &[
                ("loader/entries/a.CONF", "linux /k\n"),
                ("loader/entries/.hidden.conf", "linux /k\n"),
                ("loader/entries/auto-windows.conf", "linux /k\n"),
                ("loader/entries/Auto-x.conf", "linux /k\n"),
                ("loader/entries/conf", "linux /k\n"),
                ("loader/entries/b.conf", "linux /k\n"),
            ],
        );
        let mut names: Vec<_> = Mounted(&d).entries().iter().map(|(p, e)| loader_id(p, e)).collect();
        names.sort();
        assert_eq!(names, ["a.conf", "b.conf"]);
        fs::remove_dir_all(d).unwrap();
    }

    /// psboot's own ESP with a system's entry beside psboot's files: the entry is its one, its kernel and initrd
    /// in a directory under EFI/Linux; psboot's files are no entries.
    #[test]
    fn an_esp_beside_psboot() {
        let entry =
            "title Fedora\nlinux /EFI/Linux/os-ab/vmlinuz\ninitrd /EFI/Linux/os-ab/initrd\noptions root=UUID=2a52 rw\n";
        let d = root(
            "psboot-esp",
            &[
                ("EFI/BOOT/BOOTAA64.EFI", "psboot"),
                ("m1n1/boot.bin", "m1n1"),
                ("psboot/config", "x"),
                ("loader/entries/os-ab.conf", entry),
                ("EFI/Linux/os-ab/vmlinuz", "K"),
                ("EFI/Linux/os-ab/initrd", "I"),
            ],
        );
        assert!(Mounted(&d).found());
        let list = Mounted(&d).entries();
        assert_eq!(list.iter().map(|(c, e)| loader_id(c, e)).collect::<Vec<_>>(), ["os-ab.conf"]);
        let (conf, e) = &list[0];
        let (k, i) = files(&d, conf, e).unwrap();
        assert_eq!((fs::read(k).unwrap(), fs::read(i).unwrap()), (b"K".to_vec(), b"I".to_vec()));
        fs::remove_dir_all(d).unwrap();
    }

    /// What the root `d` boots an entry with, written inside it.
    fn files(d: &Path, conf: &Path, e: &Entry) -> Result<(PathBuf, PathBuf), String> {
        Mounted(d).boot_files(conf, e, &d.join("scratch"))
    }

    /// A root in the temp directory: its files with their text, or the link one is (`-> <target>`).
    fn root(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("psboot-bls-{name}-{}", std::process::id()));
        for (f, text) in files {
            fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            match text.strip_prefix("-> ") {
                Some(to) => std::os::unix::fs::symlink(to, d.join(f)).unwrap(),
                None => fs::write(d.join(f), text).unwrap(),
            }
        }
        d
    }

    #[test]
    fn entries_of_a_root() {
        let d = root(
            "type1",
            &[
                ("boot/loader/entries/a.conf", "title A\nversion 6.2\nlinux /vmlinuz-6.2\ninitrd /initrd-6.2\n"),
                ("boot/loader/entries/b.conf", "version 6.10\nlinux /vmlinuz-6.10\noptions root=LABEL=os rw\n"),
                ("boot/loader/entries/c.conf", "version 6.1\nlinux /none\ninitrd /none\noptions quiet\n"),
                ("boot/loader/entries/neither.conf", "title Neither\n"),
                ("boot/loader/entries/link.conf", "-> a.conf"),
                ("boot/loader/entries/a.txt", "linux /vmlinuz-6.2\n"),
                // An ESP's place, when /boot has none.
                ("loader/entries/esp.conf", "linux /vmlinuz-6.2\n"),
                ("boot/vmlinuz-6.2", "kernel"),
                ("boot/initrd-6.2", "initrd"),
                ("boot/ucode", "UC"),
                ("vmlinuz-6.10", "kernel"),
            ],
        );
        let list = Mounted(&d).entries();
        let names: Vec<_> = list.iter().map(|(p, _)| p.strip_prefix(&d).unwrap().to_str().unwrap()).collect();
        let dir = "boot/loader/entries";
        // c's kernel is not there: systemd-boot leaves it out, psboot puts it last.
        assert_eq!(names, [format!("{dir}/b.conf"), format!("{dir}/a.conf"), format!("{dir}/c.conf")]);
        assert!(Mounted(&d).found());
        let [(b, eb), (a, ea), (c, ec)] = &list[..] else { panic!("{list:?}") };
        assert_eq!([ea.missing, eb.missing, ec.missing], [false, false, true]);
        assert_eq!((title(a, ea), title(b, eb)), ("A".to_string(), b.display().to_string()));
        // Without a Layout (a plugin's), by file name.
        let ids = [Mounted(&d).entry_id(a, ea), Mounted(&d).entry_id(b, eb), Mounted(&d).entry_id(c, ec)];
        assert_eq!(ids, ["a", "b", "c"]);
        // /boot is a directory of the root, or the root itself.
        assert_eq!(files(&d, a, ea), Ok((d.join("boot/vmlinuz-6.2"), d.join("boot/initrd-6.2"))));
        assert_eq!(Mounted(&d).resolve("/vmlinuz-6.10"), Some(d.join("vmlinuz-6.10")));
        // From a btrfs top level, the root mounted as its subvolume.
        assert_eq!(Mounted(&d).resolve_in("/root/boot/vmlinuz-6.2", Some("/root")), Some(d.join("boot/vmlinuz-6.2")));
        assert_eq!(Mounted(&d).resolve("/root/boot/vmlinuz-6.2"), None, "no subvolume: the path is as it says");
        let above = format!("/../../{}/vmlinuz-6.10", d.file_name().unwrap().display());
        assert_eq!(Mounted(&d).resolve(&above), None, "a path that climbs out, even back in");
        // Every initrd, in order, each padded to 4 bytes; none is an empty one.
        let two = Entry { initrd: vec!["/initrd-6.2".into(), "/ucode".into()], ..ea.clone() };
        let (_, joined) = files(&d, a, &two).unwrap();
        assert_eq!(fs::read(joined).unwrap(), b"initrd\0\0UC\0\0");
        let (k, none) = files(&d, b, eb).unwrap();
        assert_eq!((k, fs::read(none).unwrap()), (d.join("vmlinuz-6.10"), psboot_formats::cpio::EMPTY.to_vec()));
        let gone = Entry { initrd: vec!["/initrd-6.2".into(), "/gone".into()], ..two };
        assert_eq!(files(&d, a, &gone), Err(format!("initrd /gone of {} not found", a.display())));
        assert_eq!(files(&d, c, ec), Err(format!("kernel of {} not found", c.display())));
        // An id, its file's name; the first for none, or for one that is not there: a number is no place in the list.
        let pick = |want| Mounted(&d).pick(&list, want).map(|(p, _)| p);
        assert_eq!([pick(Some("a")), pick(Some("b.conf")), pick(Some("c"))], [Ok(a), Ok(b), Ok(c)]);
        assert_eq!([pick(None), pick(Some("gone")), pick(Some("2"))], [Ok(b), Ok(b), Ok(b)]);
        assert_eq!(Mounted(&d).pick(&[], Some("gone")).map(|(p, _)| p), Err("no BLS entries".into()));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn grub_variables() {
        let env = "# GRUB Environment Block\nsaved_entry=f\ntuned_params=mitigations=off\ntuned_initrd=/t.img\n####";
        let d = root(
            "grubenv",
            &[
                ("boot/grub2/grubenv", env),
                (
                    "boot/loader/entries/f.conf",
                    "linux /k\ninitrd /i.img $tuned_initrd\noptions ro $tuned_params ${none}x\n",
                ),
                ("boot/k", "K"),
            ],
        );
        let [(_, e)] = &Mounted(&d).entries()[..] else { panic!() };
        assert_eq!(e.initrd, ["/i.img", "/t.img"]);
        assert_eq!(options(e), ["ro", "mitigations=off", "x"]);
        // Without a grubenv, as GRUB: no variable is set.
        fs::remove_file(d.join("boot/grub2/grubenv")).unwrap();
        let [(_, e)] = &Mounted(&d).entries()[..] else { panic!() };
        assert_eq!(e.initrd, ["/i.img"]);
        assert_eq!(options(e), ["ro", "x"]);
        fs::remove_dir_all(d).unwrap();
    }

    /// EL 8 with UEFI: the grubenv is a link to the ESP, by where that is mounted.
    #[test]
    fn a_grubenv_on_the_esp() {
        let link = "-> ../efi/EFI/redhat/grubenv";
        let d =
            root("grubenv-esp", &[("grub2/grubenv", link), ("esp/EFI/redhat/grubenv", "kernelopts=root=UUID=a ro\n")]);
        fs::create_dir(d.join("efi")).unwrap();
        assert_eq!(Mounted(&d).text("grub2/grubenv"), None);
        let on_esp = Mounted(&d).on_esp("grub2/grubenv").unwrap();
        assert_eq!(Mounted(&d.join("esp")).text(&on_esp).unwrap(), "kernelopts=root=UUID=a ro\n");
        assert_eq!([Mounted(&d).on_esp("esp/EFI/redhat/grubenv"), Mounted(&d).on_esp("grub/grubenv")], [None, None]);
        fs::remove_dir_all(d).unwrap();
    }

    /// An entry that GRUB's variables make too long is left out, the others are not.
    #[test]
    fn grub_variables_without_end() {
        let d = root(
            "grubenv-long",
            &[
                ("boot/grub2/grubenv", &format!("a={}\n", "x".repeat(32 << 10))),
                ("boot/loader/entries/long.conf", &format!("linux /k\noptions {}\n", "$a".repeat(20000))),
                ("boot/loader/entries/a.conf", "linux /k\noptions ro\n"),
            ],
        );
        assert_eq!(Mounted(&d).entries().iter().map(|(p, e)| loader_id(p, e)).collect::<Vec<_>>(), ["a.conf"]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn grubs_default() {
        let entry = |v: &str| format!("title Fedora ({v})\nversion {v}\nlinux /vmlinuz\n");
        let d = root(
            "grub-default",
            &[
                ("grub2/grub.cfg", "load_env\nset default=\"${saved_entry}\"\ninsmod blscfg\nblscfg\n"),
                ("grub2/grubenv", ""),
                ("loader/entries/ab-6.9.conf", &entry("6.9")),
                ("loader/entries/ab-6.10.conf", &entry("6.10")),
                ("loader/entries/ab-6.8+0-3.conf", &entry("6.8")),
                ("vmlinuz", "K"),
            ],
        );
        let r = Mounted(&d);
        let list = r.entries();
        let at = |saved: &str| {
            fs::write(d.join("grub2/grubenv"), format!("# GRUB Environment Block\nsaved_entry={saved}\n####")).unwrap();
            let at = r.default(&list);
            assert_eq!(r.pick(&list, None).unwrap().0, list[at].0);
            list[at].1.version.clone().unwrap()
        };
        assert_eq!([at("ab-6.9"), at("Fedora (6.9)"), at("1"), at("0"), at("")], ["6.9", "6.9", "6.9", "6.10", "6.10"]);
        // Gone, and out of tries.
        assert_eq!([at("ab-6.7"), at("ab-6.8")], ["6.10", "6.10"]);
        // What is asked for by name goes first.
        at("ab-6.9");
        assert_eq!(r.pick(&list, Some("ab-6.10")).unwrap().1.version.as_deref(), Some("6.10"));
        assert_eq!(r.default(&[]), 0);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn limines_entries() {
        let d = root(
            "limine",
            &[
                (
                    "limine.conf",
                    "default_entry: Arch Linux/lts\n/+Arch Linux\n//linux\nprotocol: linux\npath: boot():/k\n\
                     cmdline: root=UUID=a\n//lts\nprotocol: linux\npath: boot():/lts\nmodule_path: boot():/i\n\
                     module_path: boot():/i\n//gone\nprotocol: linux\npath: boot():/gone\n\
                     //other\nprotocol: linux\npath: uuid(1-2):/k\n",
                ),
                ("k", "K"),
                ("lts", "L"),
                ("i", "I"),
            ],
        );
        let r = Mounted(&d);
        assert!(r.found());
        let list = r.entries();
        let ids: Vec<_> = list.iter().map(|(p, e)| (r.entry_id(p, e), e.missing)).collect();
        assert_eq!(
            ids,
            [("arch-linux.linux", false), ("arch-linux.lts", false), ("arch-linux.gone", true)]
                .map(|(i, m)| (i.into(), m))
        );
        assert_eq!((r.default(&list), list[1].1.title.as_deref()), (1, Some("Arch Linux, lts")));
        assert_eq!(r.pick(&list, Some("Arch-Linux.Linux")).unwrap().1.options, ["root=UUID=a"]);
        let (kernel, initrd) = r.boot_files(&list[1].0, &list[1].1, &d.join("scratch")).unwrap();
        assert_eq!((kernel, fs::read_to_string(initrd).unwrap()), (d.join("lts"), "I\0\0\0I\0\0\0".into()));
        // Its file is no entry's: no boot is counted in its name.
        assert!(count_boot(&list[0].0).is_none());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn efi_programs_that_are_not_linux() {
        let d = root(
            "programs",
            &[
                ("loader/entries/shell.conf", "title Shell\nefi /tools/shell.efi\noptions -nostartup\n"),
                ("loader/entries/uki.conf", "efi /EFI/Linux/test.efi\n"),
                ("loader/entries/next.conf", "efi-next-boot /EFI/Linux/test.efi\n"),
                ("loader/entries/gone.conf", "efi /tools/gone.efi\n"),
                ("loader/entries/text.conf", "efi /tools/text.efi\n"),
                ("tools/text.efi", "not a PE"),
                ("EFI/Linux/junk", ""),
            ],
        );
        fs::rename(uki::tests::fake(&d.join("tools"), &[(".text", b"code")]), d.join("tools/shell.efi")).unwrap();
        uki::tests::fake(&d.join("EFI/Linux"), &[(".osrel", b"NAME=Fedora"), (".linux", b"KERNEL")]);
        let list = Mounted(&d).entries();
        let of = |name: &str| &list.iter().find(|(p, _)| p.ends_with(name)).unwrap().1;
        // A PE without a .linux, and what efi-next-boot names; a UKI, a file that is no PE and none are not.
        let programs = ["shell.conf", "next.conf", "uki.conf", "gone.conf", "text.conf"].map(|n| of(n).program);
        assert_eq!(programs, [true, true, false, false, false]);
        let shell = of("shell.conf");
        assert_eq!((shell.title.as_deref(), options(shell)), (Some("Shell"), vec!["-nostartup".to_string()]));
        assert_eq!((of("uki.conf").title.as_deref(), &of("next.conf").title), (Some("Fedora"), &None));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn unified_kernel_images_of_a_root() {
        let d = root(
            "type2",
            &[
                ("loader/entries/named.conf", "title By its entry\nuki /EFI/Linux/test.efi\noptions from=entry\n"),
                ("loader/entries/gone.conf", "efi /EFI/Linux/gone.efi\n"),
                ("EFI/Linux/junk.efi", "not one"),
            ],
        );
        let rel = "PRETTY_NAME=\"Fedora Linux 44\"\nID=fedora\nVERSION_ID=44";
        let parts: [(&str, &[u8]); 3] =
            [(".osrel", rel.as_bytes()), (".cmdline", b"root=LABEL=os rw\n\0"), (".linux", b"KERNEL")];
        let uki = uki::tests::fake(&d.join("EFI/Linux"), &parts);
        let list = Mounted(&d).entries();
        // The one found on its own has its ID for a sort-key, so it is first; then the one with a version.
        let [(found, ef), (named, en), (gone, eg)] = &list[..] else { panic!("{list:?}") };
        assert_eq!(
            (found, named, gone),
            (&uki, &d.join("loader/entries/named.conf"), &d.join("loader/entries/gone.conf"))
        );
        let made = Entry {
            title: Some("Fedora Linux 44".into()),
            version: Some("44".into()),
            sort_key: Some("fedora".into()),
            efi: Some("/EFI/Linux/test.efi".into()),
            file: Some(uki.clone()),
            options: vec!["root=LABEL=os rw".into()],
            osrel: Some(rel.into()),
            ..Default::default()
        };
        assert_eq!(*ef, made);
        assert_eq!(
            (Mounted(&d).entry_id(found, ef), entry_files(ef)),
            ("test".to_string(), vec!["/EFI/Linux/test.efi".to_string()])
        );
        // An entry that names it keeps its own title and options.
        let kept = Entry {
            title: Some("By its entry".into()),
            sort_key: None,
            file: None,
            options: vec!["from=entry".into()],
            ..made
        };
        assert_eq!(*en, kept);
        assert_eq!((eg.title.as_deref(), &eg.osrel, eg.options.len()), (None, &None, 0));
        assert_eq!(files(&d, gone, eg), Err(format!("UKI of {} not found", gone.display())));
        fs::remove_file(d.join("loader/entries/named.conf")).unwrap();
        fs::remove_file(d.join("loader/entries/gone.conf")).unwrap();
        assert!(Mounted(&d).found());
        fs::remove_file(uki).unwrap();
        assert!(!Mounted(&d).found() && Mounted(&d).entries().is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn never_a_file_out_of_the_root() {
        let out = root("out", &[("vmlinuz", "OUT"), ("entries/x.conf", "linux /vmlinuz\n")]);
        uki::tests::fake(&out, &[(".osrel", b"NAME=Out"), (".linux", b"OUT")]);
        let link = |to: &str| format!("-> {}", out.join(to).display());
        let d = root(
            "in",
            &[
                ("boot/vmlinuz-1", "IN"),
                ("boot/vmlinuz-out", &link("vmlinuz")),
                ("boot/vmlinuz-up", "-> ../../../../../../../../../vmlinuz"),
                // An absolute link is the root's own path, not psboot's.
                ("boot/vmlinuz-abs", "-> /boot/vmlinuz-1"),
                ("boot/loader/entries/out.conf", "linux /vmlinuz-out\n"),
                ("boot/loader/entries/abs.conf", "linux /vmlinuz-abs\n"),
                ("EFI/Linux/out.efi", &link("test.efi")),
            ],
        );
        let r = Mounted(&d);
        assert_eq!([r.resolve("/vmlinuz-out"), r.resolve("vmlinuz-up")], [None, None]);
        assert_eq!(r.resolve("/vmlinuz-abs"), Some(d.join("boot/vmlinuz-1")));
        let list = r.entries();
        let got: Vec<_> = list.iter().map(|(p, e)| (loader_id(p, e), files(&d, p, e).map(|(k, _)| k))).collect();
        let conf = d.join("boot/loader/entries/out.conf");
        assert_eq!(
            got,
            [
                ("abs.conf".to_string(), Ok(d.join("boot/vmlinuz-1"))),
                ("out.conf".into(), Err(format!("kernel of {} not found", conf.display())))
            ],
            "no UKI by a link out"
        );
        // Entries in a directory out of the root, by a link: none.
        fs::remove_dir_all(d.join("boot/loader")).unwrap();
        std::os::unix::fs::symlink(&out, d.join("boot/loader")).unwrap();
        assert!(r.entries().is_empty() && !r.found());
        fs::remove_dir_all(d).unwrap();
        fs::remove_dir_all(out).unwrap();
    }

    #[test]
    fn a_unified_kernel_image_by_one_name_in_two_places() {
        let d = root("namesake", &[]);
        let (boot, top) = (d.join("boot/EFI/Linux"), d.join("EFI/Linux"));
        fs::create_dir_all(&boot).unwrap();
        fs::create_dir_all(&top).unwrap();
        uki::tests::fake(&boot, &[(".osrel", b"NAME=Boot\nID=a"), (".linux", b"BOOT")]);
        uki::tests::fake(&top, &[(".osrel", b"NAME=Top\nID=a"), (".linux", b"TOP")]);
        // Two entries, each booting its own file; systemd-boot's id is the file's name for both, psboot's differs.
        let list = Mounted(&d).entries();
        let got: Vec<_> = list
            .iter()
            .map(|(p, e)| {
                let k = fs::read(files(&d, p, e).unwrap().0).unwrap();
                (e.title.clone().unwrap(), loader_id(p, e), Mounted(&d).entry_id(p, e), k)
            })
            .collect();
        let want = |t: &str, id: &str, k: &[u8]| (t.to_string(), "test.efi".to_string(), id.to_string(), k.to_vec());
        assert_eq!(got, [want("Boot", "test", b"BOOT"), want("Top", "EFI/Linux/test", b"TOP")]);
        assert_eq!(Mounted(&d).pick(&list, Some("EFI/Linux/test")).unwrap().1.title.as_deref(), Some("Top"));
        // The one file by both names (boot/ a link to the root, as on a /boot of its own): one entry.
        fs::remove_dir_all(d.join("boot")).unwrap();
        std::os::unix::fs::symlink(".", d.join("boot")).unwrap();
        let list = Mounted(&d).entries();
        let got: Vec<_> = list.iter().map(|(p, e)| (e.title.clone().unwrap(), Mounted(&d).entry_id(p, e))).collect();
        assert_eq!(got, [("Top".to_string(), "test".to_string())]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn boot_counting() {
        assert_eq!(counter("a+3.conf"), ("a.conf".into(), Some((3, 0))));
        assert_eq!(counter("a-b+0-4.efi"), ("a-b.efi".into(), Some((0, 4))));
        assert_eq!([counter("a+x.conf").1, counter("a+3-.conf").1, counter("a.conf").1], [None, None, None]);
        assert_eq!(
            [next("a+3.conf"), next("a+1-2.conf"), next("a+0-3.conf")].map(Option::unwrap),
            ["a+2-1.conf", "a+0-3.conf", "a+0-4.conf"]
        );
        let d = root(
            "count",
            &[
                ("boot/loader/entries/old+0-3.conf", "title Bad\nversion 9\nlinux /k\n"),
                ("boot/loader/entries/new+2-1.conf", "title New\nversion 2\nlinux /k\n"),
                ("boot/loader/entries/plain.conf", "title Plain\nversion 1\nlinux /k\n"),
            ],
        );
        let list = Mounted(&d).entries();
        let ids: Vec<_> = list.iter().map(|(p, e)| (loader_id(p, e), Mounted(&d).entry_id(p, e), e.tries)).collect();
        assert_eq!(
            ids,
            [
                ("plain.conf".to_string(), "plain".to_string(), None),
                ("new.conf".into(), "new".into(), Some((2, 1))),
                ("old.conf".into(), "old".into(), Some((0, 3))),
            ]
        );
        let to = count_boot(&list[1].0).unwrap().unwrap();
        assert_eq!(loader_path(&d, &to).unwrap(), "\\loader\\entries\\new+1-2.conf");
        assert!(d.join("boot/loader/entries/new+1-2.conf").is_file());
        assert!(count_boot(&list[0].0).is_none());
        // Never over an entry there already.
        fs::write(d.join("boot/loader/entries/new+0-3.conf"), "linux /other\n").unwrap();
        assert_eq!(count_boot(&to).unwrap().unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(to.is_file() && fs::read(d.join("boot/loader/entries/new+0-3.conf")).unwrap() == b"linux /other\n");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn names_and_versions_of_a_unified_kernel_image() {
        let made = |osrel: &str| {
            let i = uki::Info { cmdline: String::new(), osrel: osrel.into(), profiles: 1, profile: String::new() };
            let e = with_uki(Entry::default(), Some(i));
            (e.title, e.version)
        };
        let some = |t: &str, v: &str| (Some(t.to_string()), Some(v.to_string()));
        assert_eq!(made("ID=os\nBUILD_ID=7\nNAME=N\nVERSION_ID=1"), some("N", "1"));
        assert_eq!(made("ID=os\nIMAGE_ID=img\nVERSION=2 (two)\nIMAGE_VERSION=3"), some("img", "3"));
        assert_eq!(made("ID=os\nBUILD_ID=7"), some("os", "7"));
        assert_eq!(made("ID=a\nID=b"), (Some("b".into()), None), "the last of a key");
        // One that its os-release does not name is not found on its own.
        let d = root("unnamed", &[]);
        fs::create_dir_all(d.join("EFI/Linux")).unwrap();
        uki::tests::fake(&d.join("EFI/Linux"), &[(".osrel", b"VERSION_ID=1"), (".linux", b"K")]);
        assert!(Mounted(&d).entries().is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn profiles_of_a_unified_kernel_image() {
        let d = root("profiles", &[("loader/entries/p.conf", "uki /EFI/Linux/test.efi\nprofile 1\n")]);
        let parts: [(&str, &[u8]); 9] = [
            (".osrel", b"NAME=Fedora\nID=fedora"),
            (".cmdline", b"base"),
            (".linux", b"KERNEL"),
            (".profile", b"ID=default"),
            (".profile", b"ID=rescue\nTITLE=Rescue"),
            (".cmdline", b"rescue"),
            (".initrd", b"CPIO"),
            (".profile", b"ID=hidden\nCONDITION_TPM=yes\nCONDITION_SECUREBOOT=yes"),
            (".profile", b""),
        ];
        fs::create_dir_all(d.join("EFI/Linux")).unwrap();
        let uki = uki::tests::fake(&d.join("EFI/Linux"), &parts);
        let list = Mounted(&d).entries();
        let got: Vec<_> = list
            .iter()
            .map(|(p, e)| (loader_id(p, e), e.title.clone().unwrap_or_default(), options(e).join(" ")))
            .collect();
        let want = [
            ("test.efi", "Fedora", "base"),
            ("test.efi@rescue", "Fedora (Rescue)", "rescue"),
            ("test.efi@3", "Fedora (Profile #4)", "base"),
            ("p.conf", "Fedora (Rescue)", "rescue"),
        ];
        assert_eq!(got, want.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string())));
        let (k, i) = files(&d, &uki, &list[1].1).unwrap();
        assert_eq!((fs::read(k).unwrap(), fs::read(i).unwrap()), (b"KERNEL".to_vec(), b"CPIO".to_vec()));
        let (_, i) = files(&d, &uki, &list[0].1).unwrap();
        assert_eq!(fs::read(i).unwrap(), psboot_formats::cpio::EMPTY);
        fs::remove_dir_all(d).unwrap();
    }
}
