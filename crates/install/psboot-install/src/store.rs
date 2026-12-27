//! Image stores (platforms' ps5/README.md, "Offline installs"): `psboot/images/` at the top of a FAT, exFAT or ext4
//! partition of any drive but the one the platform installs to, mounted read-only; with the generic platform, any
//! drive, the target's other partitions too. The image comes from the first layout, stores in the kernel's order of
//! their partitions and a store's layouts by name, that is its (by the reference it was stored by, or the digest it
//! names); the runtime from the first layout holding its digest for this machine (an index's manifest for its
//! architecture), else, with an image from a store, the one stored with it; the platform's kernel bundle from the
//! first layout `store` made for its reference (crate::kernel). Each is checked blob by blob before use, a bad copy
//! passed over for the next, which shows only that the store agrees with itself: whoever can write a store chooses the system installed, the runtime,
//! which runs as root, and the kernel. What no store has comes from its registry.
use crate::config::{config, hook};
use crate::mounts;
use crate::platform::{names, platform};
use crate::{Res, kernel, log, run};
use psboot_blk::probe::probe;
use psboot_images::oci::{ARCH, Image};
use psboot_images::store::{DIR, FileSystem};
use psboot_registry::Reference;
use psboot_registry::store::{self as st, Store};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// Where the image's layout is in the runtime, read-only: the method's `--source oci:SOURCE`.
pub const SOURCE: &str = "/run/psboot-install/source";

/// A partition mounted where a store was looked for: unmounted, when the installer mounted it, with its last user.
pub struct Mount {
    pub dev: String,
    pub dir: PathBuf,
    ours: bool,
}

impl Drop for Mount {
    fn drop(&mut self) {
        if self.ours {
            let _ = run("umount", &[&self.dir.to_string_lossy()], 0);
            let _ = fs::remove_dir(&self.dir);
        }
    }
}

/// The device's mount point, where it is mounted already.
fn mounted_at(dev: &str) -> Option<PathBuf> {
    mounts::of(dev).into_iter().next()
}

/// dev's file system, where it is mounted already, else mounted on a directory of /run: read-only unless `write`.
pub fn mount(dev: &str, kind: &str, write: bool) -> Res<Mount> {
    if let Some(dir) = mounted_at(dev) {
        return Ok(Mount { dev: dev.into(), dir, ours: false });
    }
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(format!(
        "/run/psboot-install.store.{}.{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // An ext4 journal is not replayed: nothing is written to a partition read from.
    let opts = match (write, kind) {
        (true, _) => "rw",
        (false, "ext4") => "ro,noload",
        (false, _) => "ro",
    };
    let r = run("mount", &["-t", kind, "-o", opts, dev, &dir.to_string_lossy()], 0);
    if let Err(e) = r {
        let _ = fs::remove_dir(&dir);
        return Err(e);
    }
    Ok(Mount { dev: dev.into(), dir, ours: true })
}

/// A store's file system type (blkid's), when it is one a store may be on.
pub fn store_fs(kind: &str) -> Option<FileSystem> {
    FileSystem::of(kind).filter(|_| kind != "msdos")
}

/// Kernel names that are no drive's: loop devices (but those a test names as USB drives), RAM disks, device mapper,
/// optical drives.
fn not_a_drive(name: &str) -> bool {
    ["loop", "ram", "zram", "dm-", "md", "sr", "fd"].iter().any(|p| name.starts_with(p))
}

/// The devices a store may be on, in the kernel's order: partitions, and whole disks without any; never on the disk
/// the platform installs to (`installs_to`), nor those `skip` names or a partition of a disk it names.
fn candidates(sys: &Path, also: &[String], skip: &[String], installs_to: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut all: Vec<(String, Option<String>)> = fs::read_dir(sys)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let disk = e.path().join("partition").exists().then(|| {
                let parent = fs::canonicalize(e.path()).ok().and_then(|p| Some(p.parent()?.file_name()?.to_owned()));
                parent.map_or_else(String::new, |p| p.to_string_lossy().into_owned())
            });
            (name, disk)
        })
        .collect();
    all.sort();
    let drive = |d: &str| !installs_to(d) && (also.iter().any(|a| a == d) || !not_a_drive(d));
    let skipped = |n: &str| skip.iter().any(|s| s.trim_start_matches("/dev/") == n);
    let has_parts = |d: &str| all.iter().any(|(_, p)| p.as_deref() == Some(d));
    all.iter()
        .filter(|(n, disk)| match disk {
            Some(d) => drive(d) && !skipped(d) && !skipped(n),
            None => drive(n) && !skipped(n) && !has_parts(n),
        })
        .map(|(n, _)| format!("/dev/{n}"))
        .collect()
}

