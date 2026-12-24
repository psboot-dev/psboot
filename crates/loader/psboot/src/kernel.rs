//! Another kernel (README): an entry whose image's kernel is not one the machine runs boots the kernel bundle in
//! its root's /var ([`psboot_core::kernel_bundle`]) instead, with the entry's own initramfs and the bundle's
//! archive after it. An update keeps the bundle before it that started: Advanced's "Previous kernel" boots an entry on
//! that one.
use crate::{Boot, MNT, Picked, Place, Plugin, Root, bls, cpio, disk, log, policy, title, ui};
use psboot_core::kernel_bundle::{self as bundle, configs, kernel_configs, native, words};
use std::ffi::CStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

/// Where the root is mounted when the entries came from another file system (a /boot partition, an ESP).
const ROOT: &str = "/run/psboot-kernel-root";
const ROOT_C: &CStr = c"/run/psboot-kernel-root";
/// Where the ESP psboot was started from is mounted for the bundle's [`bundle::ESP`] files.
const ESP: &str = "/run/psboot-kernel-esp";
const ESP_C: &CStr = c"/run/psboot-kernel-esp";
/// Its item in Advanced.
const PREVIOUS_KERNEL: &str = "Previous kernel";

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

/// A bundle's files, in `dir` of a /var.
struct Bundle {
    dir: &'static str,
    kernel: PathBuf,
    archive: PathBuf,
    args: Vec<String>,
    native: Vec<String>,
    esp: Vec<String>,
    release: String,
    digests: String,
}

impl Bundle {
    /// The one in `var` to boot: with `previous` the one kept, else the latest.
    fn of(var: &Path, previous: bool) -> Option<Bundle> {
        previous.then(|| Bundle::at(var, bundle::PREVIOUS)).flatten().or_else(|| Bundle::at(var, bundle::DIR))
    }

    /// The one kept in `var`, when it is another than the latest.
    fn kept(var: &Path) -> Option<Bundle> {
        let latest = Bundle::at(var, bundle::DIR)?;
        Bundle::at(var, bundle::PREVIOUS).filter(|b| b.digests.is_empty() || b.digests != latest.digests)
    }

    fn at(var: &Path, name: &'static str) -> Option<Bundle> {
        let dir = var.join(name);
        let (kernel, archive) = (dir.join("vmlinuz"), dir.join("bundle.img"));
        if !kernel.is_file() || !archive.is_file() {
            return None;
        }
        let text = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
        let read = |name: &str| words(&text(name));
        Some(Bundle {
            dir: name,
            kernel,
            archive,
            args: read("cmdline"),
            native: read("native"),
            esp: read(bundle::ESP),
            release: text("release").trim().into(),
            digests: text(bundle::DIGESTS).trim().into(),
        })
    }
}

/// `more` added to the entry's arguments, each whose key the entry does not name already; as extra arguments too,
/// which a platform's trampoline adds to the entry's own.
fn add_args(options: &mut Vec<String>, extra: &mut Vec<String>, more: &[String]) {
    let key = |a: &str| a.split_once('=').map_or(a, |(k, _)| k).to_string();
    let named: Vec<String> = options.iter().map(|a| key(a)).collect();
    for a in more.iter().filter(|a| !named.contains(&key(a))) {
        options.push(a.clone());
        extra.push(a.clone());
    }
}

/// The root's file system for `options`: /mnt when `has` finds it there, else the one `root=` names, mounted on
/// [`ROOT`].
fn root(options: &[String], has: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    if has(Path::new(MNT)) {
        return Some(MNT.into());
    }
    let dev = options.iter().find_map(|a| a.strip_prefix("root=")).and_then(disk::node)?;
    fs::create_dir_all(ROOT).ok()?;
    disk::mount_at(&dev, ROOT, libc::MS_RDONLY).map_err(|e| log!("{}: {e}", dev.display())).ok()?;
    Some(PathBuf::from(ROOT)).filter(|r| has(r)).or_else(|| {
        disk::umount(ROOT_C);
        None
    })
}

/// The release of a kernel named as distributions install them: `vmlinuz-<release>`, or `<release>/linux` (BLS
/// Type 1 as kernel-install lays it out).
fn release(kernel: &Path) -> Option<String> {
    let name = kernel.file_name()?.to_str()?;
    match name.strip_prefix("vmlinuz-") {
        Some(r) => Some(r.to_string()),
        None if name == "linux" => kernel.parent()?.file_name()?.to_str().map(String::from),
        None => None,
    }
}

/// An entry's root, its bundle, and whether its image's kernel is one the machine runs (None: not known).
struct Found {
    root: PathBuf,
    bundle: Bundle,
    native: Option<bool>,
}

impl Found {
    fn wanted(&self, mode: Mode) -> bool {
        mode == Mode::Bundle || self.native == Some(false)
    }

