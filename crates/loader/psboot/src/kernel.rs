//! Another kernel (docs/kernel-bundle.md): an entry whose image's kernel is not one the machine runs boots the kernel bundle in
//! its root's /var ([`psboot_formats::kernel_bundle`]) instead, with the entry's own initramfs and the bundle's
//! archive after it. An update keeps the bundle before it that started: "Previous kernel" beside an entry's versions
//! boots it on that one, and so does psboot itself once the new one failed to start [`TRIES`] times. A system that has
//! none (a live image, one just installed from it) boots the one in psboot's own directory ([`OWN_BUNDLE`]).
use crate::boot::add;
use crate::{Boot, MNT, Plugin, Root, bls, cpio, disk, failed_boot, log, modules, policy, ui};
use psboot_blk::root::{Disks, Sysfs, members};
use psboot_core::bls::Subvolume;
use psboot_core::kernel_bundle::{configs, native, other_init};
use psboot_core::rooted;
use psboot_formats::kernel_bundle::{self as bundle, words};
use std::ffi::CStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

mod packages;

/// More than a bundle's text files or an fstab have.
const TEXT_MAX: u64 = 64 << 10;

/// Where the root is mounted when the entries came from another file system (a /boot partition, an ESP).
const ROOT: &str = "/run/psboot-kernel-root";
const ROOT_C: &CStr = c"/run/psboot-kernel-root";
/// Where a /var that is not on the root's mount is.
const VAR: &str = "/run/psboot-kernel-var";
const VAR_C: &CStr = c"/run/psboot-kernel-var";
/// Where the ESP psboot was started from is mounted for the bundle's [`bundle::ESP`] files.
const ESP: &str = "/run/psboot-kernel-esp";
const ESP_C: &CStr = c"/run/psboot-kernel-esp";

/// Where psboot's own directory is mounted, and the bundle in it, which psboot-install puts there.
const HOME: &str = "/run/psboot-kernel-home";
const HOME_C: &CStr = c"/run/psboot-kernel-home";
const OWN_BUNDLE: &str = "kernel";

/// psboot.kernel=: `auto` (the default) boots the bundle for an image whose kernel is not one the machine runs,
/// `previous` the same with the bundle kept before it where there is one, `bundle` for any entry with one, `entry`
/// never.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Auto,
    Previous,
    Bundle,
    Entry,
}

impl Mode {
    /// psboot's own option, else the entry's.
    fn of(options: &[String]) -> Mode {
        let entry = || options.iter().rev().find_map(|a| a.strip_prefix("psboot.kernel=")).map(String::from);
        match psboot_core::option("kernel").or_else(entry).as_deref() {
            Some("previous") => Mode::Previous,
            Some("bundle") => Mode::Bundle,
            Some("entry") => Mode::Entry,
            Some("auto") | None => Mode::Auto,
            Some(other) => {
                log!("psboot.kernel={other}: not auto, previous, bundle or entry; auto");
                Mode::Auto
            }
        }
    }
}

/// How often a new bundle is tried before the one kept boots: fewer than an entry's own tries (3 as a rule), so that the
/// kernel's failures do not use those up.
const TRIES: u32 = 2;
/// The arguments of a boot that counts: a kernel that panics, or finds no root in dracut's initramfs, restarts.
const TRIED: [&str; 3] = ["panic=30", "rd.shell=0", "rd.emergency=reboot"];

/// What runs before the initramfs' own /init where that starts none of the archive's units.
const INIT: &str = "usr/lib/psboot-kernel/init";
/// More of [`INIT`]'s directory, by name.
type Files = [(&'static str, &'static str)];
/// For a system whose init is not systemd.
const OTHER_INIT: &Files = &[("init", include_str!("kernel/init.sh"))];
/// For an initramfs of busybox and a script, whose system may run systemd (namiOS').
const BUSYBOX: &Files = &[
    ("init", include_str!("kernel/busybox/init.sh")),
    ("switch_root.sh", include_str!("kernel/busybox/switch_root.sh")),
    ("start.sh", include_str!("kernel/busybox/start.sh")),
];

/// Why an entry boots no bundle.
const OWN: &str = "It boots its own kernel, not a kernel bundle.";
const SEALED: &str = "Under Secure Boot it boots its own kernel only.";

/// The text of `rel` on the root `root`, as the root itself sees it. A disk's file is not trusted: a link out of the
/// root, what is no regular file and more than [`TEXT_MAX`] are errors.
fn text(root: &Path, rel: impl AsRef<Path>) -> io::Result<String> {
    psboot_rt::read_text(rooted::real(root, rel)?, TEXT_MAX)
}

/// A /var: `at` on the root `root`, which no link in it leads out of.
struct Var {
    root: PathBuf,
    at: PathBuf,
}

impl Var {
    fn new(root: impl Into<PathBuf>, at: impl Into<PathBuf>) -> Var {
        Var { root: root.into(), at: at.into() }
    }

    fn real(&self, rel: impl AsRef<Path>) -> io::Result<PathBuf> {
        rooted::real(&self.root, self.at.join(rel))
    }

    fn has_dir(&self, rel: &str) -> bool {
        self.real(rel).is_ok_and(|d| d.is_dir())
    }

    /// The regular file `rel`.
    fn file(&self, rel: impl AsRef<Path>) -> Option<PathBuf> {
        self.real(rel).ok().filter(|f| f.is_file())
    }

    /// [`text`] of `rel`; None without one.
    fn text(&self, rel: impl AsRef<Path>) -> io::Result<Option<String>> {
        match text(&self.root, self.at.join(rel)) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Which of a /var's bundles.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Which {
    /// The latest; the one kept when that did not start.
    Auto,
    /// The one [`Which::Auto`] is not.
    Other,
    /// The one kept, else the latest.
    Previous,
}

/// A bundle's files, in `dir` of a /var; `at` is that directory.
struct Bundle {
    dir: &'static str,
    at: PathBuf,
    kernel: PathBuf,
    archive: PathBuf,
    args: Vec<String>,
    native: Vec<String>,
    esp: Vec<String>,
    release: String,
    digests: String,
    /// What its [`bundle::TRIES`] says.
    tried: String,
    /// The tries it has left, where there is one kept to boot after them; None: none are counted.
    tries: Option<u32>,
}

impl Bundle {
    fn of(var: &Var, which: Which) -> Option<Bundle> {
        let (latest, kept) = (Bundle::at(var, bundle::DIR), Bundle::kept(var));
        let Some(kept) = kept else {
            return match which {
                Which::Auto => latest,
                Which::Other => None,
                Which::Previous => Bundle::at(var, bundle::PREVIOUS).or(latest),
            };
        };
        let latest = latest.map(|b| Bundle { tries: b.left(), ..b });
        let failed = latest.as_ref().is_none_or(|b| b.tries == Some(0));
        if which == Which::Previous || (which == Which::Auto) == failed { Some(kept) } else { latest }
    }