/// The stores on attached drives, but on `skip`'s, mounted.
fn open_all(skip: &[String]) -> Vec<(Arc<Mount>, Store)> {
    let mut out = vec![];
    for dev in candidates(&config().sys_block, &config().usb, skip, &installs_to) {
        let Some(kind) = probe(Path::new(&dev)).map(|f| f.kind).filter(|k| store_fs(k).is_some()) else { continue };
        let m = match mount(&dev, kind, false) {
            Ok(m) => Arc::new(m),
            Err(e) => {
                log(&format!("{dev}: not looked at for an image store: {e}"));
                continue;
            }
        };
        if let Some(s) = Store::open(&m.dir) {
            log(&format!("an image store on {dev} ({kind}): {} layouts", s.layouts.len()));
            out.push((m, s));
        }
    }
    out
}

/// The partition of `disk` (or the disk itself) that holds an image store: psboot/images with a layout.
pub fn on_disk(disk: &str) -> Option<String> {
    let name = disk.trim_start_matches("/dev/");
    let also = [name.to_string()];
    let devs = candidates(&config().sys_block, &also, &[], &installs_to);
    let ours = |d: &&String| d.trim_start_matches("/dev/") == name || part_of(d, name);
    devs.iter().filter(ours).find_map(|dev| {
        let kind = probe(Path::new(dev)).map(|f| f.kind).filter(|k| store_fs(k).is_some())?;
        let m = mount(dev, kind, false).ok()?;
        (!st::layouts(&m.dir.join(DIR)).is_empty()).then(|| dev.clone())
    })
}

/// Whether the partition dev is on disk `name`.
fn part_of(dev: &str, name: &str) -> bool {
    let p = config().sys_block.join(dev.trim_start_matches("/dev/"));
    fs::canonicalize(p).ok().and_then(|p| Some(p.parent()?.file_name()? == name)).unwrap_or(false)
}

/// An image's layout in a store, checked.
#[derive(Clone)]
pub struct Layout {
    pub dir: PathBuf,
    pub digest: String,
    pub image: Arc<Image>,
    mount: Arc<Mount>,
}

impl Layout {
    pub fn dev(&self) -> &str {
        &self.mount.dev
    }

    /// The bytes of its config and layers.
    pub fn size(&self) -> u64 {
        st::size(&self.image)
    }
}

#[cfg(test)]
impl Layout {
    /// The layout `dir`, checked, in a store at `top`, which stands in for a drive's file system.
    pub(crate) fn standin(top: &Path, dir: &Path, digest: &str) -> Layout {
        let image = Arc::new(st::check(dir, digest).unwrap());
        let mount = Arc::new(Mount { dev: "/dev/standin".into(), dir: top.into(), ours: false });
        Layout { dir: dir.into(), digest: digest.into(), image, mount }
    }
}

impl fmt::Display for Layout {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let rel = self.dir.strip_prefix(&self.mount.dir).unwrap_or(&self.dir);
        write!(f, "the image store on {} ({})", self.mount.dev, rel.display())
    }
}

/// What an install takes from stores: the layouts of the image, of a runtime, and of the platform's kernel bundle
/// (crate::kernel), or why each copy of one was refused.
#[derive(Clone, Default)]
pub struct Found {
    pub image: Option<Layout>,
    pub runtime: Option<Layout>,
    pub kernel: Option<Layout>,
    pub bad_image: Option<String>,
    pub bad_runtime: Option<String>,
    pub bad_kernel: Option<String>,
}

/// What a store-by-store look gives, before the blobs are checked: (store index, layout directory, digest).
#[derive(Debug, Default, PartialEq)]
pub struct Picked {
    pub image: Option<(usize, PathBuf, String)>,
    pub runtime: Option<(usize, PathBuf, String)>,
    /// A line for each store that does not have the image.
    pub notes: Vec<String>,
    /// Why another runtime is taken than the one named, or none from a store that has it for another architecture.
    pub runtime_note: Option<String>,
}

/// The image and `runtime`, the one this installer names, in `stores` (in order: the first that has one wins, see
/// [`Store::image`]). An image from a store whose runtime is another, which another version of the installer stored, is
/// installed by that one: no network is needed.
pub fn pick(stores: &[(&str, &Store)], image: &str, runtime: &str) -> Picked {
    let mut p = Picked::default();
    for (i, (dev, s)) in stores.iter().enumerate() {
        if let Some((dir, digest)) = s.image(image) {
            p.image = Some((i, dir, digest));
            break;
        }
        p.notes.push(format!("the image store on {dev}: {} layouts, none stored as {image}", s.layouts.len()));
    }
    let digest = runtime.split_once('@').map_or("", |(_, d)| d);
    p.runtime = stores.iter().enumerate().find_map(|(i, (_, s))| Some((i, s.holding(digest)?, digest.to_string())));
    if p.runtime.is_some() {
        return p;
    }
    if let Some((i, (dir, d))) = p.image.as_ref().and_then(|(i, ..)| Some((*i, stores[*i].1.runtime()?))) {
        p.runtime_note = Some(format!("{runtime} is in no image store; the one stored with the image, {d}, is used"));
        p.runtime = Some((i, dir, d));
    } else if let Some((dev, _)) = stores.iter().find(|(_, s)| s.layouts.iter().any(|l| l.holds(digest))) {
        p.runtime_note = Some(format!(
            "the image store on {dev} has the installer runtime {runtime} for another architecture, not this machine's \
             ({ARCH}), which comes from its registry; storing the image again on this machine adds it"
        ));
    }
    p
}