    /// A system whose layout knows the entry's /var (bootc's) has its image in the entry's tree; else the root is
    /// the image, its kernel the release the entry's kernel file is named by.
    fn of(title: &str, options: &[String], kernel: &Path, previous: bool) -> Option<Found> {
        if let Some(var) = bls::var_of(options) {
            let root = root(options, |r| r.join(&var).join(bundle::DIR).is_dir())?;
            let bundle = Bundle::of(&root.join(&var), previous)?;
            let mut known = None;
            match bls::tree_of(options) {
                Some(t) => known = native(&configs(&root.join(t.trim_start_matches('/')), None), &bundle.native),
                None => {
                    let read =
                        bls::read_tree(&root, options, &mut |t| known = native(&configs(t, None), &bundle.native));
                    if let Some(Err(e)) = read {
                        log!("{title}: its kernel not known ({e})");
                    }
                }
            }
            return Some(Found { root, bundle, native: known });
        }
        let release = release(kernel)?;
        let root = root(options, |r| r.join("var").join(bundle::DIR).is_dir())?;
        let bundle = Bundle::of(&root.join("var"), previous)?;
        let known = native(&kernel_configs(&root, &release, kernel), &bundle.native);
        Some(Found { root, bundle, native: known })
    }
}

/// Boots the bundle in an entry's /var for an image whose kernel is not one the machine runs.
pub struct Kernel(Mutex<State>);

pub static KERNEL: Kernel = Kernel(Mutex::new(State { scanning: None, kept: None, roots: vec![], picked: None }));

struct State {
    /// The release of a kept bundle's kernel ([`Bundle::kept`]): in the scan under way, and in the last one.
    scanning: Option<String>,
    kept: Option<String>,
    /// The disks' roots, and their entries' names and ids.
    roots: Vec<(PathBuf, Vec<(String, String)>)>,
    /// The entry picked to boot on its kept bundle: its root and id.
    picked: Option<(PathBuf, String)>,
}

/// An entry a kept bundle boots: its root, its number there, its id, and how it is listed.
struct Kept {
    dev: PathBuf,
    n: usize,
    id: String,
    item: ui::Item,
}

/// Those of `entries`, the names and ids of the root on `dev`, that boot on a kept bundle.
fn kept_on(dev: &Path, entries: &[(String, String)]) -> Vec<Kept> {
    if let Err(e) = crate::mount(dev) {
        log!("cannot mount {}: {e}", dev.display());
        return vec![];
    }
    let o = crate::opts();
    let mut kept = vec![];
    for (conf, e) in bls::mounted().entries() {
        let (name, id) = (bls::loader_id(&conf, &e), bls::mounted().entry_id(&conf, &e));
        let Some(n) = entries.iter().position(|x| *x == (name.clone(), id.clone())) else { continue };
        let (title, options) = (bls::title(&conf, &e), crate::arguments(&o, &[], dev, bls::options(&e)).0);
        let mode = Mode::of(&options);
        if mode == Mode::Entry || (policy().locked && bls::mounted().uki_file(&e).is_some()) {
            continue;
        }
        let kernel = bls::mounted().resolve(&e.linux).unwrap_or_default();
        let found = Found::of(&title, &options, &kernel, true);
        disk::umount(ROOT_C);
        if let Some(f) = found.filter(|f| f.bundle.dir == bundle::PREVIOUS && f.wanted(mode)) {
            let item = ui::Item { title, value: f.bundle.release, ..Default::default() };
            kept.push(Kept { dev: dev.into(), n, id, item });
        }
    }
    disk::umount(psboot_core::MNT_C);
    kept
}