    /// The tries left of [`TRIES`]; None once a system came up on it, and without digests, by which one knows it.
    fn left(&self) -> Option<u32> {
        (!self.digests.is_empty() && self.tried != bundle::GOOD)
            .then(|| self.tried.parse().map_or(TRIES, |t: u32| t.min(TRIES)))
    }

    /// The one kept in `var`, when it is another than the latest, or that is of a format this psboot does not know.
    fn kept(var: &Var) -> Option<Bundle> {
        let kept = Bundle::at(var, bundle::PREVIOUS)?;
        match Bundle::at(var, bundle::DIR) {
            Some(latest) => (kept.digests.is_empty() || kept.digests != latest.digests).then_some(kept),
            None => (!Bundle::known(var, bundle::DIR)).then_some(kept),
        }
    }

    /// Whether the bundle in `dir` is of a format this psboot reads.
    fn known(var: &Var, dir: &str) -> bool {
        var.text(Path::new(dir).join(bundle::FORMAT)).is_ok_and(|f| bundle::readable(f.as_deref()))
    }

    /// The one in psboot's own directory, mounted on [`HOME`].
    fn own() -> Option<Bundle> {
        let dev = psboot_core::home::device()?;
        if !read_only(&dev, HOME_C, None, false) {
            return None;
        }
        let home = Path::new(HOME);
        psboot_core::home::on(&dev, home).and_then(|dir| Bundle::at(&Var::new(home, dir), OWN_BUNDLE))
    }

    /// This one, its tries counted when psboot's `own` is another: a /var's first bundle has none kept, and that one
    /// boots in its place once it failed.
    fn or_own(self, own: impl FnOnce() -> Option<Bundle>) -> Bundle {
        let left = if self.dir == bundle::DIR && self.tries.is_none() { self.left() } else { None };
        let Some(left) = left else { return self };
        match own().filter(|o| o.digests != self.digests) {
            Some(own) if left == 0 => own,
            Some(_) => Bundle { tries: Some(left), ..self },
            None => self,
        }
    }

    /// Where it is, as a message says it.
    fn place(&self) -> String {
        if self.dir == OWN_BUNDLE { "psboot's own directory".into() } else { format!("its /var/{}", self.dir) }
    }

    fn at(var: &Var, name: &'static str) -> Option<Bundle> {
        let file = |f: &str| Path::new(name).join(f);
        let (kernel, archive) = (var.file(file(bundle::KERNEL))?, var.file(file(bundle::ARCHIVE))?);
        let at = var.real(name).ok()?;
        if !Bundle::known(var, name) {
            log!("{}: a kernel bundle for a newer psboot, not booted", at.display());
            return None;
        }
        let text = |f: &str| {
            let text = var.text(file(f)).inspect_err(|e| log!("{}: {f}: {e}; not booted", at.display()));
            Some(text.ok()?.unwrap_or_default().trim().to_string())
        };
        Some(Bundle {
            dir: name,
            kernel,
            archive,
            args: words(&text(bundle::CMDLINE)?),
            native: words(&text(bundle::NATIVE)?),
            esp: words(&text(bundle::ESP)?),
            release: text(bundle::RELEASE)?,
            digests: text(bundle::DIGESTS)?,
            tried: text(bundle::TRIES)?,
            tries: None,
            at,
        })
    }
}

/// `more` added to the entry's kernel arguments, each whose key those do not name already; as extra arguments too,
/// which a platform's trampoline adds to the entry's own.
fn add_args(options: &mut Vec<String>, extra: &mut Vec<String>, more: &[String]) {
    let key = |a: &str| a.split_once('=').map_or(a, |(k, _)| k).to_string();
    let named: Vec<String> = options.iter().take_while(|a| *a != "--").map(|a| key(a)).collect();
    let more: Vec<String> = more.iter().filter(|a| !named.contains(&key(a))).cloned().collect();
    extra.extend(more.iter().cloned());
    add(options, more);
}

/// [`disk::node`] of a root or a /var, which may be on a disk whose driver a boot without a menu did not load. One not
/// there is not waited for where a volume of LUKS or LVM, which psboot did not open, may have it.
fn node(spec: &str) -> Option<PathBuf> {
    let by_id = ["UUID=", "PARTUUID=", "LABEL=", "PARTLABEL=", "/dev/disk/by-"].iter().any(|k| spec.starts_with(k));
    let wait = || by_id && !Sysfs.devices().iter().any(|d| volume(d)) && modules::every_disk();
    disk::node(spec).or_else(|| wait().then(|| disk::node(spec))?)
}

/// Whether `dev` is LUKS' or a physical volume of LVM's.
fn volume(dev: &Path) -> bool {
    let mut b = [0; 1024];
    let read = fs::File::open(dev).and_then(|mut f| io::Read::read_exact(&mut f, &mut b));
    read.is_ok() && (b.starts_with(b"LUKS\xba\xbe") || b[512..].starts_with(b"LABELONE"))
}

/// The root's file system for `options`: /mnt when `has` finds it there, else the one the last `root=` names, as the
/// kernel takes it, on [`ROOT`].
fn root(options: &[String], has: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    if has(Path::new(MNT)) {
        return Some(MNT.into());
    }
    let dev = bls::root_of(options).and_then(node)?;
    on_root(&dev, None, |r, _| has(r).then(|| r.into()))
}

/// What `find` finds of `dev` on [`ROOT`], mounted for `subvol` as [`read_only`] does. A root without it is only
/// looked at; the journal of one with it is replayed, as [`crate::mount`] does for the root that boots, and `find`
/// told so.
fn on_root<T>(dev: &Path, subvol: Option<Subvolume>, find: impl Fn(&Path, bool) -> Option<T>) -> Option<T> {
    let pass = |replay| {
        let found = read_only(dev, ROOT_C, subvol, replay).then(|| find(Path::new(ROOT), replay)).flatten();
        if found.is_none() || !replay {
            unmount_root();
        }
        found
    };
    pass(false).and_then(|_| pass(true))
}

/// `dev` on `at`, its journal replayed or not: btrfs' top level for a `subvol` by name, the subvolume itself by id.
fn read_only(dev: &Path, at: &CStr, subvol: Option<Subvolume>, replay: bool) -> bool {
    let dir = psboot_rt::text(at);
    let peek = || match subvol {
        Some(Subvolume::Id(id)) => mount_id(dev, at, id, false),
        _ => disk::peek_at(dev, dir, subvol.is_some()),
    };
    let mounted = fs::create_dir_all(dir).and_then(|()| match (replay, subvol) {
        (false, _) => peek(),
        (true, Some(Subvolume::Id(id))) => mount_id(dev, at, id, true).or_else(|_| peek()),
        (true, Some(Subvolume::Name(_))) => disk::mount_top_at(dev, dir).or_else(|_| peek()),
        (true, None) => disk::mount_at(dev, dir, libc::MS_RDONLY).or_else(|_| peek()),
    });
    mounted.inspect_err(|e| log!("{}: {e}", dev.display())).is_ok()
}

/// The btrfs subvolume with the id `id`, read-only, its log replayed or not: not when the system hibernated.
fn mount_id(dev: &Path, at: &CStr, id: &str, replay: bool) -> io::Result<()> {
    let mut data = members(&Sysfs, dev);
    data.push(format!("subvolid={id}"));
    if !replay || disk::hibernated_for(dev) {
        data.push("rescue=nologreplay".into());
    }
    disk::mount_ro(&dev.to_string_lossy(), at, c"btrfs", Some(&data.join(",")))
}

/// An entry's bundle, and whether its image's kernel is one the machine runs (None: not known).
struct Found {
    bundle: Bundle,
    native: Option<bool>,
    /// [`INIT`] and its files, where the archive's units do not start by themselves.
    init: &'static Files,
}

impl Found {
    fn wanted(&self, mode: Mode) -> bool {
        mode == Mode::Bundle || self.native == Some(false)
    }