/// The image and `runtime` as [`pick`] has them, from the first good copy of each: a bad one is passed over as if the
/// store did not have it, and why it is bad kept when there is no good one.
fn good_copies(mut stores: Vec<(Arc<Mount>, Store)>, image: &str, runtime: &str) -> Res<Found> {
    let mut found = Found::default();
    let (mut bad_image, mut bad_runtime) = (vec![], vec![]);
    loop {
        let named: Vec<(&str, &Store)> = stores.iter().map(|(m, s)| (m.dev.as_str(), s)).collect();
        let p = pick(&named, image, runtime);
        let look = |found: &mut Option<Layout>, at: Option<(usize, PathBuf, String)>| -> Res<Option<_>> {
            let Some((i, dir, digest)) = at.filter(|_| found.is_none()) else { return Ok(None) };
            match checked(&stores[i].0, dir.clone(), digest) {
                Ok(l) => *found = Some(l),
                Err(e) if psboot_registry::CANCEL.load(Ordering::Relaxed) => return Err(e),
                Err(e) => return Ok(Some((i, dir, e))),
            }
            Ok(None)
        };
        let mut what = ("image", &mut bad_image);
        let mut bad = look(&mut found.image, p.image)?;
        if bad.is_none() {
            what = ("installer runtime", &mut bad_runtime);
            bad = look(&mut found.runtime, p.runtime)?;
        }
        let Some((i, dir, e)) = bad else {
            p.runtime_note.iter().for_each(|n| log(n));
            if found.image.is_none() {
                p.notes.iter().for_each(|n| log(n));
            }
            break;
        };
        log(&format!("{}: {e}", what.0));
        what.1.push(e);
        stores[i].1.layouts.retain(|l| dir.file_name().is_none_or(|n| n != l.name.as_str()));
    }
    let why = |found: &Option<Layout>, bad: Vec<String>| (found.is_none() && !bad.is_empty()).then(|| bad.join("; "));
    (found.bad_image, found.bad_runtime) = (why(&found.image, bad_image), why(&found.runtime, bad_runtime));
    Ok(found)
}

/// The stores on attached drives but `skip`'s, for `image` and `runtime` (see [`pick`]); what is taken from one is
/// checked blob by blob, a bad copy passed over. Logs where each comes from.
pub fn find(image: &str, runtime: &str, skip: &[String]) -> Res<Found> {
    let stores = open_all(skip);
    let checked = |(i, dir, digest): (usize, PathBuf, String)| checked(&stores[i].0, dir, digest);
    // The bundle an install would fetch (crate::kernel::image): from the first store with a good copy, whether or
    // not the image turns out to need it.
    let bundle = crate::kernel::image(None, platform().kernel_bundle().as_ref().map(|b| b.image.as_str()));
    let copies = bundle.iter().flat_map(|b| {
        let has = |(i, (_, s)): (usize, &(Arc<Mount>, Store))| s.bundle(b).map(|(dir, digest)| (i, dir, digest));
        stores.iter().enumerate().filter_map(has)
    });
    let signed = |b: &str, l: Layout| crate::kernel::look_up(b, Some(&l)).map_err(|e| format!("{l}: {e}")).map(|()| l);
    let good = copies.map(checked).map(|l| l.and_then(|l| signed(bundle.as_deref().unwrap_or_default(), l)));
    let (kernel, bad_kernel) = first_good(good)?;
    let found = Found { kernel, bad_kernel, ..good_copies(stores, image, runtime)? };
    log(&format!("image {}", found.image_from(image)));
    log(&match &found.runtime {
        Some(l) => format!("installer runtime from {l}"),
        None => format!("installer runtime {runtime} from {}", registry_of(runtime)),
    });
    if let (Some(b), Some(l)) = (&bundle, &found.kernel) {
        log(&format!("kernel bundle {b} from {l}"));
    }
    Ok(found)
}