impl Plugin for Kernel {
    fn name(&self) -> &'static str {
        "kernel-bundle"
    }

    fn options(&self) -> &'static [&'static str] {
        &["kernel"]
    }

    fn scanning(&self, _dev: &Path, root: &Path) {
        let mut s = self.0.lock().unwrap();
        if s.scanning.is_none() {
            s.scanning = bls::vars(root).iter().find_map(|v| Bundle::kept(v)).map(|b| b.release);
        }
    }

    fn scanned(&self, roots: &[Root]) {
        let names = |r: &Root| r.entries.iter().map(|e| (e.name.clone(), e.id.clone())).collect();
        let mut s = self.0.lock().unwrap();
        s.kept = s.scanning.take();
        s.roots = roots.iter().map(|r| (r.dev.clone(), names(r))).collect();
    }

    fn items(&self, place: Place) -> Vec<ui::Item> {
        let kept = self.0.lock().unwrap().kept.clone().filter(|_| place == Place::Advanced);
        let item = |value| ui::Item {
            title: PREVIOUS_KERNEL.into(),
            root: "Starts a system on the kernel from before its last update".into(),
            value,
            look: ui::Look::system("kernel", PREVIOUS_KERNEL, ui::accent::SYSTEM),
            ..Default::default()
        };
        kept.map(item).into_iter().collect()
    }

    /// The entry to boot on its kept bundle, asked for when there are more.
    fn picked(&self, _place: Place, _n: usize) -> Picked {
        let roots = self.0.lock().unwrap().roots.clone();
        let mut kept: Vec<Kept> = roots.iter().flat_map(|(dev, entries)| kept_on(dev, entries)).collect();
        log!("{PREVIOUS_KERNEL}: {} entries", kept.len());
        let at = match kept.len() {
            0 => {
                ui::tell(title(), PREVIOUS_KERNEL, "No system here boots on it.");
                return Picked::Nothing;
            }
            1 => 0,
            _ => {
                let shown: Vec<ui::Item> = kept.iter().map(|k| k.item.clone()).collect();
                let menu = ui::Menu { title: PREVIOUS_KERNEL, entries: &shown, back: true, ..Default::default() };
                let ui::Choice::Boot(i) = ui::choose(menu) else { return Picked::Nothing };
                i
            }
        };
        let Kept { dev, n, id, .. } = kept.swap_remove(at);
        self.0.lock().unwrap().picked = Some((dev.clone(), id));
        Picked::Entry(dev, n)
    }

    fn prepare(&self, b: &mut Boot) {
        let picked = self.0.lock().unwrap().picked.take().is_some_and(|(dev, id)| dev == b.dev && id == b.id);
        let mode = Mode::of(&b.options);
        let previous = picked || mode == Mode::Previous;
        swap(b, mode, policy().locked, |b| Found::of(&b.title, &b.options, &b.kernel, previous));
    }
}

/// `b`'s kernel, initrd and arguments as the bundle has them when it is to boot. Locked down, a UKI was checked
/// whole and its files are not replaced by unsigned ones from /var.
fn swap(b: &mut Boot, mode: Mode, locked: bool, find: impl Fn(&Boot) -> Option<Found>) {
    if mode == Mode::Entry {
        return;
    }
    if locked && b.stub.is_uki() {
        log!("{}: a UKI under Secure Boot boots its own kernel, not a kernel bundle", b.title);
        return;
    }
    let found = find(b);
    let staged = found
        .as_ref()
        .filter(|f| f.wanted(mode))
        .map(|f| (stage(&f.bundle, &b.initrd), f.bundle.args.clone(), f.bundle.dir));
    if found.as_ref().is_none_or(|f| f.root.starts_with(ROOT)) {
        // Mounted there or not: a root without a bundle is not left mounted either.
        disk::umount(ROOT_C);
    }
    match staged {
        None => {}
        Some((Ok((kernel, initrd)), args, dir)) => {
            log!("{}: booting the kernel in its /var/{dir}", b.title);
            (b.kernel, b.initrd) = (kernel, initrd);
            if !b.stub.sealed {
                add_args(&mut b.options, &mut b.extra, &args);
            }
        }
        Some((Err(e), ..)) => log!("the kernel bundle not staged ({e}): booting the entry's"),
    }
}

/// The bundle's kernel and the entry's `initrd` with the archive, its digests for the system's /run and the ESP's files
/// after it, in psboot's scratch directory: the root they are on is unmounted before the kexec.
fn stage(bundle: &Bundle, initrd: &Path) -> Result<(PathBuf, PathBuf), String> {
    let size = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
    let total = size(&bundle.kernel) + size(&bundle.archive) + size(initrd);
    if total > psboot_core::room() {
        return Err(format!("{} MiB, more than the memory free for it", total >> 20));
    }
    let scratch = Path::new(psboot_core::SCRATCH);
    let (kernel, out) = (scratch.join("bundle-vmlinuz"), scratch.join("bundle-initrd.img"));
    fs::create_dir_all(scratch).map_err(|e| at(scratch, e))?;
    fs::copy(&bundle.kernel, &kernel).map_err(|e| at(&bundle.kernel, e))?;
    let mut files = vec![initrd.to_path_buf(), bundle.archive.clone()];
    if !bundle.digests.is_empty() {
        let (name, to) =
            (format!("{}/psboot-kernel/{}", bundle::TO_RUN, bundle::DIGESTS), scratch.join("bundle-digests.cpio"));
        let archive = cpio::write([cpio::Entry::new(&name, cpio::FILE | 0o644, bundle.digests.as_bytes())]);
        archive.and_then(|a| fs::write(&to, a)).map_err(|e| at(&to, e))?;
        files.push(to);
    }
    let esp = esp_files(&bundle.esp, scratch);
    files.extend(esp.iter().cloned());
    let joined = bls::joined(&files, &out).map(drop).map_err(|e| at(&out, e));
    esp.iter().for_each(|f| drop(fs::remove_file(f)));
    joined?;
    Ok((kernel, out))
}