    /// The entry's own bundle. `kernel` is the entry's kernel, or its UKI.
    fn of(title: &str, options: &[String], kernel: &Path, which: Which) -> Option<Found> {
        Found::with(title, options, kernel, &|var| var.has_dir(bundle::DIR), |var| Bundle::of(var, which))
    }

    /// psboot's own bundle for a system that has none. An entry whose root is not there is a live image's, or a system's
    /// whose root psboot does not open; with no root= and no `initrd` it is another program (memtest).
    fn own(title: &str, options: &[String], kernel: &Path, initrd: &Path) -> Option<Found> {
        let mut own = Some(Bundle::own()?);
        let root = bls::root_of(options);
        if root.and_then(node).is_some()
            && let Some(found) = Found::with(title, options, kernel, &|var| var.has_dir("."), |_| own.take())
        {
            return Some(found);
        }
        if root.is_none() && fs::metadata(initrd).map_or(0, |m| m.len()) <= cpio::EMPTY.len() as u64 {
            return None;
        }
        let bundle = own?;
        // An image system's install gave it a bundle when it needs one.
        let known = native(&packages::beside(kernel), &bundle.native);
        let known = known.or_else(|| bls::var_of(options).is_none().then_some(false));
        // Read for the few systems that name no root.
        let busybox = root.is_none() && psboot_core::cpio::busybox_init(initrd).unwrap_or(false);
        Some(Found { bundle, native: known, init: if busybox { BUSYBOX } else { &[] } })
    }

    /// The bundle `pick` gives for the entry's /var, where `has` finds what it looks for. A system whose layout knows
    /// that /var (bootc's) has its image in the entry's tree; else the root is the image.
    fn with(
        title: &str,
        options: &[String],
        kernel: &Path,
        has: &dyn Fn(&Var) -> bool,
        pick: impl FnOnce(&Var) -> Option<Bundle>,
    ) -> Option<Found> {
        if let Some(var) = bls::var_of(options) {
            let root = root(options, |r| has(&Var::new(r, &var)))?;
            let bundle = pick(&Var::new(&root, &var))?;
            let mut known = None;
            match bls::tree_of(options) {
                Some(t) => {
                    let tree = rooted::real(&root, t).map(|t| configs(&t, None)).unwrap_or_default();
                    known = native(&tree, &bundle.native);
                }
                None => {
                    let read =
                        bls::read_tree(&root, options, &mut |t| known = native(&configs(t, None), &bundle.native));
                    if let Some(Err(e)) = read {
                        log!("{title}: its kernel not known ({e})");
                    }
                }
            }
            return Some(Found { bundle, native: known, init: &[] });
        }
        let (root, var) = packages::root_and_var(options, has)?;
        let bundle = pick(&var)?;
        let known = native(&packages::configs(&root, kernel), &bundle.native);
        // Arch's kernels have no configuration beside them: a bundle put in their root is there to boot. An entry
        // without a root= is another program (memtest).
        let known = known.or_else(|| bls::root_of(options).map(|_| false));
        Some(Found { bundle, native: known, init: if other_init(&root, options) { OTHER_INIT } else { &[] } })
    }
}

/// Boots the bundle in an entry's /var for an image whose kernel is not one the machine runs.
pub struct Kernel(Mutex<State>);

pub static KERNEL: Kernel = Kernel(Mutex::new(State { scanning: vec![], kept: vec![], ukis: vec![], picked: None }));

struct State {
    /// The bundles besides the one that boots ([`Which::Other`]): of the scan under way, and of the last one.
    scanning: Vec<Kept>,
    kept: Vec<Kept>,
    /// The systems whose entries are all UKIs.
    ukis: Vec<disk::System>,
    /// The entry picked to boot on its other bundle: its root and id.
    picked: Option<(PathBuf, String)>,
}

/// A bundle besides the one that boots: its root, its /var there, its kernel's release, and whether it is the latest.
struct Kept {
    dev: PathBuf,
    var: PathBuf,
    release: String,
    latest: bool,
}

/// Whether the entry `e` in `conf`, on the root of `dev` on /mnt, boots a bundle of its /var; else why not.
fn boots(dev: &Path, conf: &Path, e: &bls::Entry, args: &[String], which: Which) -> Result<(), &'static str> {
    // As it boots: an entry on an ESP may name no root=.
    let (title, options) = (bls::title(conf, e), crate::arguments(&crate::opts(), args, dev, bls::options(e)).0);
    let mode = Mode::of(&options);
    let uki = bls::mounted().uki_file(e);
    if policy().locked && uki.is_some() {
        return Err(SEALED);
    }
    if mode == Mode::Entry {
        return Err(OWN);
    }
    let file = uki.or_else(|| bls::mounted().resolve(&e.linux)).unwrap_or_default();
    let found = Found::of(&title, &options, &file, which);
    unmount();
    found.filter(|f| f.wanted(mode)).map(drop).ok_or(OWN)
}

impl Kernel {
    /// Whether the entry `e` in `conf`, on the root of `dev` on /mnt, boots the bundle in its /var, which psboot-stub does
    /// not see.
    pub(crate) fn boots_bundle(&self, dev: &Path, conf: &Path, e: &bls::Entry) -> bool {
        boots(dev, conf, e, &[], Which::Auto).is_ok()
    }
}

/// The systems of `roots` whose entries are all UKIs, by the entries' names.
fn ukis(roots: &[Root]) -> Vec<disk::System> {
    let entries = || roots.iter().flat_map(|r| &r.entries).filter_map(|e| Some((e.system.as_ref()?, &e.name)));
    let uki = |name: &str| name.ends_with(".efi") || name.contains(".efi@");
    let mut all: Vec<disk::System> = vec![];
    for (s, _) in entries() {
        if !all.contains(s) && entries().filter(|(of, _)| *of == s).all(|(_, name)| uki(name)) {
            all.push(s.clone());
        }
    }
    all
}