/// The layout `dir` in the store on `mount`, checked blob by blob.
fn checked(mount: &Arc<Mount>, dir: PathBuf, digest: String) -> Res<Layout> {
    let image = st::check(&dir, &digest)
        .map_err(|e| format!("{e}: the copy in the image store on {} is bad; store it again", mount.dev))?;
    Ok(Layout { dir, digest, image: Arc::new(image), mount: mount.clone() })
}

/// The first of the kernel bundle's `copies` that passes its check, else why each was refused. Cancelled, no copy is
/// bad.
fn first_good(copies: impl Iterator<Item = Res<Layout>>) -> Res<(Option<Layout>, Option<String>)> {
    let mut bad = vec![];
    for c in copies {
        match c {
            Ok(l) => return Ok((Some(l), None)),
            Err(e) if psboot_registry::CANCEL.load(Ordering::Relaxed) => return Err(e),
            Err(e) => {
                log(&format!("kernel bundle: {e}"));
                bad.push(e);
            }
        }
    }
    Ok((None, (!bad.is_empty()).then(|| bad.join("; "))))
}

/// Whether `disk` (a kernel name) is the one the platform installs to.
fn installs_to(disk: &str) -> bool {
    platform().installs_to(disk).is_some()
}

/// Where an image comes from: its registry.
pub fn registry_of(image: &str) -> String {
    psboot_registry::Reference::parse(image).map_or_else(|_| "its registry".into(), |r| r.registry)
}

impl Found {
    /// What no store has a good copy of, for the network: ("the image X", ...), why each copy is bad after it.
    pub fn missing(&self, image: &str) -> Vec<String> {
        let why = |bad: &Option<String>| bad.as_ref().map_or(String::new(), |e| format!(" ({e})"));
        let mut m = vec![];
        if self.image.is_none() {
            m.push(format!("the image {image}{}", why(&self.bad_image)));
        }
        if self.runtime.is_none() {
            m.push(format!("the installer runtime{}", why(&self.bad_runtime)));
        }
        m
    }

    /// Where the image comes from, for the log and the progress page.
    pub fn image_from(&self, image: &str) -> String {
        match &self.image {
            Some(l) => format!("{image} from {l}"),
            None => format!("{image} from {}", registry_of(image)),
        }
    }
}

/// The disk a partition is on: itself for a whole disk.
fn disk_of(dev: &str) -> String {
    let name = dev.trim_start_matches("/dev/");
    crate::udev::disk_of(&config().sys_block, name).map_or_else(|| name.to_string(), |(disk, _)| disk)
}

/// Why a store may not go on dev: the disk the installer installs to, or the drive the running system is on.
fn refused(dev: &str) -> Option<String> {
    let disk = disk_of(&fs::canonicalize(dev).map_or(dev.to_string(), |p| p.to_string_lossy().into_owned()));
    if let Some(what) = platform().installs_to(&disk) {
        return Some(format!("{dev} is on {what}, which {} installs to", names().words.command));
    }
    let running = mounts::table()
        .into_iter()
        .filter(|(d, at, _)| d.starts_with("/dev/") && (at == Path::new("/") || at == Path::new("/sysroot")));
    running
        .map(|(d, _, _)| disk_of(&fs::canonicalize(&d).map_or(d.clone(), |p| p.to_string_lossy().into_owned())))
        .any(|d| d == disk)
        .then(|| format!("{dev} is on the drive this system runs from"))
}

/// Bytes free for an unprivileged writer under dir.
fn free(dir: &Path) -> Option<u64> {
    crate::update::free(dir).ok().map(|(bytes, _)| bytes)
}

/// Where `--to` names: a partition, mounted here when it is not yet, or the directory a partition is mounted on.
fn destination(to: &str) -> Res<(Mount, FileSystem)> {
    let meta = fs::metadata(to).map_err(|e| format!("{to}: {e}"))?;
    if std::os::unix::fs::FileTypeExt::is_block_device(&meta.file_type()) {
        if let Some(why) = refused(to) {
            return Err(format!("{why}; not storing there"));
        }
        let kind = probe(Path::new(to)).map(|f| f.kind).unwrap_or("none");
        let fs = store_fs(kind).ok_or_else(|| format!("{to} has a {kind} file system, not FAT, exFAT or ext4"))?;
        return Ok((mount(to, kind, true)?, fs));
    }
    let dir = fs::canonicalize(to).map_err(|e| format!("{to}: {e}"))?;
    if !meta.is_dir() {
        return Err(format!("{to}: neither a partition nor a directory"));
    }
    // The tests' stand-in for a mounted partition.
    if let Some(kind) = hook("STORE_FS") {
        let fs = store_fs(&kind).ok_or_else(|| format!("PSBOOT_INSTALL_STORE_FS={kind}"))?;
        return Ok((Mount { dev: to.into(), dir, ours: false }, fs));
    }
    let (dev, at, kind) = mounts::table()
        .into_iter()
        .filter(|(_, at, _)| dir.starts_with(at))
        .max_by_key(|(_, at, _)| at.as_os_str().len())
        .ok_or_else(|| format!("{to} is on no mounted file system"))?;
    if at != dir {
        return Err(format!(
            "{to} is not where a partition is mounted: a store is at the top of one ({})",
            at.display()
        ));
    }
    if let Some(why) = dev.starts_with("/dev/").then(|| refused(&dev)).flatten() {
        return Err(format!("{why}; not storing there"));
    }
    let fs = store_fs(&kind).ok_or_else(|| format!("{to} is a {kind} file system, not FAT, exFAT or ext4"))?;
    Ok((Mount { dev, dir, ours: false }, fs))
}