/// `names` from the ESP psboot was started from, copied into `scratch`: those it has.
fn esp_files(names: &[String], scratch: &Path) -> Vec<PathBuf> {
    if names.is_empty() {
        return vec![];
    }
    let Some(dev) = psboot_core::home::started_node() else {
        log!("no ESP psboot was started from: the bundle's {} left out", names.join(", "));
        return vec![];
    };
    if let Err(e) = fs::create_dir_all(ESP).and_then(|()| disk::peek_at(&dev, ESP, false)) {
        log!("{}: {e}; the bundle's {} left out", dev.display(), names.join(", "));
        return vec![];
    }
    let mut copied = vec![];
    for (i, name) in names.iter().enumerate() {
        let Some(rel) = on_esp(name) else {
            log!("{name}: not a file on the ESP; left out");
            continue;
        };
        let from = Path::new(ESP).join(rel);
        let to = scratch.join(format!("bundle-esp-{i}"));
        match fs::copy(&from, &to) {
            Ok(_) => copied.push(to),
            Err(e) => log!("{name} on {}: {e}; left out", dev.display()),
        }
    }
    disk::umount(ESP_C);
    copied
}

/// `name` as a path under the ESP: one of normal components only, so that it cannot leave the ESP.
fn on_esp(name: &str) -> Option<&Path> {
    let p = Path::new(name.trim_start_matches('/'));
    (p.components().next().is_some() && p.components().all(|c| matches!(c, Component::Normal(_)))).then_some(p)
}

fn at(p: &Path, e: std::io::Error) -> String {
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
    }

    #[test]
    fn a_kernels_release() {
        assert_eq!(release(Path::new("/mnt/boot/vmlinuz-6.12.48+deb13-amd64")).as_deref(), Some("6.12.48+deb13-amd64"));
        let bls = Path::new("/mnt/boot/abc/7.3.9-200.fc44.x86_64/linux");
        assert_eq!(release(bls).as_deref(), Some("7.3.9-200.fc44.x86_64"));
        assert_eq!(release(Path::new("/mnt/boot/bzImage")), None);
    }

    #[test]
    fn a_bundle_needs_its_kernel_and_archive() {
        let var = std::env::temp_dir().join(format!("psboot-kernel-bundle-at-{}", std::process::id()));
        let _ = fs::remove_dir_all(&var);
        let t = var.join(bundle::DIR);
        fs::create_dir_all(&t).unwrap();
        assert!(Bundle::of(&var, false).is_none());
        fs::write(t.join("vmlinuz"), "k").unwrap();
        assert!(Bundle::of(&var, false).is_none());
        fs::write(t.join("bundle.img"), "a").unwrap();
        assert!(Bundle::of(&var, false).unwrap().args.is_empty());
        fs::write(t.join("cmdline"), "x=1 # y\n").unwrap();
        fs::write(t.join("native"), "CONFIG_DRM_ASAHI\n").unwrap();
        fs::write(t.join("esp"), "vendorfw/firmware.cpio\n").unwrap();
        let b = Bundle::of(&var, false).unwrap();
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
        let of = |previous| Bundle::of(&var, previous).map(|b| b.release).unwrap();
        bundle(bundle::DIR, "7.4\n", "sha256:b\n");
        assert_eq!((of(false), of(true)), ("7.4".into(), "7.4".into()), "none kept");
        assert!(Bundle::kept(&var).is_none());
        bundle(bundle::PREVIOUS, "7.3\n", "sha256:a\n");
        assert_eq!((of(false), of(true)), ("7.4".into(), "7.3".into()));
        assert_eq!(Bundle::kept(&var).unwrap().release, "7.3");
        bundle(bundle::PREVIOUS, "7.4\n", "sha256:b\n");
        assert!(Bundle::kept(&var).is_none(), "the latest itself");
        fs::remove_dir_all(&var).unwrap();
    }

    #[test]
    fn only_names_on_the_esp() {
        assert_eq!(on_esp("/vendorfw/firmware.cpio"), Some(Path::new("vendorfw/firmware.cpio")));
        assert_eq!(on_esp("../x"), None);
        assert_eq!(on_esp("/a/../../x"), None);
        assert_eq!(on_esp("/"), None);
    }

    #[test]
    fn a_uki_under_secure_boot_keeps_its_kernel() {
        let uki = PathBuf::from("/mnt/EFI/Linux/a.efi");
        let mut b = Boot {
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
        };
        swap(&mut b, Mode::Bundle, true, |_| panic!("a bundle looked for"));
        assert_eq!((b.kernel, b.initrd), ("/run/psboot/vmlinuz-6.1".into(), "/run/psboot/initrd".into()));
        assert_eq!(b.options, o("root=/dev/psboot-test-none psboot.kernel=bundle"));
    }
}