impl Plugin for Kernel {
    fn name(&self) -> &'static str {
        "kernel-bundle"
    }

    fn options(&self) -> &'static [&'static str] {
        &["kernel"]
    }

    fn scanning(&self, dev: &Path, root: &Path) {
        let kept = |v: PathBuf| {
            let var = v.strip_prefix(root).ok()?;
            let Bundle { release, dir, .. } = Bundle::of(&Var::new(root, var), Which::Other)?;
            Some(Kept { dev: dev.into(), var: var.into(), release, latest: dir == bundle::DIR })
        };
        self.0.lock().unwrap().scanning.extend(bls::vars(root).into_iter().filter_map(kept));
    }

    fn scanned(&self, roots: &[Root]) {
        let mut s = self.0.lock().unwrap();
        s.kept = std::mem::take(&mut s.scanning);
        s.ukis = ukis(roots);
    }

    fn variants(&self, system: &disk::System) -> Vec<ui::Item> {
        let var = Path::new(system.var.as_deref().unwrap_or("var"));
        let s = self.0.lock().unwrap();
        let own = psboot_core::option("kernel").as_deref() == Some("entry");
        let off = if policy().locked && s.ukis.contains(system) { Some(SEALED) } else { own.then_some(OWN) };
        let item = |k: &Kept| {
            let (title, root) = match k.latest {
                true => ("Newest kernel", "Its last update's kernel, which did not start"),
                false => ("Previous kernel", "The kernel from before its last update"),
            };
            ui::Item {
                title: title.into(),
                root: off.unwrap_or(root).into(),
                off: off.is_some(),
                value: k.release.clone(),
                section: "Kernel".into(),
                ..Default::default()
            }
        };
        s.kept.iter().filter(|k| k.dev == system.root && k.var == var).map(item).take(1).collect()
    }

    fn variant(&self, _v: usize, dev: &Path, conf: &Path, e: &bls::Entry, args: &[String]) -> Result<(), String> {
        boots(dev, conf, e, args, Which::Other)?;
        self.0.lock().unwrap().picked = Some((dev.into(), bls::mounted().entry_id(conf, e)));
        Ok(())
    }

    fn prepare(&self, b: &mut Boot) {
        let picked = self.0.lock().unwrap().picked.take().is_some_and(|(dev, id)| dev == b.dev && id == b.id);
        let mode = Mode::of(&b.options);
        let which = match mode {
            _ if picked => Which::Other,
            Mode::Previous => Which::Previous,
            _ => Which::Auto,
        };
        let kernel = |b: &Boot| b.stub.uki_file().unwrap_or(&b.kernel).to_path_buf();
        let own = !picked && !policy().locked;
        let find = |b: &Boot| {
            let found = Found::of(&b.title, &b.options, &kernel(b), which);
            if !own {
                return found;
            }
            match found {
                Some(f) => Some(Found { bundle: f.bundle.or_own(Bundle::own), ..f }),
                None => {
                    unmount();
                    Found::own(&b.title, &b.options, &kernel(b), &b.initrd)
                }
            }
        };
        let (how, scratch) = (How { mode, picked, locked: policy().locked }, Path::new(psboot_rt::SCRATCH));
        swap(b, how, scratch, find).unwrap_or_else(|e| failed_boot(e));
    }
}

/// How an entry boots: as psboot.kernel= says, on the bundle `picked` in the menu, or `locked` down.
struct How {
    mode: Mode,
    picked: bool,
    locked: bool,
}

/// What finding an entry's bundle mounted, if anything.
fn unmount() {
    unmount_root();
    disk::umount(HOME_C);
}

fn unmount_root() {
    disk::umount(VAR_C);
    disk::umount(ROOT_C);
}

/// `b`'s kernel, initrd and arguments as the bundle has them when it is to boot. Locked down, a UKI was checked
/// whole and its files are not replaced by unsigned ones from /var. An error when the bundle does not boot and the
/// entry's own kernel is not to: it does not run, or the bundle was picked.
fn swap(b: &mut Boot, how: How, scratch: &Path, find: impl Fn(&Boot) -> Option<Found>) -> Result<(), String> {
    let own = |why: &str| if how.picked { Err(why.to_string()) } else { Ok(()) };
    if how.mode == Mode::Entry {
        return own(OWN);
    }
    if how.locked && b.stub.is_uki() {
        log!("{}: a UKI under Secure Boot boots its own kernel, not a kernel bundle", b.title);
        return own(SEALED);
    }
    let mut found = find(b);
    // rdinit= runs a script of the initramfs' shell, and then its /init; without one the kernel mounts root= itself.
    if let Some(f) = found.as_mut().filter(|f| !f.init.is_empty() && f.wanted(how.mode))
        && !psboot_core::cpio::has_init(&b.initrd).unwrap_or(true)
    {
        log!("{}: no initramfs, so the system gets no modules of the kernel bundle", b.title);
        f.init = &[];
    }
    // One that cannot be staged used a try too: twice, and the one kept boots.
    let staged = found.as_ref().filter(|f| f.wanted(how.mode)).map(|f| {
        let (counted, to) = (count(f), scratch.join("bundle"));
        // The menu's next boot needs the memory.
        let files = stage(f, &b.initrd, &to).inspect_err(|_| drop(fs::remove_dir_all(&to)));
        let mut args = f.bundle.args.clone();
        args.extend((!f.init.is_empty()).then(|| format!("rdinit=/{INIT}")));
        (counted, files, args, f.bundle.place())
    });
    unmount();
    match staged {
        None => own(OWN),
        Some((counted, Ok((kernel, initrd)), mut args, place)) => {
            log!("{}: booting the kernel in {place}", b.title);
            (b.kernel, b.initrd) = (kernel, initrd);
            b.stub.other_kernel();
            args.extend(TRIED.iter().filter(|_| counted).map(|a| a.to_string()));
            if !b.stub.sealed {
                add_args(&mut b.options, &mut b.extra, &args);
            }
            Ok(())
        }
        Some((_, Err(e), _, place)) => {
            if how.picked || found.is_some_and(|f| f.native == Some(false)) {
                return Err(format!("cannot boot the kernel in {place}: {e}"));
            }
            log!("the kernel in {place} not staged ({e}): booting the entry's");
            Ok(())
        }
    }
}