/// `store IMAGE --to DRIVE [--live]`: IMAGE and the runtime, by their digests, into the image store on DRIVE; with
/// `live`, the image's live files beside it (crate::live), for psboot to try it. Without the network, IMAGE as it is
/// stored there: its live files are made. A loader's menu stops it as it stops `auto` (crate::CANCEL): before
/// the next piece is read, what is half made not offered.
pub fn command(image: &str, to: &str, live: bool) -> Res {
    let image = &Reference::parse(image)?.to_string();
    let (m, fs) = destination(to)?;
    let m = Arc::new(m);
    log(&format!("storing {image} in the image store on {} ({fs:?}, {})", m.dev, m.dir.display()));
    watch_cancel();
    crate::clock::set_if_unset(image);
    crate::step("Downloading the image");
    let runtime = &config().runtime;
    let (layout, digest) = psboot_registry::store::store(&m.dir, fs, free(&m.dir), image, runtime)?;
    keep_bundle(&m, (&layout, &digest), image, fs)?;
    if live {
        crate::step("Making the live files");
        let r = crate::live::make(&layout, image, &digest, fs, free(&m.dir));
        unsafe { libc::sync() };
        r?;
        log(&format!("psboot's menu tries {image} from {}", m.dev));
    }
    unsafe { libc::sync() };
    log(&format!("done: {} take {image} from {}", names().store_users, m.dev));
    Ok(())
}

/// psboot_registry's CANCEL once the menu asks, by crate::CANCEL; an earlier ask is forgotten.
pub(crate) fn watch_cancel() {
    const POLL: std::time::Duration = std::time::Duration::from_millis(200);
    let _ = fs::remove_file(crate::CANCEL);
    std::thread::spawn(|| {
        while !Path::new(crate::CANCEL).exists() {
            std::thread::sleep(POLL);
        }
        log("cancelled; stopping before the next piece is read");
        psboot_registry::CANCEL.store(true, Ordering::Relaxed);
    });
}