/// Takes one of the bundle's tries before it boots ([`Bundle::tries`]), on its root's disk; whether it did.
fn count(f: &Found) -> bool {
    let Some(left) = f.bundle.tries.and_then(|t| t.checked_sub(1)) else { return false };
    let on = |(dir, _): &(&str, _)| f.bundle.at.starts_with(dir);
    let at = [(ROOT, ROOT_C), (VAR, VAR_C)].into_iter().find(on).map_or(psboot_rt::MNT_C, |(_, at)| at);
    // It says why.
    if !disk::remount_rw_at(at) {
        return false;
    }
    let written = psboot_core::config::replace(&f.bundle.at.join(bundle::TRIES), format!("{left}\n").as_bytes());
    disk::remount_ro_at(at);
    match &written {
        Ok(()) => log!("the kernel {} is new: try {} of {TRIES}", f.bundle.release, TRIES - left),
        Err(e) => log!("not counting this boot of the kernel {}: {e}", f.bundle.release),
    }
    written.is_ok()
}

/// What the archive has besides the bundle's own files: for the system's /run its digests, and the unit that marks it as
/// good; and `init`, beside [`INIT`].
fn run_files(digests: &str, init: &Files) -> io::Result<Vec<u8>> {
    let unit = "psboot-kernel-good.service";
    let units = format!("{}/systemd/system", bundle::TO_RUN);
    let wants = format!("{units}/multi-user.target.wants");
    let mut files = vec![
        (format!("{}/{}", bundle::TO_RUN_OWN, bundle::DIGESTS), cpio::FILE | 0o644, digests),
        (format!("{}/good.sh", bundle::TO_RUN_OWN), cpio::FILE | 0o755, include_str!("kernel/good.sh")),
        (format!("{units}/{unit}"), cpio::FILE | 0o644, include_str!("kernel/psboot-kernel-good.service")),
        (wants.clone(), cpio::DIR | 0o755, ""),
        (format!("{wants}/{unit}"), cpio::LINK | 0o777, "../psboot-kernel-good.service"),
    ];
    if digests.is_empty() {
        files.clear();
    }
    files.extend(init.iter().map(|(name, text)| {
        (Path::new(INIT).with_file_name(name).to_string_lossy().into_owned(), cpio::FILE | 0o755, *text)
    }));
    cpio::write(files.iter().map(|(name, mode, data)| cpio::Entry::new(name, *mode, data.as_bytes())))
}

/// The bundle's kernel and the entry's `initrd` with the archive, its digests for the system's /run and the ESP's files
/// after it, in `scratch`, in memory: the root they are on is unmounted before the kexec.
fn stage(found: &Found, initrd: &Path, scratch: &Path) -> Result<(PathBuf, PathBuf), String> {
    let Found { bundle, init, .. } = found;
    let size = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
    let room = psboot_rt::room();
    let total = size(&bundle.kernel) + size(&bundle.archive) + size(initrd);
    if total > room {
        return Err(too_big(total));
    }
    let (kernel, out) = (scratch.join("vmlinuz"), scratch.join("initrd.img"));
    fs::create_dir_all(scratch).map_err(|e| at(scratch, e))?;
    fs::copy(&bundle.kernel, &kernel).map_err(|e| at(&bundle.kernel, e))?;
    let mut files = vec![initrd.to_path_buf(), bundle.archive.clone()];
    if !bundle.digests.is_empty() || !init.is_empty() {
        let to = scratch.join("run.cpio");
        run_files(&bundle.digests, init).and_then(|a| fs::write(&to, a)).map_err(|e| at(&to, e))?;
        files.push(to);
    }
    let esp = esp_files(&bundle.esp, scratch, room - total)?;
    files.extend(esp.iter().cloned());
    let joined = bls::joined(&files, &out).map(drop).map_err(|e| at(&out, e));
    esp.iter().for_each(|f| drop(fs::remove_file(f)));
    joined?;
    Ok((kernel, out))
}

fn too_big(bytes: u64) -> String {
    format!("{} MiB, more than the memory free for it", bytes.div_ceil(1 << 20))
}

/// `names` from the ESP psboot was started from, copied into `scratch`: those it has, as [`copied`].
fn esp_files(names: &[String], scratch: &Path, room: u64) -> Result<Vec<PathBuf>, String> {
    if names.is_empty() {
        return Ok(vec![]);
    }
    let Some(dev) = psboot_core::home::started_node() else {
        log!("no ESP psboot was started from: the bundle's {} left out", names.join(", "));
        return Ok(vec![]);
    };
    if let Err(e) = fs::create_dir_all(ESP).and_then(|()| disk::peek_at(&dev, ESP, false)) {
        log!("{}: {e}; the bundle's {} left out", dev.display(), names.join(", "));
        return Ok(vec![]);
    }
    let files = copied(Path::new(ESP), names, scratch, room);
    disk::umount(ESP_C);
    files
}

/// `names` on the ESP `esp`, copied into `scratch`: those it has. An error when they need more than `room`, in
/// memory twice until they are joined to the initrd.
fn copied(esp: &Path, names: &[String], scratch: &Path, room: u64) -> Result<Vec<PathBuf>, String> {
    let (mut files, mut total) = (vec![], 0);
    for (i, name) in names.iter().enumerate() {
        let Some(rel) = on_esp(name) else {
            log!("{name}: not a file on the ESP; left out");
            continue;
        };
        let from = match rooted::real(esp, rel) {
            Ok(f) if f.is_file() => f,
            Ok(_) => {
                log!("{name} on the ESP: not a file; left out");
                continue;
            }
            Err(e) => {
                log!("{name} on the ESP: {e}; left out");
                continue;
            }
        };
        total += 2 * fs::metadata(&from).map_or(0, |m| m.len());
        if total > room {
            return Err(format!("with {name} {}", too_big(total)));
        }
        let to = scratch.join(format!("esp-{i}"));
        match fs::copy(&from, &to) {
            Ok(_) => files.push(to),
            Err(e) => log!("{name} on the ESP: {e}; left out"),
        }
    }
    Ok(files)
}

/// `name` as a path under the ESP: one of normal components only, so that it cannot leave the ESP.
fn on_esp(name: &str) -> Option<&Path> {
    let p = Path::new(name.trim_start_matches('/'));
    (p.components().next().is_some() && p.components().all(|c| matches!(c, Component::Normal(_)))).then_some(p)
}

fn at(p: &Path, e: io::Error) -> String {
    format!("{}: {e}", p.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn modes() {
        assert_eq!(Mode::of(&o("root=x")), Mode::Auto);
        assert_eq!(Mode::of(&o("psboot.kernel=bundle")), Mode::Bundle);
        assert_eq!(Mode::of(&o("psboot.kernel=bundle psboot.kernel=entry")), Mode::Entry);
        assert_eq!(Mode::of(&o("psboot.kernel=previous")), Mode::Previous);
        assert_eq!(Mode::of(&o("psboot.kernel=what")), Mode::Auto);
    }

    #[test]
    fn the_entrys_own_arguments_stay() {
        let (mut options, mut extra) = (o("root=x amdgpu.dpm=1 quiet"), o("quiet"));
        add_args(&mut options, &mut extra, &o("amdgpu.dpm=0 idle=halt quiet systemd.gpt_auto=no"));
        assert_eq!(options, o("root=x amdgpu.dpm=1 quiet idle=halt systemd.gpt_auto=no"));
        assert_eq!(extra, o("quiet idle=halt systemd.gpt_auto=no"));
        let mut options = o("root=x -- idle=poll");
        add_args(&mut options, &mut vec![], &o("idle=halt"));
        assert_eq!(options, o("root=x idle=halt -- idle=poll"), "the kernel's, not init's");
    }

    /// No file of a bundle is read or booted that is not a small regular file of its own root.
    #[test]
    fn only_a_roots_own_files() {
        use std::os::unix::fs::symlink;
        let t = std::env::temp_dir().join(format!("psboot-kernel-bundle-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let (root, secret) = (t.join("root"), t.join("secret"));
        let dir = root.join("var").join(bundle::DIR);
        fs::create_dir_all(&dir).unwrap();
        fs::write(&secret, "psk=secret").unwrap();
        let of = || Bundle::of(&Var::new(&root, "var"), Which::Auto);
        let texts = [
            bundle::FORMAT,
            bundle::CMDLINE,
            bundle::NATIVE,
            bundle::ESP,
            bundle::RELEASE,
            bundle::DIGESTS,
            bundle::TRIES,
        ];
        let all = || [bundle::KERNEL, bundle::ARCHIVE].into_iter().chain(texts);
        let whole = || {
            for f in all() {
                let _ = fs::remove_file(dir.join(f));
                fs::write(dir.join(f), "1").unwrap();
            }
        };
        let fifo = |p: &Path| {
            let p = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
        };
        for f in all() {
            let at = dir.join(f);
            for out in [secret.as_path(), Path::new("../../../../../../secret"), Path::new("/dev/zero")] {
                whole();
                fs::remove_file(&at).unwrap();
                symlink(out, &at).unwrap();
                // As if it were not there, which a bundle's texts need not be.
                let b = of();
                assert_eq!(b.is_some(), texts.contains(&f), "{f} -> {}", out.display());
                if let Some(b) = b {
                    let read =
                        [&b.args.concat(), &b.native.concat(), &b.esp.concat(), &b.release, &b.digests, &b.tried];
                    assert!(read.iter().all(|t| ["", "1"].contains(&t.as_str())), "{f}: {read:?}");
                }
            }
            whole();
            fs::remove_file(&at).unwrap();
            fifo(&at);
            assert!(of().is_none(), "{f}, a FIFO");
        }
        for f in texts {
            whole();
            fs::File::create(dir.join(f)).unwrap().set_len(TEXT_MAX + 1).unwrap();
            assert!(of().is_none(), "{f}, too long");
        }
        whole();
        fs::write(root.join("args"), "a=1").unwrap();
        fs::remove_file(dir.join(bundle::CMDLINE)).unwrap();
        symlink("/args", dir.join(bundle::CMDLINE)).unwrap();
        assert_eq!(of().unwrap().args, o("a=1"), "a link as the root has it");
        // The /var itself, and the fstab that names one.
        fs::rename(root.join("var"), t.join("var")).unwrap();
        symlink(t.join("var"), root.join("var")).unwrap();
        assert!(of().is_none());
        fs::create_dir(root.join("etc")).unwrap();
        fifo(&root.join("etc/fstab"));
        assert!(text(&root, "etc/fstab").is_err());
        fs::remove_file(root.join("etc/fstab")).unwrap();
        symlink(&secret, root.join("etc/fstab")).unwrap();
        assert!(text(&root, "etc/fstab").is_err());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn a_bundle_needs_its_kernel_and_archive() {
        let var = std::env::temp_dir().join(format!("psboot-kernel-bundle-at-{}", std::process::id()));
        let _ = fs::remove_dir_all(&var);
        let t = var.join(bundle::DIR);
        fs::create_dir_all(&t).unwrap();
        assert!(Bundle::of(&Var::new(&var, "."), Which::Auto).is_none());
        fs::write(t.join("vmlinuz"), "k").unwrap();
        assert!(Bundle::of(&Var::new(&var, "."), Which::Auto).is_none());
        fs::write(t.join("bundle.img"), "a").unwrap();
        assert!(Bundle::of(&Var::new(&var, "."), Which::Auto).unwrap().args.is_empty());
        fs::write(t.join("cmdline"), "x=1 # y\n").unwrap();
        fs::write(t.join("native"), "CONFIG_DRM_ASAHI\n").unwrap();
        fs::write(t.join("esp"), "vendorfw/firmware.cpio\n").unwrap();
        let b = Bundle::of(&Var::new(&var, "."), Which::Auto).unwrap();
        assert_eq!((b.args, b.native, b.esp), (o("x=1"), o("CONFIG_DRM_ASAHI"), o("vendorfw/firmware.cpio")));
        fs::remove_dir_all(&var).unwrap();
    }

    #[test]
    fn the_bundle_kept() {
        let var = std::env::temp_dir().join(format!("psboot-kernel-bundle-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&var);
        let bundle = |dir: &str, release: &str, digests: &str| {
            let d = var.join(dir);
            fs::create_dir_all(&d).unwrap();
            for (name, data) in [("vmlinuz", "k"), ("bundle.img", "a"), ("release", release), ("digests", digests)] {
                fs::write(d.join(name), data).unwrap();
            }
        };
        let of = |which| Bundle::of(&Var::new(&var, "."), which).map(|b| (b.release, b.tries));
        let is = |release: &str, tries| Some((release.to_string(), tries));
        let tries = |t: &str| fs::write(var.join(bundle::DIR).join(bundle::TRIES), t).unwrap();
        bundle(bundle::DIR, "7.4\n", "sha256:b\n");
        assert_eq!((of(Which::Auto), of(Which::Previous)), (is("7.4", None), is("7.4", None)), "none kept");
        assert_eq!(of(Which::Other), None);
        tries("0");
        assert_eq!(of(Which::Auto), is("7.4", None), "nothing to boot in its place");
        fs::remove_file(var.join(bundle::DIR).join(bundle::TRIES)).unwrap();
        bundle(bundle::PREVIOUS, "7.3\n", "sha256:a\n");
        for (t, left) in [("", Some(TRIES)), ("1\n", Some(1)), ("good\n", None)] {
            tries(t);
            assert_eq!((of(Which::Auto), of(Which::Other)), (is("7.4", left), is("7.3", None)), "{t}");
            assert_eq!(of(Which::Previous), is("7.3", None));
        }
        tries("0\n");
        assert_eq!((of(Which::Auto), of(Which::Other)), (is("7.3", None), is("7.4", Some(0))), "it did not start");
        assert_eq!(of(Which::Previous), is("7.3", None));
        bundle(bundle::PREVIOUS, "7.4\n", "sha256:b\n");
        assert_eq!((of(Which::Auto), of(Which::Other)), (is("7.4", None), None), "the latest itself");
        bundle(bundle::PREVIOUS, "7.3\n", "sha256:a\n");
        fs::write(var.join(bundle::DIR).join(bundle::FORMAT), "2\n").unwrap();
        assert_eq!((of(Which::Auto), of(Which::Other)), (is("7.3", None), None), "for a newer psboot");
        fs::remove_dir_all(var.join(bundle::PREVIOUS)).unwrap();
        assert_eq!(of(Which::Auto), None);
        // None kept, and psboot's own an empty directory (psboot-install's sign for psboot-stub), another, or the same.
        fs::remove_file(var.join(bundle::DIR).join(bundle::FORMAT)).unwrap();
        fs::create_dir(var.join(OWN_BUNDLE)).unwrap();
        assert!(Bundle::at(&Var::new(&var, "."), OWN_BUNDLE).is_none());
        bundle(OWN_BUNDLE, "7.2\n", "sha256:c\n");
        let or_own = || {
            let b =
                Bundle::of(&Var::new(&var, "."), Which::Auto)?.or_own(|| Bundle::at(&Var::new(&var, "."), OWN_BUNDLE));
            Some((b.release, b.tries))
        };
        for (t, boots) in [("", is("7.4", Some(TRIES))), ("0\n", is("7.2", None)), ("good\n", is("7.4", None))] {
            tries(t);
            assert_eq!(or_own(), boots, "{t}");
        }
        tries("0\n");
        bundle(OWN_BUNDLE, "7.4\n", "sha256:b\n");
        assert_eq!(or_own(), is("7.4", None), "the same");
        fs::remove_dir_all(&var).unwrap();
    }

    /// What is added for /run is whole, and its script marks the bundle the system runs on, no other.
    #[test]
    fn marked_good() {
        let t = std::env::temp_dir().join(format!("psboot-kernel-good-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let dir = t.join("var").join(bundle::DIR);
        fs::create_dir_all(&dir).unwrap();
        let archive = run_files("sha256:a", &[]).unwrap();
        for e in cpio::read(&archive).unwrap() {
            let to = t.join(e.name.strip_prefix(bundle::TO_RUN).unwrap().trim_start_matches('/'));
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            match e.mode & 0o170000 {
                cpio::DIR => fs::create_dir_all(&to).unwrap(),
                cpio::LINK => std::os::unix::fs::symlink(std::str::from_utf8(e.data).unwrap(), &to).unwrap(),
                _ => fs::write(&to, e.data).unwrap(),
            }
        }
        let wanted = t.join("systemd/system/multi-user.target.wants/psboot-kernel-good.service");
        assert!(fs::read_to_string(wanted).unwrap().contains("ExecStart=/bin/sh /run/psboot-kernel/good.sh"));
        let script = fs::read_to_string(t.join("psboot-kernel/good.sh")).unwrap();
        let script =
            script.replace("/run/", &format!("{}/", t.display())).replace("d=/var", &format!("d={}/var", t.display()));
        let run = || {
            assert!(std::process::Command::new("sh").args(["-c", &script]).status().unwrap().success());
            fs::read_to_string(dir.join(bundle::TRIES)).ok()
        };
        fs::write(dir.join(bundle::DIGESTS), "sha256:b\n").unwrap();
        assert_eq!(run(), None);
        fs::write(dir.join(bundle::DIGESTS), "sha256:a\n").unwrap();
        assert_eq!(run().as_deref(), Some("good\n"));
        fs::write(dir.join(bundle::TRIES), "1\n").unwrap();
        assert_eq!(run().as_deref(), Some("good\n"));
        fs::remove_dir_all(&t).unwrap();
    }

    /// A journal to replay stays on a root without a bundle; one with a bundle can then be written.
    #[test]
    #[ignore = "needs root and losetup"]
    fn a_root_looked_at_first() {
        let sh = |c: &str| {
            let o = std::process::Command::new("sh").arg("-ec").arg(c).output().unwrap();
            assert!(o.status.success(), "{c}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        let d = std::env::temp_dir().join(format!("psboot-kernel-root-{}", std::process::id()));
        fs::create_dir_all(d.join("at")).unwrap();
        let at = d.display();
        // Copied while mounted: its journal is not empty.
        sh(&format!(
            "cd {at}; truncate -s 16M a; mkfs.ext4 -q a; mount -o loop a at; mkdir at/var; sync -f at; cp a b"
        ));
        sh(&format!("umount {at}/at"));
        let dev = PathBuf::from(sh(&format!("losetup -f --show {at}/b")));
        let dirty = || sh(&format!("dumpe2fs -h {} 2>/dev/null", dev.display())).contains("needs_recovery");
        assert!(dirty());
        assert!(on_root(&dev, None, |r, _| r.join("none").is_dir().then_some(())).is_none());
        assert!(dirty(), "written to for a look");
        assert!(on_root(&dev, None, |r, _| r.join("var").is_dir().then_some(())).is_some());
        assert!(disk::remount_rw_at(ROOT_C));
        fs::write(Path::new(ROOT).join("var/tries"), "1").unwrap();
        disk::umount(ROOT_C);
        assert!(!dirty());
        sh(&format!("losetup -d {}", dev.display()));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn only_names_on_the_esp() {
        assert_eq!(on_esp("/vendorfw/firmware.cpio"), Some(Path::new("vendorfw/firmware.cpio")));
        assert_eq!(on_esp("../x"), None);
        assert_eq!(on_esp("/a/../../x"), None);
        assert_eq!(on_esp("/"), None);
    }

    fn uki_boot() -> Boot {
        let uki = PathBuf::from("/mnt/EFI/Linux/a.efi");
        Boot {
            dev: "/dev/sda2".into(),
            spec: String::new(),
            id: String::new(),
            title: "a".into(),
            kernel: "/run/psboot/vmlinuz-6.1".into(),
            initrd: "/run/psboot/initrd".into(),
            options: o("root=/dev/psboot-test-none psboot.kernel=bundle"),
            extra: vec![],
            file: uki.clone(),
            trusted: true,
            stub: crate::stub::Stub::entry(Some((uki.clone(), uki, 0))),
        }
    }

    #[test]
    fn a_uki_under_secure_boot_keeps_its_kernel() {
        let mut b = uki_boot();
        let how = |picked| How { mode: Mode::Bundle, picked, locked: true };
        let none = |_: &Boot| panic!("a bundle looked for");
        swap(&mut b, how(false), Path::new("/dev/null"), none).unwrap();
        assert_eq!(swap(&mut b, how(true), Path::new("/dev/null"), none).unwrap_err(), SEALED);
        assert_eq!((b.kernel, b.initrd), ("/run/psboot/vmlinuz-6.1".into(), "/run/psboot/initrd".into()));
        assert_eq!(b.options, o("root=/dev/psboot-test-none psboot.kernel=bundle"));
        assert!(b.stub.is_uki());
    }

    /// The bundle in `d`/var as found for an entry, and that entry, its initrd in `d`.
    fn with_bundle(d: &Path, native: Option<bool>) -> (Boot, impl Fn(&Boot) -> Option<Found>) {
        let _ = fs::remove_dir_all(d);
        let (var, initrd) = (d.join("var"), d.join("initrd"));
        fs::create_dir_all(var.join(bundle::DIR)).unwrap();
        for (name, data) in [("vmlinuz", "KERNEL"), ("bundle.img", "ARCHIVE_"), ("cmdline", "idle=halt")] {
            fs::write(var.join(bundle::DIR).join(name), data).unwrap();
        }
        fs::write(&initrd, "INIT").unwrap();
        let root = d.to_path_buf();
        let find = move |_: &Boot| {
            Some(Found { bundle: Bundle::of(&Var::new(&root, "var"), Which::Auto)?, native, init: &[] })
        };
        (Boot { initrd, ..uki_boot() }, find)
    }

    /// What is measured is then the kernel and the initrd loaded, not the UKI.
    #[test]
    fn a_uki_on_a_bundle_is_no_uki() {
        let d = std::env::temp_dir().join(format!("psboot-kernel-swap-{}", std::process::id()));
        let (mut b, find) = with_bundle(&d, Some(false));
        b.stub.tree = Some(vec![1]);
        swap(&mut b, How { mode: Mode::Auto, picked: false, locked: false }, &d.join("scratch"), find).unwrap();
        assert_eq!(fs::read_to_string(&b.kernel).unwrap(), "KERNEL");
        assert_eq!(fs::read_to_string(&b.initrd).unwrap(), "INITARCHIVE_");
        assert_eq!(b.extra, o("idle=halt"));
        assert!(!b.stub.is_uki() && b.stub.bundle);
        assert_eq!(b.stub.tree, None, "the image's kernel's DeviceTree");
        fs::remove_dir_all(&d).unwrap();
    }

    /// Without systemd the initramfs' /init runs after psboot's own.
    #[test]
    fn another_init() {
        let d = std::env::temp_dir().join(format!("psboot-kernel-init-{}", std::process::id()));
        let (mut b, find) = with_bundle(&d, Some(false));
        let find = |b: &Boot| find(b).map(|f| Found { init: OTHER_INIT, ..f });
        swap(&mut b, How { mode: Mode::Auto, picked: false, locked: false }, &d.join("scratch"), &find).unwrap();
        assert_eq!(b.extra, o("idle=halt rdinit=/usr/lib/psboot-kernel/init"));
        let kept = b.initrd.clone();
        let initrd = fs::read(&b.initrd).unwrap();
        assert_eq!(&initrd[..12], b"INITARCHIVE_");
        let added = cpio::read(&initrd[12..]).unwrap();
        assert_eq!(added.iter().map(|e| (e.name, e.mode)).collect::<Vec<_>>(), [(INIT, cpio::FILE | 0o755)]);
        // An entry without an initramfs.
        (b.initrd, b.extra) = (d.join("none"), vec![]);
        b.options = o("root=/dev/x");
        fs::write(&b.initrd, cpio::EMPTY).unwrap();
        swap(&mut b, How { mode: Mode::Auto, picked: false, locked: false }, &d.join("scratch"), &find).unwrap();
        assert_eq!((b.extra, &b.initrd), (o("idle=halt"), &kept));
        assert!(!fs::read(&kept).unwrap().windows(INIT.len()).any(|w| w == INIT.as_bytes()));
        fs::remove_dir_all(&d).unwrap();
    }

    /// A bundle that cannot be staged is an error where the entry's own kernel does not run or another was picked.
    #[test]
    fn a_bundle_not_staged() {
        let d = std::env::temp_dir().join(format!("psboot-kernel-unstaged-{}", std::process::id()));
        let scratch = d.join("scratch");
        let boots = |native, mode, picked| {
            let (b, find) = with_bundle(&d, native);
            let mut b = Boot { initrd: d.join("none"), ..b };
            let booted = swap(&mut b, How { mode, picked, locked: false }, &scratch, find);
            assert!(!scratch.join("bundle").exists());
            assert!(b.stub.is_uki() && b.extra.is_empty());
            booted
        };
        assert_eq!(boots(None, Mode::Bundle, false), Ok(()));
        assert_eq!(boots(Some(true), Mode::Bundle, false), Ok(()));
        let why = format!("cannot boot the kernel in its /var/{}: ", bundle::DIR);
        for (native, mode, picked) in [
            (Some(false), Mode::Auto, false),
            (Some(false), Mode::Previous, false),
            (Some(false), Mode::Bundle, false),
            (None, Mode::Bundle, true),
        ] {
            assert!(boots(native, mode, picked).unwrap_err().starts_with(&why), "{native:?} {mode:?} {picked}");
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn systems_of_ukis_alone() {
        let system = |root: &str| disk::System { root: root.into(), ..Default::default() };
        let entry = |name: &str, root: Option<&str>| disk::Choice {
            id: String::new(),
            name: name.into(),
            title: String::new(),
            version: String::new(),
            system: root.map(system),
            look: Default::default(),
            uki_url: None,
            bad: false,
            program: false,
        };
        let root =
            |entries| Root { dev: "/dev/x".into(), spec: String::new(), name: String::new(), entries, default: 0 };
        let roots = [
            root(vec![entry("a.efi", Some("a")), entry("b.efi", Some("b")), entry("w.efi", None)]),
            root(vec![entry("a.efi@1", Some("a")), entry("b.conf", Some("b")), entry("c.conf", Some("c"))]),
        ];
        assert_eq!(ukis(&roots), [system("a")]);
    }

    #[test]
    fn picked_boots_no_other_kernel() {
        let mut b = uki_boot();
        let how = |mode, picked| How { mode, picked, locked: false };
        for mode in [Mode::Auto, Mode::Entry] {
            assert_eq!(swap(&mut b, how(mode, false), Path::new("/dev/null"), |_| None), Ok(()));
            assert_eq!(swap(&mut b, how(mode, true), Path::new("/dev/null"), |_| None).unwrap_err(), OWN);
        }
    }

    #[test]
    fn the_esps_files_have_room() {
        let d = std::env::temp_dir().join(format!("psboot-kernel-esp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("scratch")).unwrap();
        fs::write(d.join("a"), [0; 100]).unwrap();
        fs::write(d.join("b"), [0; 20]).unwrap();
        let of = |room| copied(&d, &o("/a none ../x b"), &d.join("scratch"), room);
        assert_eq!(of(240).unwrap(), [d.join("scratch/esp-0"), d.join("scratch/esp-3")]);
        assert!(of(239).unwrap_err().starts_with("with b "));
        fs::remove_file(d.join("a")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", d.join("a")).unwrap();
        assert_eq!(of(240).unwrap(), [d.join("scratch/esp-3")], "no link out of the ESP");
        fs::remove_dir_all(&d).unwrap();
    }
}