/// The kernel bundle the image `layout` holds as `digest` needs, by its layers (crate::kernel), into the store at
/// `mount` beside it, for an install without the network; refused when it is not its signer's.
fn keep_bundle(mount: &Arc<Mount>, (layout, digest): (&Path, &str), image: &str, fs: FileSystem) -> Res {
    let top = &mount.dir;
    let manifest = st::read_image(layout, digest)?;
    let needed =
        crate::kernel::needed_by_layers(layout, &manifest, platform().kernel_bundle(), kernel::registry_native);
    let Some(bundle) = needed? else { return Ok(()) };
    crate::step("Downloading the kernel bundle");
    let at = |e| format!("the kernel bundle {bundle}, which {image} needs: {e}");
    let (dir, new) = st::store_bundle(top, fs, free(top), &bundle).map_err(at)?;
    if new {
        let rel = dir.strip_prefix(top).unwrap_or(&dir);
        log(&format!(
            "kernel bundle {bundle}: in {}, for {image}, whose kernel is not one the machine runs",
            rel.display()
        ));
    }
    // An install from the store checks its signature, where nothing can be done about a bad one.
    let (dir, digest) = Store::open(top).and_then(|s| s.bundle(&bundle)).ok_or_else(|| at("not stored".into()))?;
    let image = Arc::new(st::read_image(&dir, &digest).map_err(at)?);
    kernel::look_up(&bundle, Some(&Layout { dir, digest, image, mount: mount.clone() })).map_err(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_images::oci;
    use std::os::unix::fs::symlink;

    fn d(c: char) -> String {
        format!("sha256:{}", c.to_string().repeat(64))
    }

    /// A store in dir of the layouts `held`: (directory, the digest it holds, the image it is stored as).
    fn store(dir: &Path, held: &[(&str, char, Option<&str>)]) -> Store {
        let images = dir.join("psboot/images");
        let _ = fs::remove_dir_all(&images);
        fs::create_dir_all(&images).unwrap();
        for (name, digest, image) in held {
            let l = images.join(name);
            fs::create_dir_all(&l).unwrap();
            fs::write(l.join("oci-layout"), psboot_images::store::LAYOUT_VERSION).unwrap();
            let named = image.map_or(String::new(), |i| format!(r#","annotations":{{"{}":"{i}"}}"#, oci::REF_NAME));
            let index = format!(
                r#"{{"schemaVersion":2,"manifests":[{{"mediaType":"{}","digest":"{}","size":1{named}}}]}}"#,
                oci::MANIFEST,
                d(*digest)
            );
            fs::write(l.join("index.json"), index).unwrap();
        }
        Store::open(dir).unwrap()
    }

    const BAZZITE: &str = "ghcr.io/o/bazzite:stable";
    const BLUEFIN: &str = "ghcr.io/o/bluefin:lts";
    const RT_E: &str = "runtime-eeeeeeeeeeee";
    const RT_F: &str = "runtime-ffffffffffff";

    fn rt(c: char) -> String {
        format!("ghcr.io/o/psboot-install-runtime@{}", d(c))
    }

    #[test]
    fn picks_from_stores() {
        let t = std::env::temp_dir().join(format!("psboot-install-store-pick-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let (a, b) = (t.join("a"), t.join("b"));
        let at =
            |i: usize, name: &str, c| Some((i, if i == 0 { &a } else { &b }.join("psboot/images").join(name), d(c)));

        // No store: psboot/images without a layout is none.
        fs::create_dir_all(a.join("psboot/images/empty")).unwrap();
        assert!(Store::open(&a).is_none());
        assert_eq!(pick(&[], BAZZITE, &rt('e')), Picked::default());

        // A store without the image: another image's layout, another runtime, which is not taken for it.
        let s = store(&a, &[("bluefin", 'b', Some(BLUEFIN)), ("other", 'c', None), (RT_F, 'f', None)]);
        let p = pick(&[("/dev/sda1", &s)], BAZZITE, &rt('e'));
        assert_eq!((p.image, p.runtime, p.runtime_note), (None, None, None));
        assert_eq!(p.notes, [format!("the image store on /dev/sda1: 3 layouts, none stored as {BAZZITE}")]);

        // The image, by its digest too, and the runtime.
        let s = store(&a, &[("bazzite", 'a', Some(BAZZITE)), (RT_E, 'e', None), (RT_F, 'f', None)]);
        for i in [BAZZITE, &format!("ghcr.io/o/bazzite@{}", d('a'))] {
            let p = pick(&[("/dev/sda1", &s)], i, &rt('f'));
            assert_eq!((p.image, p.runtime, p.runtime_note), (at(0, "bazzite", 'a'), at(0, RT_F, 'f'), None), "{i}");
        }
        // Another version's runtime with the image: that one, said so.
        let p = pick(&[("/dev/sda1", &s)], BAZZITE, &rt('9'));
        assert_eq!(p.runtime, at(0, RT_E, 'e'));
        assert!(p.runtime_note.unwrap().ends_with(&format!("the one stored with the image, {}, is used", d('e'))));

        // Two stores: the first with the image wins, the runtime from the other.
        let two = store(&b, &[("x", 'c', Some(BAZZITE)), ("y", 'a', Some(BAZZITE)), (RT_E, 'e', None)]);
        let p = pick(&[("/dev/sda1", &store(&a, &[(RT_F, 'f', None)])), ("/dev/sdb1", &two)], BAZZITE, &rt('f'));
        assert_eq!((p.image, p.runtime), (at(1, "x", 'c'), at(0, RT_F, 'f')));
        let one = store(&a, &[("bazzite", 'a', Some(BAZZITE))]);
        let p = pick(&[("/dev/sda1", &one), ("/dev/sdb1", &two)], BAZZITE, &rt('e'));
        assert_eq!((p.image, p.runtime), (at(0, "bazzite", 'a'), at(1, RT_E, 'e')));
        fs::remove_dir_all(&t).unwrap();
    }

    /// A runtime named by its index's digest: taken from a layout that has the index's manifest for this machine, else
    /// from its registry, said why.
    #[test]
    fn a_runtime_by_its_index() {
        let t = std::env::temp_dir().join(format!("psboot-install-store-index-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let other = if ARCH == "arm64" { "amd64" } else { "arm64" };
        let runtime = |archs: &[&str]| {
            let mut s = store(&t, &[("bazzite", 'a', Some(BAZZITE)), (RT_E, 'e', None)]);
            let children = archs.iter().map(|a| {
                format!(
                    r#",{{"mediaType":"{}","digest":"{}","size":1,"platform":{{"architecture":"{a}","os":"linux"}}}}"#,
                    oci::MANIFEST,
                    d('f')
                )
            });
            let index = format!(
                r#"{{"schemaVersion":2,"manifests":[{{"mediaType":"{}","digest":"{}","size":1}}{}]}}"#,
                oci::INDEX,
                d('e'),
                children.collect::<String>()
            );
            s.layouts[1].index = index;
            s
        };
        let s = runtime(&[other, ARCH]);
        let p = pick(&[("/dev/sda1", &s)], BAZZITE, &rt('e'));
        assert_eq!((p.runtime.map(|r| r.1), p.runtime_note), (Some(t.join("psboot/images").join(RT_E)), None));
        let p = pick(&[("/dev/sda1", &s)], BAZZITE, &rt('9'));
        assert_eq!(p.runtime, Some((0, t.join("psboot/images").join(RT_E), d('e'))));
        let s = runtime(&[other]);
        assert_eq!(pick(&[("/dev/sda1", &s)], BAZZITE, &rt('9')).runtime, None);
        let p = pick(&[("/dev/sda1", &s)], BAZZITE, &rt('e'));
        assert_eq!(p.runtime, None);
        assert_eq!(
            p.runtime_note.unwrap(),
            format!(
                "the image store on /dev/sda1 has the installer runtime {} for another architecture, not this \
                 machine's ({ARCH}), which comes from its registry; storing the image again on this machine adds it",
                rt('e')
            )
        );
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn checks_the_copy() {
        let t = std::env::temp_dir().join(format!("psboot-install-store-check-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let blob = |b: &[u8]| (oci::digest(b), b.to_vec());
        let (config, layer) = (blob(br#"{"architecture":"amd64","os":"linux"}"#), blob(&[7; 3000]));
        let manifest = format!(
            r#"{{"schemaVersion":2,"mediaType":"{}","config":{{"mediaType":"{}","digest":"{}","size":{}}},"layers":[{{"mediaType":"application/vnd.oci.image.layer.v1.tar+zstd","digest":"{}","size":3000}}]}}"#,
            oci::MANIFEST,
            oci::CONFIG,
            config.0,
            config.1.len(),
            layer.0
        );
        let digest = oci::digest(manifest.as_bytes());
        let plan = psboot_images::store::Plan::new(manifest.as_bytes(), &digest).unwrap();
        let dir = t.join("l");
        fs::create_dir_all(dir.join("blobs/sha256")).unwrap();
        for (d, b) in [&config, &layer, &(digest.clone(), manifest.clone().into_bytes())] {
            fs::write(dir.join(oci::blob_path(d).unwrap()), b).unwrap();
        }
        fs::write(dir.join("oci-layout"), psboot_images::store::LAYOUT_VERSION).unwrap();
        fs::write(dir.join("index.json"), &plan.index_json).unwrap();
        let image = st::check(&dir, &digest).unwrap();
        assert_eq!(st::size(&image), 3000 + config.1.len() as u64);
        assert_eq!(st::first_layer(&dir, &image).unwrap(), dir.join(oci::blob_path(&layer.0).unwrap()));
        assert!(st::check(&dir, &d('a')).unwrap_err().ends_with(&format!("index.json: no {}", d('a'))));
        // A blob that fails its check is named.
        let bad = dir.join(oci::blob_path(&layer.0).unwrap());
        let mut b = layer.1.clone();
        b[1000] = 8;
        fs::write(&bad, &b).unwrap();
        let e = st::check(&dir, &digest).unwrap_err();
        assert!(e.starts_with(&format!("{}: {}: the data's digest is", bad.display(), layer.0)), "{e}");
        fs::write(&bad, &layer.1[..10]).unwrap();
        assert_eq!(
            st::check(&dir, &digest).unwrap_err(),
            format!("{}: {}: 10 bytes, not 3000", bad.display(), layer.0)
        );
        fs::remove_file(&bad).unwrap();
        assert!(st::check(&dir, &digest).unwrap_err().starts_with(&bad.display().to_string()));
        fs::remove_dir_all(&t).unwrap();
    }

    /// A bad copy of the image is passed over for the next, in its store and in others; with none good, said why. The
    /// runtime the same.
    #[test]
    fn a_bad_image_is_passed_over() {
        let t = std::env::temp_dir().join(format!("psboot-install-store-copies-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let copy = |dev: &str, name: &str, reference: &str, bad: bool| {
            let top = t.join(dev);
            let (made, digest) = crate::kernel::tests::bundle_layout(&top, reference, &[("x", name.as_bytes())]);
            let dir = made.with_file_name(name);
            fs::rename(&made, &dir).unwrap();
            if bad {
                fs::write(dir.join(oci::blob_path(&oci::digest(name.as_bytes())).unwrap()), b"x").unwrap();
            }
            (dir, digest)
        };
        let stores = || {
            let open = |dev: &&str| {
                let dir = t.join(dev);
                Some((Arc::new(Mount { dev: dev.to_string(), dir: dir.clone(), ours: false }), Store::open(&dir)?))
            };
            ["sda1", "sdb1"].iter().filter_map(open).collect::<Vec<_>>()
        };
        copy("sda1", "a", BAZZITE, true);
        let (_, runtime) = copy("sda1", RT_E, "r.invalid/o/rt:x", true);
        let runtime = format!("r.invalid/o/rt@{runtime}");
        let f = good_copies(stores(), BAZZITE, &runtime).unwrap();
        assert!(f.image.is_none() && f.runtime.is_none());
        let missing = f.missing(BAZZITE);
        assert!(missing[0].contains("the copy in the image store on sda1 is bad; store it again"), "{missing:?}");
        assert!(missing[1].starts_with("the installer runtime (") && f.bad_runtime.is_some(), "{missing:?}");

        let (other, _) = copy("sdb1", "c", BAZZITE, false);
        let (rt, _) = copy("sdb1", RT_E, "r.invalid/o/rt:x", false);
        let f = good_copies(stores(), BAZZITE, &runtime).unwrap();
        assert_eq!((f.image.unwrap().dir, f.runtime.unwrap().dir), (other, rt));
        assert_eq!((f.bad_image, f.bad_runtime), (None, None));
        let (beside, _) = copy("sda1", "b", BAZZITE, false);
        assert_eq!(good_copies(stores(), BAZZITE, &runtime).unwrap().image.unwrap().dir, beside);
        fs::remove_dir_all(&t).unwrap();
    }

    /// A bad copy of the kernel bundle is passed over for the next store's; with none good, said why.
    #[test]
    fn a_bad_bundle_is_passed_over() {
        let t = std::env::temp_dir().join(format!("psboot-install-store-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let copy = |dev: &str, bad: bool| {
            let top = t.join(dev);
            let (dir, digest) = crate::kernel::tests::bundle_layout(&top, "r.invalid/o/b:x", &[("vmlinuz", b"k")]);
            let blob = dir.join(oci::blob_path(&oci::digest(b"k")).unwrap());
            if bad {
                fs::write(&blob, b"x").unwrap();
            }
            (checked(&Arc::new(Mount { dev: dev.into(), dir: top, ours: false }), dir, digest), blob)
        };
        let ((bad, blob), (good, _)) = (copy("sda1", true), copy("sdb1", false));
        let why = bad.as_ref().err().cloned().unwrap();
        assert!(why.starts_with(&blob.display().to_string()), "{why}");
        assert!(why.ends_with("the copy in the image store on sda1 is bad; store it again"), "{why}");
        let (kernel, bad_kernel) = first_good([bad.clone(), good].into_iter()).unwrap();
        assert_eq!((kernel.unwrap().dev(), bad_kernel), ("sdb1", None));
        let (kernel, bad_kernel) = first_good([bad].into_iter()).unwrap();
        assert!(kernel.is_none());
        assert_eq!(bad_kernel, Some(why));
        assert!(matches!(first_good([].into_iter()), Ok((None, None))));
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn where_stores_are_looked_for() {
        let t = std::env::temp_dir().join(format!("psboot-install-store-devs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let block = t.join("class/block");
        fs::create_dir_all(&block).unwrap();
        let dev = |path: &str, partition: bool| {
            let d = t.join("devices").join(path);
            fs::create_dir_all(&d).unwrap();
            if partition {
                fs::write(d.join("partition"), "1").unwrap();
            }
            symlink(&d, block.join(d.file_name().unwrap())).unwrap();
        };
        for (p, part) in [
            ("usb/sda", false),
            ("usb/sda/sda1", true),
            ("usb/sda/sda2", true),
            ("usb/sdb", false),
            ("usb/sdc", false),
            ("usb/sdc/sdc1", true),
            ("nvme/nvme0n1", false),
            ("nvme/nvme0n1/nvme0n1p1", true),
            ("virtual/loop0", false),
            ("virtual/loop3", false),
            ("virtual/loop3/loop3p1", true),
            ("virtual/zram0", false),
        ] {
            dev(p, part);
        }
        let c = |also: &[&str], skip: &[&str]| {
            let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
            candidates(&block, &s(also), &s(skip), &|d| d.starts_with("nvme"))
        };
        assert_eq!(c(&[], &[]), ["/dev/sda1", "/dev/sda2", "/dev/sdb", "/dev/sdc1"]);
        assert_eq!(c(&["loop3"], &["/dev/sda1", "/dev/sdc"]), ["/dev/loop3p1", "/dev/sda2", "/dev/sdb"]);
        fs::remove_dir_all(&t).unwrap();
    }
}
