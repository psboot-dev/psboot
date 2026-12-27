//! A kernel bundle (psboot's docs/kernel-bundle.md) in a root's /var: `psboot-install kernel`, which the OS runs
//! on the bundle's kernel when an image is staged, and an install of an image whose kernel is not one the machine runs.
use crate::platform::{Bundle, platform};
use crate::root::image_root;
use crate::runtime;
use crate::signature::{Signed, Signer};
use crate::store::Layout;
use crate::variant::{self, Os};
use crate::{Res, label, log, step, update, wait_for, warn};
use psboot_bootc_layout::root_var;
use psboot_core::home;
use psboot_formats::kernel_bundle::{
    DIGESTS, DIR, DUE, EFI, ESP, FILES, FORMAT, GOOD, HOOK, IMAGE, KERNEL, NATIVE, NEW, PREVIOUS, RELEASE, RUN,
    SIGNATURE, SIGNED, SIGNER, SUMS, TRIES, VARIANTS, kept, native_in, readable, words,
};
use psboot_images::oci::{self, Image};
use psboot_registry::store as st;
use psboot_rt::efivar;
use std::collections::BTreeSet;
use std::ffi::CString;
use std::fs::{self, File, Permissions, TryLockError};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// What every SELinux policy of Fedora's calls /var/lib and what it has no other name for in it.
const VAR_LIB_LABEL: &str = "system_u:object_r:var_lib_t:s0";

/// Beside the bundles, locked while one is changed.
const LOCK: &str = "kernel.lock";
/// How long another run may take, in seconds: a whole download.
const LOCK_WAIT: u32 = 900;

/// The directory on psboot's partition at which psboot-stub, which sees no bundle in a /var, leaves every boot to
/// psboot's Linux. That takes an empty one for no bundle.
const MARKER: &str = "psboot/kernel";

/// The artifact, in place of any other.
pub const ENV: &str = "PSBOOT_KERNEL_BUNDLE";

/// What a platform's bundle goes out as: a tag is a channel's name (`latest`), or that with `-<variant>` after it. The
/// workflow that signs one of an artifact's channels signs them all.
const CHANNELS: [&str; 3] = ["latest", "beta", "pre"];

/// The artifact of `image` without its tag, its channel, and what the tag has after that; None when it is no channel's.
fn channel_of(image: &str) -> Option<(&str, &str, &str)> {
    let (artifact, tag) = image.rsplit_once(':')?;
    let (channel, variant) = CHANNELS.iter().find_map(|c| Some((*c, tag.strip_prefix(c)?)))?;
    (variant.is_empty() || variant.starts_with('-')).then_some((artifact, channel, variant))
}

/// `image` in `channel`, the variant as it is.
fn in_channel(image: &str, channel: &str) -> Res<String> {
    if !CHANNELS.contains(&channel) {
        return Err(format!("no channel {channel}: {}", CHANNELS.join(", ")));
    }
    let (artifact, _, variant) = channel_of(image).ok_or_else(|| format!("{image} is in no channel"))?;
    Ok(format!("{artifact}:{channel}{variant}"))
}

/// Whether one workflow signs both.
fn same_signer(a: &str, b: &str) -> bool {
    a == b || channel_of(a).zip(channel_of(b)).is_some_and(|(a, b)| a.0 == b.0)
}

/// The artifact: [`ENV`], else the one the bundle in `var` came from, else `default` (the platform's).
pub fn image(var: Option<&Path>, default: Option<&str>) -> Option<String> {
    let env = std::env::var(ENV).ok();
    let kept = || fs::read_to_string(var?.join(DIR).join(IMAGE)).ok();
    let named = |i: Option<String>| i.map(|i| i.trim().to_string()).filter(|i| !i.is_empty());
    named(env).or_else(|| named(kept())).or_else(|| named(default.map(String::from)))
}

/// `kernel [ROOT]`: the bundle in the /var of ROOT (an install's root, mounted), else of this system, from the
/// artifact [`image`] names, or the one of the `variants` for that system ([`fitting`]), the running bundle's where the
/// program has none; in `channel` when one is given, from where later updates come then too. `identity` signs `default`
/// and the `variants`; without it, whom the running bundle or the one in that /var names ([`signer_of`]).
pub fn command(
    root: Option<&str>,
    channel: Option<&str>,
    default: Option<String>,
    variants: &[(String, String)],
    identity: Option<String>,
) -> Res {
    let (var, running) = match root {
        Some(r) => (root_var(Path::new(r))?, None),
        None => (PathBuf::from("/var"), Running::here()),
    };
    // Before anything there is read: what another run changes counts for this one.
    let _lock = locked(var.join(DIR).parent().unwrap_or(&var), LOCK_WAIT)?;
    // A /var that has none yet, of a system that runs on psboot's own: from where that is.
    let named = |dir: &Path| text(&dir.join(SIGNER)).and_then(|s| Signer::read(&s));
    let run = crate::config::hook("RUN").map_or_else(|| RUN.into(), PathBuf::from);
    let runs = named(&run);
    let brought = if variants.is_empty() { brought(&run) } else { vec![] };
    let (variants, identity) = match brought.is_empty() {
        true => (variants, identity),
        false => (&brought[..], identity.or_else(|| runs.as_ref().map(|s| s.identity.clone()))),
    };
    let from = default.as_deref().or(runs.as_ref().map(|s| s.image.as_str()));
    let tree = root.map(|r| image_root(Path::new(r)).unwrap_or_else(|_| r.into())).unwrap_or_else(|| "/".into());
    let image = fitting(&tree, &var, variants)
        .or_else(|| image(Some(&var), from))
        .ok_or_else(|| format!("no kernel bundle named: {ENV}= names one"))?;
    let image = channel.map_or(Ok(image.clone()), |c| in_channel(&image, c))?;
    let others: Vec<Signer> = runs.into_iter().chain(named(&var.join(DIR))).collect();
    let signer = signer_of(&image, default.as_deref(), variants, identity, &others);
    let had = releases(&var);
    put(&Source::of(&image, None, signer.as_ref()), &var, running.as_ref())?;
    module_dirs(Path::new(root.unwrap_or("/")), &had, &releases(&var));
    if root.is_none() {
        mark();
    }
    Ok(())
}

/// Whether psboot started this system on a firmware where psboot-stub starts entries itself: any but U-Boot.
fn by_the_stub(loader: Option<&str>, firmware: Option<&str>) -> bool {
    loader.is_some_and(|l| l.contains("psboot")) && !firmware.is_some_and(|f| f.contains("U-Boot"))
}

/// [`MARKER`] on the partition psboot was started from, where psboot-stub would start this system past the bundle. The
/// last thing a run does: it leaves this process a /run of its own.
fn mark() {
    let var = |name| efivar::text(name);
    if !by_the_stub(var("LoaderInfo").as_deref(), var("LoaderFirmwareInfo").as_deref()) {
        return;
    }
    let marked = home::started_from().ok_or_else(|| "the partition psboot was started from: not found".into());
    let marked =
        marked.and_then(|dev| own_run().and_then(|()| update::mounted(&dev.to_string_lossy(), false, mark_in)));
    match marked {
        Ok(true) => {
            log("boots of this psboot go through its menu system from now on, which finds the bundle: PCR 4, 9 and 12 \
             change once")
        }
        Ok(false) => {}
        Err(e) => warn(&format!(
            "{e}; psboot may start this system without the bundle's kernel: psbootctl config set direct=0 has it look \
             for one"
        )),
    }
}

/// [`MARKER`] made at `top`; false when it is there.
fn mark_in(top: &Path) -> Res<bool> {
    let dir = top.join(MARKER);
    if dir.is_dir() {
        return Ok(false);
    }
    fs::create_dir_all(&dir).map_err(|e| at(&dir, e))?;
    let top = File::open(top).map_err(|e| at(top, e))?;
    match unsafe { libc::syncfs(top.as_raw_fd()) } {
        0 => Ok(true),
        _ => Err(at(&dir, std::io::Error::last_os_error())),
    }
}

/// A mount namespace of this process with an empty /run, where [`update::mounted`] makes its directory: the system's is
/// read-only to psboot-kernel-update.service.
fn own_run() -> Res {
    let null = std::ptr::null();
    let done = unsafe {
        libc::unshare(libc::CLONE_NEWNS) == 0
            && libc::mount(null, c"/".as_ptr(), null, libc::MS_REC | libc::MS_SLAVE, null.cast()) == 0
            && libc::mount(c"tmpfs".as_ptr(), c"/run".as_ptr(), c"tmpfs".as_ptr(), 0, null.cast()) == 0
    };
    done.then_some(()).ok_or_else(|| format!("no mounts of its own: {}", std::io::Error::last_os_error()))
}

/// The platform's variants, as the running bundle has them in `run` ([`VARIANTS`]).
fn brought(run: &Path) -> Vec<(String, String)> {
    let file = run.join(VARIANTS);
    let pairs = text(&file).map_or(Ok(vec![]), |t| variant::pairs(&t));
    pairs.unwrap_or_else(|e| {
        log(&format!("{}: {e}", file.display()));
        vec![]
    })
}

/// `kernel --to DIR`: the platform's bundle in psboot's own directory, `dir`, mounted: what psboot boots a live image
/// on, and a system installed from one until that has its own. `default`, `variants` and `identity` as [`command`] has
/// them.
pub fn for_psboot(dir: &Path, default: Option<String>, variants: &[(String, String)], identity: Option<String>) -> Res {
    let image = image(None, default.as_deref()).ok_or_else(|| format!("no kernel bundle named: {ENV}= names one"))?;
    let signer = signer_of(&image, default.as_deref(), variants, identity, &[]);
    // Whole: a relative one can have an empty parent, which takes no label.
    let dir = &dir.canonicalize().map_err(|e| at(dir, e))?;
    let _lock = locked(dir, LOCK_WAIT)?;
    let source = Source::of(&image, None, signer.as_ref());
    put_held(&source, source.held()?, &To::psboot(dir), None).map(drop)
}

/// `signed DIR IMAGE WORKFLOW`: the bundle's files in `dir` against its list and signature there, and none beside them
/// that the list does not have.
pub fn signed(dir: &Path, image: &str, identity: &str) -> Res {
    let read = |n: &str| fs::read(dir.join(n)).map_err(|e| at(&dir.join(n), e));
    let s = Signer { image: image.into(), identity: identity.into() }.signed(&read(SUMS)?, &read(SIGNATURE)?)?;
    all_signed(dir, &s)
}

fn all_signed(dir: &Path, s: &Signed) -> Res {
    let there = fs::read_dir(dir).and_then(|d| d.map(|f| Ok(f?.file_name())).collect::<std::io::Result<Vec<_>>>());
    let there: Vec<String> =
        there.map_err(|e| at(dir, e))?.iter().map(|n| n.to_string_lossy().into_owned()).filter(|n| kept(n)).collect();
    let names = FILES.into_iter().chain(s.names()).chain(there.iter().map(String::as_str));
    names.collect::<BTreeSet<_>>().into_iter().try_for_each(|f| {
        let p = dir.join(f);
        s.check(f, &oci::digest(&fs::read(&p).map_err(|e| at(&p, e))?))
    })
}

/// Who signs the artifact `image`. The platform's `default` and its `variants`, in any channel, have one signer:
/// `identity`, else the one that `others` name for `image` or for `default`. Any other artifact has the one that `others`
/// name for it or another of its channels, if any.
fn signer_of(
    image: &str,
    default: Option<&str>,
    variants: &[(String, String)],
    identity: Option<String>,
    others: &[Signer],
) -> Option<Signer> {
    let platforms = default.into_iter().chain(variants.iter().map(|(_, i)| i.as_str())).any(|i| same_signer(i, image));
    let by = |i: &str| others.iter().find(|s| same_signer(&s.image, i)).map(|s| s.identity.clone());
    let identity = identity.filter(|_| platforms);
    let identity = identity.or_else(|| by(image)).or_else(|| default.filter(|_| platforms).and_then(by))?;
    Some(Signer { image: image.into(), identity })
}

/// Who signs the artifact `image` of an install, by the platform.
fn platform_signer(image: &str) -> Option<Signer> {
    let p = platform();
    let default = p.kernel_bundle().map(|b| b.image);
    signer_of(image, default.as_deref(), &p.kernel_variants(), p.kernel_signer(), &[])
}

/// The one of `variants` for the system in `tree`, when [`ENV`] names no bundle: the first that fits where `var` has no
/// bundle yet, else the one in place of that bundle's artifact after an upgrade of the distribution, in its channel.
fn fitting(tree: &Path, var: &Path, variants: &[(String, String)]) -> Option<String> {
    if variants.is_empty() || image(None, None).is_some() {
        return None;
    }
    let os = Os::of(tree);
    let Some(kept) = image(Some(var), None) else { return variant::first(&os, variants) };
    let of = |i: &str| channel_of(&kept).and_then(|(_, c, _)| in_channel(i, c).ok()).unwrap_or_else(|| i.into());
    let variants: Vec<_> = variants.iter().map(|(c, i)| (c.clone(), of(i))).collect();
    let next = variant::next(&os, &kept, &variants)?;
    log(&format!("{next} in place of {kept}, for the distribution as it is now"));
    Some(next)
}

/// The artifact `image`: from the registry, or from `stored`, an image store's layout of it, checked. `signer`: who
/// signs it, when that is known.
#[derive(Clone, Copy)]
struct Source<'a> {
    image: &'a str,
    stored: Option<&'a Layout>,
    signer: Option<&'a Signer>,
}

impl<'a> Source<'a> {
    /// `signer` counts for its own artifact alone: another one, or another tag, is one that root named.
    fn of(image: &'a str, stored: Option<&'a Layout>, signer: Option<&'a Signer>) -> Source<'a> {
        Source { image, stored, signer: signer.filter(|s| s.image == image) }
    }

    fn titles(&self) -> Res<Vec<(String, String)>> {
        match self.stored {
            Some(l) => st::titles(&l.dir, &l.digest),
            None => psboot_registry::titles(self.image),
        }
    }

    fn read(&self, names: &[&str]) -> Res<Vec<(String, Vec<u8>)>> {
        match self.stored {
            Some(l) => st::files(&l.dir, &l.digest, names),
            None => psboot_registry::files(self.image, names),
        }
    }

    /// The signer's list, the signature checked before anything else is downloaded. None without a signer.
    fn signed(&self) -> Result<Option<Signed>, Refused> {
        let Some(s) = self.signer else { return Ok(None) };
        let files = self.read(&[SUMS, SIGNATURE])?;
        let file = |n: &str| {
            let f = files.iter().find(|(t, _)| t == n);
            f.map(|(_, d)| d.as_slice())
                .ok_or_else(|| Refused::Signature(format!("{} is not signed: it has no {n}", self.image)))
        };
        let signed = s.signed(file(SUMS)?, file(SIGNATURE)?);
        signed.map(Some).map_err(|e| Refused::Signature(format!("{}: {e}", self.image)))
    }

    /// What it holds now, its signature checked: nothing of the bundle itself is read.
    fn held(&self) -> Result<Held, Refused> {
        self.held_with(|| self.signed())
    }

    fn held_with(&self, signed: impl FnOnce() -> Result<Option<Signed>, Refused>) -> Result<Held, Refused> {
        let bad = |e: String| format!("{}: {e}", self.image);
        // Not the signature's digest, nor its list's, which names the tag: the same files are the same bundle.
        let mut all = self.titles()?;
        all.retain(|(t, _)| t != SIGNATURE && t != SUMS);
        let digests = all.iter().map(|(_, d)| d.as_str()).collect::<Vec<_>>().join(" ");
        all.retain(|(t, _)| kept(t));
        let mut names: Vec<&str> = all.iter().map(|(t, _)| t.as_str()).collect();
        names.sort();
        if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
            return Err(bad(format!("two files named {}", w[0])).into());
        }
        if let Some(f) = FILES.iter().find(|f| !names.contains(f)) {
            return Err(format!("{} has no {f}", self.image).into());
        }
        let signed = signed()?;
        if let Some(s) = &signed {
            all.iter().try_for_each(|(n, d)| s.check(n, d)).map_err(|e| Refused::Signature(bad(e)))?;
            if let Some(f) = s.names().find(|f| !names.contains(f)) {
                return Err(Refused::Signature(bad(format!("{f} is signed and not there"))));
            }
        }
        Ok(Held { files: all, digests, time: signed.map(|s| s.time) })
    }

    /// The files of `held` with these `names`.
    fn files(&self, held: &Held, names: &[&str]) -> Res<Vec<(String, Vec<u8>)>> {
        let files = self.read(names)?;
        let same = |(n, data): &(String, Vec<u8>)| held.files.iter().any(|(f, d)| f == n && *d == oci::digest(data));
        let there = names.iter().filter(|n| held.files.iter().any(|(f, _)| f == *n)).count();
        if files.len() != there || !files.iter().all(same) {
            return Err(format!("{} changed while it was read: try again", self.image));
        }
        Ok(files)
    }

    fn native(&self) -> Res<String> {
        let files = self.files(&self.held()?, &[NATIVE])?;
        Ok(files.first().map(|(_, d)| String::from_utf8_lossy(d).into_owned()).unwrap_or_default())
    }
}

/// Why an artifact is not taken: it is not its signer's, or anything else.
#[derive(Debug, PartialEq)]
enum Refused {
    Signature(String),
    Other(String),
}

impl From<String> for Refused {
    fn from(e: String) -> Refused {
        Refused::Other(e)
    }
}

impl From<Refused> for String {
    fn from(r: Refused) -> String {
        match r {
            Refused::Signature(e) | Refused::Other(e) => e,
        }
    }
}

/// What an artifact holds: the bundle's files and the digest of each, those of all its layers but the signature's, and
/// when it was signed.
struct Held {
    files: Vec<(String, String)>,
    digests: String,
    time: Option<i64>,
}

/// The kernels of the bundles in `var`.
fn releases(var: &Path) -> Vec<String> {
    let named = |r: &String| Path::new(r).file_name().is_some_and(|n| n == r.as_str());
    [DIR, PREVIOUS].iter().filter_map(|d| text(&var.join(d).join(RELEASE))).filter(named).collect()
}

/// An empty /usr/lib/modules/<release> in `root` for each bundle's kernel, which the bundle's unit binds its modules to
/// (os.sh), so that a package manager's own kernels stay seen beside it; those of the bundles gone removed. An image's
/// /usr takes none (read-only, or the bundle's modules bound over all of it): there the unit binds over them all. In
/// /lib/modules where /lib is a directory of its own, as Alpine's.
fn module_dirs(root: &Path, had: &[String], has: &[String]) {
    let dev = |p: &Path| fs::metadata(p).map(|m| m.dev()).ok();
    let dirs = [("usr", "usr/lib/modules"), ("lib", "lib/modules")].map(|(top, m)| (root.join(top), root.join(m)));
    let Some((top, modules)) = dirs.into_iter().find(|(_, m)| m.is_dir()) else { return };
    if dev(&modules) != dev(&top) {
        return;
    }
    // Only empty ones go.
    had.iter().filter(|r| !has.contains(r)).for_each(|r| drop(fs::remove_dir(modules.join(r))));
    has.iter().for_each(|r| drop(fs::create_dir(modules.join(r))));
}

/// The bundle this system runs on: its digests as psboot left them in [`RUN`].
struct Running(String);

impl Running {
    fn here() -> Option<Running> {
        text(&Path::new(RUN).join(DIGESTS)).map(Running)
    }

    /// Whether it is the bundle in `dir`.
    fn is(&self, dir: &Path) -> bool {
        text(&dir.join(DIGESTS)).as_ref() == Some(&self.0)
    }
}

/// A file's text without the space around it, when there is any.
fn text(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// After an install and before its boot files, `tree` the method's installed tree, its root on the runtime's
/// [`runtime::TARGET`]: the platform's bundle in the root's /var when the image's kernel is not one the machine runs;
/// from `stored` when given, an image store's layout of it, checked (`kernel` of [`crate::store::Found`]), and nothing
/// of it read from the registry. A variant ([`Platform::kernel_variants`]) that cannot be had, and any with a store,
/// which has the platform's, follows once the system has started ([`DUE`]).
pub fn for_install_with(tree: &Path, stored: Option<&Layout>) -> Res {
    let read = |image: &str| Source::of(image, stored, platform_signer(image).as_ref()).native();
    let Some(image) = needed(tree, platform().kernel_bundle(), read)? else { return Ok(()) };
    let target = Path::new(runtime::DIR).join(runtime::TARGET.trim_start_matches('/'));
    let os = Os::of(&image_root(tree)?);
    let variant = variant::first(&os, &platform().kernel_variants()).filter(|_| self::image(None, None).is_none());
    let var = root_var(&target)?;
    put_new(&image, variant, stored, platform_signer(&image).as_ref(), &var)?;
    if let Err(e) = hook(&var) {
        log(&format!("what the machine wants beside the kernel: {e}; the install goes on without"));
    }
    Ok(())
}

/// The bundle `image`, or its `variant` for the installed image, which `signer` signs too, in the /var `var` of a new root.
fn put_new(image: &str, variant: Option<String>, stored: Option<&Layout>, signer: Option<&Signer>, var: &Path) -> Res {
    let why = "the image's kernel is not one this machine runs: the kernel bundle";
    let of = |v: &String| signer.map(|s| Signer { image: v.clone(), identity: s.identity.clone() });
    if let Some(v) = variant.as_ref().filter(|_| stored.is_none()) {
        log(&format!("{why} {v}"));
        let signer = of(v);
        let source = Source::of(v, None, signer.as_ref());
        match source.held().and_then(|h| Ok(put_held(&source, h, &To::var(var), None)?)) {
            Ok(_) => return Ok(()),
            Err(Refused::Signature(e)) => warn(&format!("the kernel bundle's signature is refused: {e}")),
            Err(Refused::Other(e)) => log(&format!("not taken: {e}")),
        }
    }
    log(&format!("{why} {image}"));
    put(&Source::of(image, stored, signer), var, None)
        .map_err(|e| format!("the kernel bundle, which the image needs: {e}"))?;
    variant.map_or(Ok(()), |v| {
        log(&format!("{v} follows once the system has started"));
        follow(&var.join(DIR), &v, of(&v).as_ref(), None)?;
        let due = var.join(DUE);
        File::create(&due).map_err(|e| at(&due, e))?;
        label(&due, VAR_LIB_LABEL).map(drop)
    })
}

/// The next update of the bundle in `dir` is from the artifact `image`, which `signer` signs. `time`: when it signed
/// these files there; without one, any time of that artifact's is new enough.
fn follow(dir: &Path, image: &str, signer: Option<&Signer>, time: Option<i64>) -> Res {
    let write = |name: &str, line: String| fs::write(dir.join(name), line).map_err(|e| at(&dir.join(name), e));
    // First: the time is the artifact's before.
    match fs::remove_file(dir.join(SIGNED)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(at(&dir.join(SIGNED), e)),
        _ => {}
    }
    if let Some(s) = signer {
        write(SIGNER, format!("{s}\n"))?;
        label(&dir.join(SIGNER), VAR_LIB_LABEL)?;
    }
    write(IMAGE, format!("{image}\n"))?;
    if let Some(t) = time {
        write(SIGNED, format!("{t}\n"))?;
        label(&dir.join(SIGNED), VAR_LIB_LABEL)?;
    }
    Ok(())
}

/// The [`HOOK`] of the bundle in `var`, of the root an install made on [`runtime::TARGET`], when it has one.
fn hook(var: &Path) -> Res {
    let hook = var.join(DIR).join(HOOK);
    if !hook.is_file() {
        return Ok(());
    }
    step("Adding what the machine wants");
    let root = Path::new(runtime::DIR);
    let inside = Path::new("/").join(hook.strip_prefix(root).map_err(|e| e.to_string())?);
    runtime::inside(root, &inside.to_string_lossy(), &["install", runtime::TARGET], &[])
}

/// The psboot.efi of the bundle an install put in the new root's /var, when it has one.
pub(crate) fn installed_efi() -> Option<PathBuf> {
    let target = Path::new(runtime::DIR).join(runtime::TARGET.trim_start_matches('/'));
    Some(root_var(&target).ok()?.join(DIR).join(EFI[0])).filter(|p| p.is_file())
}

/// The kernel configurations of the image in `tree`.
fn tree_configs(tree: &Path) -> Res<Vec<String>> {
    Ok(Os::of(&image_root(tree)?).configs)
}

/// The bundle the image in `tree` needs, if any ([`needs`]).
fn needed(tree: &Path, platform: Option<Bundle>, read: impl FnOnce(&str) -> Res<String>) -> Res<Option<String>> {
    needs(|| tree_configs(tree), platform, read)
}

/// The bundle the image a store's layout `dir` holds needs, if any, by the kernel configurations in its layers
/// ([`needs`], `platform` and `read` as there): known before it is installed. Layers that cannot be read say nothing
/// of its kernel: the method, which reads them too, stops on them.
pub(crate) fn needed_by_layers(
    dir: &Path,
    image: &Image,
    platform: Option<Bundle>,
    read: impl FnOnce(&str) -> Res<String>,
) -> Res<Option<String>> {
    let configs = || {
        Ok(crate::live::kernel_configs(dir, image).unwrap_or_else(|e| {
            log(&format!("{e}: the image's kernel configuration is not known from its layers"));
            vec![]
        }))
    };
    needs(configs, platform, read)
}

/// The bundle an image whose kernel configurations `configs` gives needs, if any; they are read only when the
/// platform names a bundle. The symbols are the platform's when it gives them for the artifact [`image`] names, else
/// `read`'s from the artifact.
fn needs(
    configs: impl FnOnce() -> Res<Vec<String>>,
    platform: Option<Bundle>,
    read: impl FnOnce(&str) -> Res<String>,
) -> Res<Option<String>> {
    let Some(image) = image(None, platform.as_ref().map(|b| b.image.as_str())) else { return Ok(None) };
    // An image whose kernel says nothing of itself is booted as it is, by psboot too: no bundle is asked for.
    let configs = configs()?;
    if configs.is_empty() {
        log(
            "the image has no kernel configuration, which says whether this machine runs its kernel: taken as one it runs",
        );
        return Ok(None);
    }
    let symbols = match given(platform, &image) {
        Some(s) => s,
        None => words(&read(&image)?),
    };
    if symbols.is_empty() {
        return Err(format!("{image} has no native"));
    }
    Ok((native_in(&configs, &symbols) == Some(false)).then_some(image))
}

/// The symbols `platform` gives for the artifact `image`, if any.
pub(crate) fn given(platform: Option<Bundle>, image: &str) -> Option<Vec<String>> {
    platform.filter(|b| b.image == image).and_then(|b| b.native).map(|n| words(&n)).filter(|s| !s.is_empty())
}

/// The artifact's `native` file.
pub(crate) fn registry_native(image: &str) -> Res<String> {
    Source::of(image, None, platform_signer(image).as_ref()).native()
}

/// Whether an install could take the artifact `image`, before it writes anything: it is there, whole, and its signer's.
pub(crate) fn look_up(image: &str, stored: Option<&Layout>) -> Res {
    Ok(Source::of(image, stored, platform_signer(image).as_ref()).held().map(drop)?)
}

fn at(p: &Path, e: std::io::Error) -> String {
    format!("{}: {e}", p.display())
}

/// Where a bundle goes: a /var's, or psboot's own directory, which has the files psboot reads alone.
struct To {
    dir: PathBuf,
    new: PathBuf,
    previous: PathBuf,
    psboot: bool,
}

impl To {
    fn var(var: &Path) -> To {
        To { dir: var.join(DIR), new: var.join(NEW), previous: var.join(PREVIOUS), psboot: false }
    }

    fn psboot(dir: &Path) -> To {
        let named = |n: &str| dir.join(Path::new(n).file_name().unwrap_or_default());
        To { dir: named(DIR), new: named(NEW), previous: named(PREVIOUS), psboot: true }
    }

    fn takes(&self, name: &str) -> bool {
        !self.psboot || FILES.contains(&name) || [ESP, FORMAT].contains(&name)
    }
}

/// source's files into var's bundle, unless it has them already: written beside it, then swapped in whole. The bundle
/// there is kept as the previous one when it is the `running` one. Whether the files were new.
fn put(source: &Source, var: &Path, running: Option<&Running>) -> Res<bool> {
    put_held(source, source.held()?, &To::var(var), running)
}

fn put_held(source: &Source, held: Held, to: &To, running: Option<&Running>) -> Res<bool> {
    let image = source.image;
    let To { dir, new, previous, .. } = to;
    let from = source.stored.map_or_else(|| image.to_string(), |l| l.to_string());
    let names: Vec<&str> = held.files.iter().map(|(n, _)| n.as_str()).filter(|n| to.takes(n)).collect();
    // Two artifacts of one run are signed one after the other: the time counts for the same one alone.
    let same = text(&dir.join(IMAGE)).as_deref() == Some(image);
    // Every file: one an updater before this one did not know, it left out.
    if fs::read_to_string(dir.join(DIGESTS)).is_ok_and(|d| d.trim() == held.digests)
        && names.iter().all(|f| dir.join(f).is_file())
    {
        log(&format!("{}: the kernel bundle from {from} is current", dir.display()));
        // The same files under another tag, or signed since: updates come from that one now.
        if !same || (held.time.is_some() && !dir.join(SIGNED).is_file()) {
            follow(dir, image, source.signer.filter(|_| !to.psboot), held.time)?;
        }
        return Ok(false);
    }
    let before = text(&dir.join(SIGNED)).filter(|_| same).and_then(|t| t.parse::<i64>().ok());
    if let Some((new, _)) = held.time.zip(before).filter(|(new, old)| new < old) {
        return Err(format!(
            "{image} was signed before the bundle in {} was ({new} is older): not taken",
            dir.display()
        ));
    }
    if let Some((_, format)) = source.files(&held, &[FORMAT])?.first()
        && let format = String::from_utf8_lossy(format)
        && !readable(Some(&format))
    {
        return Err(format!("{image} is a bundle of format {}, newer than this program: not taken", format.trim()));
    }
    let files = source.files(&held, &names)?;
    if let Some(r) = running {
        let kernel = files.iter().find(|(n, _)| n == KERNEL).map(|(_, d)| d.as_slice()).unwrap_or_default();
        keep(dir, previous, new, r, kernel)?;
    }
    write(source, &held, &files, to).map_err(|e| {
        // An ESP is small.
        let _ = fs::remove_dir_all(new);
        let size: usize = files.iter().map(|(_, d)| d.len()).sum();
        format!("{e}; the bundle takes {} MiB, beside the one there until it is whole", size.div_ceil(1 << 20))
    })?;
    let release = files.iter().find(|(n, _)| n == RELEASE).map(|(_, d)| String::from_utf8_lossy(d).trim().to_string());
    let by = source.signer.map_or_else(|| "its signature not checked".into(), |s| format!("signed by {}", s.identity));
    log(&format!("{}: the kernel {} from {from}, {by}", dir.display(), release.unwrap_or_default()));
    Ok(true)
}

/// `dir`, with the two directories above it. An image can come without a /var/lib: made here, where SELinux labels
/// nothing, its services could not write in it.
fn made(dir: &Path) -> Res {
    for d in [dir.parent().and_then(Path::parent), dir.parent(), Some(dir)].into_iter().flatten() {
        if !d.is_dir() {
            fs::create_dir_all(d).map_err(|e| at(d, e))?;
            label(d, VAR_LIB_LABEL)?;
        }
    }
    Ok(())
}

/// [`LOCK`] in the directory `dir` of the bundles locked (flock) until the returned file is dropped, once no other run
/// has it, for up to `secs` seconds. Root's alone: whoever can open a file can lock it.
fn locked(dir: &Path, secs: u32) -> Res<File> {
    made(dir)?;
    let lock = dir.join(LOCK);
    let mut open = File::options();
    open.read(true).write(true).create(true).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW);
    let f = open.open(&lock).map_err(|e| at(&lock, e))?;
    label(&lock, VAR_LIB_LABEL)?;
    match f.try_lock() {
        Ok(()) => return Ok(f),
        Err(TryLockError::WouldBlock) => log("another update of the kernel bundle is running: waiting for it"),
        Err(TryLockError::Error(e)) => return Err(at(&lock, e)),
    }
    match wait_for(secs, || f.try_lock().is_ok()) {
        true => Ok(f),
        false => Err(format!("another update of the kernel bundle still runs after {secs} s: not changing it")),
    }
}

/// The `files` of `held` and what an update asks of them, in place of the bundle there in one step.
fn write(source: &Source, held: &Held, files: &[(String, Vec<u8>)], to: &To) -> Res {
    let To { dir, new, .. } = to;
    let _ = fs::remove_dir_all(new);
    made(new)?;
    let (digests, named) = (format!("{}\n", held.digests), format!("{}\n", source.image));
    let time = held.time.map(|t| format!("{t}\n"));
    let signer = source.signer.filter(|_| !to.psboot).map(|s| format!("{s}\n"));
    let own = [(DIGESTS, digests.as_bytes()), (IMAGE, named.as_bytes())].into_iter();
    let own = own.chain(time.as_ref().map(|t| (SIGNED, t.as_bytes())));
    let own = own.chain(signer.as_ref().map(|s| (SIGNER, s.as_bytes())));
    for (name, data) in files.iter().map(|(n, d)| (n.as_str(), d.as_slice())).chain(own) {
        let p = new.join(name);
        File::create(&p).and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all())).map_err(|e| at(&p, e))?;
        label(&p, VAR_LIB_LABEL)?;
        if name == HOOK {
            fs::set_permissions(&p, Permissions::from_mode(0o755)).map_err(|e| at(&p, e))?;
        }
    }
    place(new, dir)
}

/// The bundle in `dir` as the one in `previous` too, by hard links made in `new`, when the system runs on it: an update
/// then leaves one that is known to start. What is in `previous` stays when the system runs on that, or on neither, or
/// has not come up whole on the one in `dir` yet ([`TRIES`]); and when the update has the same `kernel` as that one, and
/// `previous` another: a fault of the kernel may show late.
fn keep(dir: &Path, previous: &Path, new: &Path, running: &Running, kernel: &[u8]) -> Res {
    let tried = text(&dir.join(TRIES)).is_some_and(|t| t != GOOD);
    if running.is(previous) || !running.is(dir) || (tried && previous.is_dir()) {
        return Ok(());
    }
    let has = |dir: &Path| fs::read(dir.join(KERNEL)).ok();
    if has(dir).as_deref() == Some(kernel) && has(previous).is_some_and(|k| k != kernel) {
        return Ok(());
    }
    let _ = fs::remove_dir_all(new);
    fs::create_dir_all(new).map_err(|e| at(new, e))?;
    for f in fs::read_dir(dir).map_err(|e| at(dir, e))? {
        let f = f.map_err(|e| at(dir, e))?;
        if !f.path().is_file() {
            continue;
        }
        fs::hard_link(f.path(), new.join(f.file_name())).map_err(|e| at(&f.path(), e))?;
    }
    place(new, previous)?;
    log(&format!("{}: the kernel this system runs, kept", previous.display()));
    Ok(())
}

/// The directory `new`, its files on the disk, in place of `dir` in one step.
fn place(new: &Path, dir: &Path) -> Res {
    let sync = |p: &Path| File::open(p).and_then(|d| d.sync_all()).map_err(|e| at(p, e));
    sync(new)?;
    if dir.is_dir() {
        exchange(new, dir).map_err(|e| at(dir, e))?;
        fs::remove_dir_all(new).map_err(|e| at(new, e))?;
    } else {
        fs::rename(new, dir).map_err(|e| at(dir, e))?;
    }
    sync(dir.parent().unwrap_or(dir))
}

/// Swaps two directories in one step (renameat2 RENAME_EXCHANGE): psboot finds the old bundle or the new one.
fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other);
    let (a, b) = (c(a)?, c(b)?);
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_artifact_named() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-image-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        assert_eq!(image(Some(&t), Some("ghcr.io/a/b:latest")).as_deref(), Some("ghcr.io/a/b:latest"));
        assert_eq!(image(Some(&t), None), None);
        fs::create_dir_all(t.join(DIR)).unwrap();
        fs::write(t.join(DIR).join(IMAGE), "ghcr.io/a/kept:latest\n").unwrap();
        assert_eq!(image(Some(&t), Some("ghcr.io/a/b:latest")).as_deref(), Some("ghcr.io/a/kept:latest"));
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn the_variant_for_a_system() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-fitting-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let (tree, var) = (t.join("tree"), t.join("var"));
        let release = |v: &str| fs::write(tree.join("etc/os-release"), format!("ID=debian\nVERSION_ID=\"{v}\"\n"));
        let variants = ["13", "14"].map(|v| (format!("debian:{v}"), format!("ghcr.io/a/b:latest-debian-{v}")));
        fs::create_dir_all(tree.join("etc")).unwrap();
        fs::create_dir_all(var.join(DIR)).unwrap();
        release("13").unwrap();
        let of = || fitting(&tree, &var, &variants);
        assert_eq!(of().as_deref(), Some("ghcr.io/a/b:latest-debian-13"));
        assert_eq!(fitting(&tree, &var, &[]), None);
        fs::write(var.join(DIR).join(IMAGE), "ghcr.io/a/b:latest-debian-13\n").unwrap();
        assert_eq!(of(), None);
        release("14").unwrap();
        assert_eq!(of().as_deref(), Some("ghcr.io/a/b:latest-debian-14"));
        fs::write(var.join(DIR).join(IMAGE), "ghcr.io/a/b:beta-debian-13\n").unwrap();
        assert_eq!(of().as_deref(), Some("ghcr.io/a/b:beta-debian-14"));
        fs::write(var.join(DIR).join(IMAGE), "ghcr.io/a/b:latest\n").unwrap();
        assert_eq!(of(), None, "one that is no distribution's stays");
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn the_platforms_symbols_need_no_registry() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-needed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(t.join("usr/lib/modules/6.1/")).unwrap();
        fs::write(t.join("usr/lib/modules/6.1/config"), "CONFIG_X86_PS5=y\n").unwrap();
        let bundle = |native: Option<&str>| {
            Some(Bundle { image: "ghcr.io/a/platform:latest".into(), native: native.map(String::from) })
        };
        let offline = |i: &str| -> Res<String> { panic!("{i}: the registry read") };
        assert_eq!(needed(&t, bundle(Some("CONFIG_X86_PS5")), offline), Ok(None));
        let wanted = Ok(Some("ghcr.io/a/platform:latest".to_string()));
        assert_eq!(needed(&t, bundle(Some("CONFIG_DRM_ASAHI")), offline), wanted);
        // Without them, the artifact's.
        assert_eq!(needed(&t, bundle(None), |_| Ok("CONFIG_X86_PS5\n".into())), Ok(None));
        assert_eq!(needed(&t, bundle(Some(" ")), |_| Err("offline".into())), Err("offline".into()));
        fs::remove_dir_all(&t).unwrap();
    }

    /// A kernel bundle's layout as `store` keeps one, in the store at `top` (psboot/images/kernel-<12 hex>), its
    /// index.json naming it `reference`: a layer a file by its title. Its directory and manifest digest.
    pub(crate) fn bundle_layout(top: &Path, reference: &str, files: &[(&str, &[u8])]) -> (PathBuf, String) {
        use psboot_images::oci;
        let blob = |b: &[u8]| (oci::digest(b), b.len());
        let (config, cs) = blob(b"{}");
        let layers: Vec<String> = files
            .iter()
            .map(|(title, data)| {
                let (d, n) = blob(data);
                format!(
                    r#"{{"mediaType":"application/octet-stream","digest":"{d}","size":{n},"annotations":{{"org.opencontainers.image.title":"{title}"}}}}"#
                )
            })
            .collect();
        let manifest = format!(
            r#"{{"schemaVersion":2,"mediaType":"{}","config":{{"mediaType":"application/vnd.oci.empty.v1+json","digest":"{config}","size":{cs}}},"layers":[{}]}}"#,
            oci::MANIFEST,
            layers.join(",")
        );
        let digest = oci::digest(manifest.as_bytes());
        let plan = psboot_images::store::Plan::new(manifest.as_bytes(), &digest).unwrap().named(reference, None);
        let dir = top.join(psboot_images::store::DIR).join(format!("kernel-{}", &digest[7..19]));
        fs::create_dir_all(dir.join("blobs/sha256")).unwrap();
        for b in files.iter().map(|(_, d)| *d).chain([&b"{}"[..], manifest.as_bytes()]) {
            fs::write(dir.join(oci::blob_path(&oci::digest(b)).unwrap()), b).unwrap();
        }
        fs::write(dir.join("oci-layout"), psboot_images::store::LAYOUT_VERSION).unwrap();
        fs::write(dir.join("index.json"), &plan.index_json).unwrap();
        (dir, digest)
    }

    /// The bundle from an image store's layout: the files, digests and image a registry fetch of that manifest
    /// writes, and its native symbols, none of it read from the registry (its host does not resolve).
    #[test]
    fn a_bundle_from_a_store() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-stored-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        const B: &str = "registry.invalid/o/platform:latest";
        let files: [(&str, &[u8]); 9] = [
            ("vmlinuz", b"kernel"),
            ("bundle.img", b"modules"),
            ("cmdline", b"quiet\n"),
            ("release", b"6.12.0-ps5\n"),
            ("native", b"CONFIG_X86_PS5\n"),
            ("format", b"1\n"),
            ("other", b"of a later psboot"),
            (HOOK, b"#!/bin/sh\n"),
            ("tries", b"good\n"),
        ];
        let (dir, digest) = bundle_layout(&t, B, &files);
        let l = Layout::standin(&t, &dir, &digest);
        let var = t.join("var");
        let source = Source::of(B, Some(&l), None);
        assert_eq!(put(&source, &var, None), Ok(true));
        let kept = var.join(DIR);
        for (name, data) in &files[..8] {
            assert_eq!(fs::read(kept.join(name)).unwrap(), *data, "{name}");
        }
        assert_eq!(fs::metadata(kept.join(HOOK)).unwrap().permissions().mode() & 0o777, 0o755);
        let labelled = |p: &Path| {
            let p = CString::new(p.as_os_str().as_bytes()).unwrap();
            let mut v = [0u8; 64];
            let n = unsafe { libc::getxattr(p.as_ptr(), c"security.selinux".as_ptr(), v.as_mut_ptr().cast(), v.len()) };
            usize::try_from(n).ok().map(|n| String::from_utf8_lossy(&v[..n]).trim_end_matches('\0').to_string())
        };
        // Where root, on a file system that keeps labels, is who runs this.
        for p in [var.join("lib"), kept.clone(), kept.join(DIGESTS)] {
            assert!(labelled(&p).is_none_or(|l| l == VAR_LIB_LABEL), "{}", p.display());
        }
        assert!(!kept.join(TRIES).exists() && !kept.join("esp").exists());
        let layers: Vec<String> = l.image.layers.iter().map(|d| d.digest.clone()).collect();
        assert_eq!(fs::read_to_string(kept.join(DIGESTS)).unwrap(), format!("{}\n", layers.join(" ")));
        assert_eq!(fs::read_to_string(kept.join(IMAGE)).unwrap(), format!("{B}\n"));
        assert_eq!(image(Some(&var), None).as_deref(), Some(B));
        assert_eq!(put(&source, &var, None), Ok(false));
        // In psboot's own directory, what psboot reads alone.
        let own = t.join("psboot");
        for new in [true, false] {
            assert_eq!(put_held(&source, source.held().unwrap(), &To::psboot(&own), None), Ok(new));
        }
        let mut there: Vec<_> = fs::read_dir(own.join("kernel")).unwrap().map(|f| f.unwrap().file_name()).collect();
        there.sort();
        assert_eq!(there, ["bundle.img", "cmdline", DIGESTS, "format", IMAGE, "native", "release", "vmlinuz"]);
        fs::remove_file(kept.join("other")).unwrap();
        assert_eq!(put(&source, &var, None), Ok(true), "left out by an updater that did not know it");
        // Not one of a later format, two files of one name, or one of them missing; what is there stays.
        let take = |n: &str, more: &[(&str, &[u8])], without: usize| {
            let mut files = files[..5].to_vec();
            files.extend(more);
            files.truncate(files.len() - without);
            let (dir, digest) = bundle_layout(&t.join(n), B, &files);
            put(&Source::of(B, Some(&Layout::standin(&t.join(n), &dir, &digest)), None), &var, None)
        };
        assert!(take("later", &[("format", b"2\n")], 0).unwrap_err().contains("a bundle of format 2, newer than"));
        assert_eq!(take("twice", &[("x", b"1"), ("x", b"2")], 0), Err(format!("{B}: two files named x")));
        assert_eq!(take("less", &[], 1), Err(format!("{B} has no native")));
        assert!(kept.join("other").is_file() && !var.join(NEW).exists());
        // Its native symbols, for a platform that gives none.
        fs::create_dir_all(t.join("tree/usr/lib/modules/6.1")).unwrap();
        fs::write(t.join("tree/usr/lib/modules/6.1/config"), "CONFIG_X86_PS5=y\n").unwrap();
        let bundle = Some(Bundle { image: B.into(), native: None });
        let stored = |_: &str| source.native();
        assert_eq!(needed(&t.join("tree"), bundle.clone(), stored), Ok(None));
        fs::write(t.join("tree/usr/lib/modules/6.1/config"), "CONFIG_DRM_ASAHI=y\n").unwrap();
        assert_eq!(needed(&t.join("tree"), bundle, stored), Ok(Some(B.into())));
        fs::remove_dir_all(&t).unwrap();
    }

    /// From a stored image's layers: the bundle asked for only when the platform names one and the image's kernel
    /// is not one the machine runs; layers that cannot be read ask for none. The configuration a hard link, as
    /// every file of an image made from an ostree commit is, says the same.
    #[test]
    fn needed_by_a_stored_images_layers() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-layers-{}", std::process::id()));
        let offline = |i: &str| -> Res<String> { panic!("{i}: the registry read") };
        let bundle =
            || Some(Bundle { image: "ghcr.io/a/platform:latest".into(), native: Some("CONFIG_X86_PS5".into()) });
        let wanted = Some("ghcr.io/a/platform:latest".to_string());
        for (config, linked, need) in [
            (Some("CONFIG_X86_PS5=y"), false, None),
            (Some("CONFIG_X86_PS5=n"), false, wanted.clone()),
            (Some("CONFIG_X86_PS5=y"), true, None),
            (Some("CONFIG_X86_PS5=n"), true, wanted.clone()),
            (None, false, None),
        ] {
            let _ = fs::remove_dir_all(&t);
            fs::create_dir_all(&t).unwrap();
            let digest = crate::live::tests::layout_of(&t, config, linked);
            let dir = t.join("layout");
            let image = st::check(&dir, &digest).unwrap();
            assert_eq!(needed_by_layers(&dir, &image, bundle(), offline), Ok(need), "{config:?} {linked}");
            // No bundle named, or layers that cannot be read: none asked for.
            let gone = Image { layers: vec![psboot_images::oci::Descriptor::default()], ..image };
            assert_eq!(needed_by_layers(&dir, &gone, None, offline), Ok(None));
            assert_eq!(needed_by_layers(&dir, &gone, bundle(), offline), Ok(None));
        }
        fs::remove_dir_all(&t).unwrap();
    }

    /// A signer's artifact: its files as signed, and none signed earlier than what is there; without a signature
    /// refused. The same files signed again are the bundle there is. Another artifact is not checked.
    #[test]
    fn a_signed_bundle() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-signed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        const B: &str = "registry.invalid/o/platform:latest";
        let signer = Signer { image: B.into(), identity: "a workflow".into() };
        let var = t.join("var");
        let kernel = || fs::read_to_string(var.join(DIR).join("vmlinuz")).ok();
        let take = |n: &str, listed: &str, signature: Option<&str>, time: i64| {
            let files = |k: &str| {
                let k = k.to_string().into_bytes();
                [("vmlinuz", k), ("bundle.img", b"m".to_vec()), ("cmdline", vec![]), ("release", b"6".to_vec())]
                    .into_iter()
                    .chain([("native", b"X".to_vec())])
                    .collect::<Vec<_>>()
            };
            let line = |(f, d): &(&str, Vec<u8>)| format!("{}  {f}\n", &psboot_images::oci::digest(d)[7..]);
            let sums = files(listed).iter().map(line).collect::<String>();
            let sums = format!("{}{B}\n{sums}", crate::signature::HEADER);
            let mut files = files(n);
            files.push((SUMS, sums.clone().into_bytes()));
            files.extend(signature.map(|s| (SIGNATURE, s.as_bytes().to_vec())));
            let files: Vec<(&str, &[u8])> = files.iter().map(|(f, d)| (*f, d.as_slice())).collect();
            let store = t.join(format!("{n}-{listed}-{}", signature.unwrap_or("none")));
            let (dir, digest) = bundle_layout(&store, B, &files);
            let l = Layout::standin(&store, &dir, &digest);
            let source = Source::of(B, Some(&l), Some(&signer));
            // The signature itself: signature.rs's tests.
            let held = source.held_with(|| {
                source.signed().or_else(|e| match signature {
                    Some("bad") | None => Err(e),
                    Some(_) => Ok(Some(signer.listed(sums.as_bytes(), time)?)),
                })
            });
            put_held(&source, held?, &To::var(&var), None)
        };
        let of_var = || text(&var.join(DIR).join(SIGNER)).and_then(|s| Signer::read(&s));
        let e = take("k1", "k1", None, 0).unwrap_err();
        assert_eq!(e, format!("{B} is not signed: it has no {SIGNATURE}"));
        let e = take("k1", "k1", Some("bad"), 0).unwrap_err();
        assert!(e.starts_with(&format!("{B}: the signature is not a workflow's: ")), "{e}");
        assert_eq!(take("k1", "k0", Some("s"), 5), Err(format!("{B}: vmlinuz is not the file that was signed")));
        assert_eq!(kernel(), None);
        assert_eq!(take("k1", "k1", Some("s"), 5), Ok(true));
        assert_eq!(fs::read_to_string(var.join(DIR).join(SIGNED)).unwrap(), "5\n");
        assert_eq!(of_var().as_ref(), Some(&signer));
        assert_eq!(take("k1", "k1", Some("s2"), 6), Ok(false), "signed again");
        // The same files under another tag, whose list differs by its name alone.
        assert_eq!(text(&var.join(DIR).join(DIGESTS)).unwrap().split(' ').count(), 5);
        fs::write(var.join(DIR).join(IMAGE), "registry.invalid/o/platform:pr-1\n").unwrap();
        assert_eq!(take("k1", "k1", Some("s"), 5), Ok(false));
        assert_eq!(image(Some(&var), None).as_deref(), Some(B));
        assert_eq!(text(&var.join(DIR).join(SIGNED)).as_deref(), Some("5"));
        assert!(take("k0", "k0", Some("s"), 4).unwrap_err().contains("was signed before"));
        assert_eq!(kernel().as_deref(), Some("k1"));
        assert_eq!(take("k2", "k2", Some("s"), 7), Ok(true));
        assert_eq!(kernel().as_deref(), Some("k2"));
        // From another artifact, one signed earlier too.
        fs::write(var.join(DIR).join(IMAGE), "registry.invalid/o/platform:pr-1\n").unwrap();
        assert_eq!(take("k3", "k3", Some("s"), 6), Ok(true));
        assert!(take("k0", "k0", Some("s"), 4).unwrap_err().contains("was signed before"));
        let ogc = Signer { image: "registry.invalid/o/platform:latest-ogc".into(), ..signer.clone() };
        follow(&var.join(DIR), &ogc.image, Some(&ogc), None).unwrap();
        assert_eq!(of_var(), Some(ogc));
        assert_eq!(image(Some(&var), None).as_deref(), Some("registry.invalid/o/platform:latest-ogc"));
        assert!(!var.join(DIR).join(SIGNED).exists());
        for other in ["registry.invalid/o/platform:pr-1", "registry.invalid/o/x:latest"] {
            assert!(Source::of(other, None, Some(&signer)).signer.is_none());
        }
        fs::remove_dir_all(&t).unwrap();
    }

    /// /var follows a variant, and the only signer at hand is the default's: one that is not signed, or by another, is
    /// refused, and one that is the signer's is taken.
    #[test]
    fn a_variant_has_the_defaults_signer() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-variant-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        const B: &str = "registry.invalid/o/platform:latest";
        const V: &str = "registry.invalid/o/platform:latest-ogc";
        let (var, w) = (t.join("var"), "a workflow".to_string());
        fs::create_dir_all(var.join(DIR)).unwrap();
        fs::write(var.join(DIR).join(IMAGE), format!("{V}\n")).unwrap();
        let named = image(Some(&var), Some(B)).unwrap();
        let variants = [("CONFIG_OGC".to_string(), V.to_string())];
        let runs = [Signer { image: B.into(), identity: w.clone() }];
        let of = |identity: Option<&str>, others: &[Signer]| {
            signer_of(&named, Some(B), &variants, identity.map(String::from), others)
        };
        let signer = Signer { image: V.into(), identity: w.clone() };
        assert_eq!(of(Some(&w), &[]).as_ref(), Some(&signer), "the platform's");
        assert_eq!(of(None, &runs).as_ref(), Some(&signer), "the running bundle's");

        let files: [(&str, &[u8]); 5] =
            [("vmlinuz", b"k"), ("bundle.img", b"m"), ("cmdline", b""), ("release", b"6"), ("native", b"X")];
        let line = |(f, d): &(&str, &[u8])| format!("{}  {f}\n", &oci::digest(d)[7..]);
        let sums = format!("{}{V}\n{}", crate::signature::HEADER, files.iter().map(line).collect::<String>());
        let layout = |n: &str, more: &[(&str, &[u8])]| {
            let (dir, digest) = bundle_layout(&t.join(n), V, &[&files[..], more].concat());
            Layout::standin(&t.join(n), &dir, &digest)
        };
        let (plain, bad) = (layout("plain", &[]), [(SUMS, sums.as_bytes()), (SIGNATURE, b"{}")]);
        let e = Source::of(&named, Some(&plain), Some(&signer)).held().map(drop).unwrap_err();
        assert_eq!(e, Refused::Signature(format!("{V} is not signed: it has no {SUMS}")));
        let l = layout("signed", &bad);
        let source = Source::of(&named, Some(&l), Some(&signer));
        assert!(matches!(source.held().map(drop), Err(Refused::Signature(_))));
        // The signature itself: signature.rs's tests.
        let held = source.held_with(|| Ok(Some(signer.listed(sums.as_bytes(), 5)?))).unwrap();
        assert_eq!(put_held(&source, held, &To::var(&var), None), Ok(true));
        assert_eq!(text(&var.join(DIR).join(KERNEL)).as_deref(), Some("k"));

        // One that root named has only a signer of its own; without the platform's list, the one kept beside it.
        let other = "registry.invalid/o/platform:pr-1";
        assert_eq!(signer_of(other, Some(B), &variants, Some(w.clone()), &runs), None);
        assert_eq!(signer_of("registry.invalid/o/x:latest", None, &[], None, &runs), None);
        assert_eq!(signer_of(V, None, &[], None, &runs), Some(signer));
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn a_channel_has_the_signer_of_the_others() {
        const L: &str = "r.invalid:5000/o/platform:latest";
        const E: &str = "r.invalid:5000/o/platform-el10:latest";
        assert_eq!(in_channel(L, "beta").as_deref(), Ok("r.invalid:5000/o/platform:beta"));
        assert_eq!(in_channel(&format!("{L}-ogc"), "pre").as_deref(), Ok("r.invalid:5000/o/platform:pre-ogc"));
        assert_eq!(in_channel(L, "rc"), Err("no channel rc: latest, beta, pre".into()));
        for none in ["r.invalid:5000/o/platform", "r/p:pr-1", "r/p:prerelease", "r/p@sha256:0a"] {
            assert_eq!(in_channel(none, "beta"), Err(format!("{none} is in no channel")));
        }
        let w = "a workflow".to_string();
        let signs = |image: &str| Some(Signer { image: image.into(), identity: w.clone() });
        let variants = [("CONFIG_EL".to_string(), E.to_string())];
        for to in ["r.invalid:5000/o/platform:beta", "r.invalid:5000/o/platform-el10:pre"] {
            assert_eq!(signer_of(to, Some(L), &variants, Some(w.clone()), &[]), signs(to), "an install");
        }
        let beta = in_channel(E, "beta").unwrap();
        assert_eq!(signer_of(&beta, None, &[], None, &[signs(E).unwrap()]), signs(&beta), "a system on the EL's");
        assert_eq!(signer_of(&beta, None, &[], None, &[signs(L).unwrap()]), None);
    }

    #[test]
    fn a_file_the_list_does_not_have() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-listed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(&t).unwrap();
        let signer = Signer { image: "r.invalid/o/b:x".into(), identity: "a workflow".into() };
        let mut sums = format!("{}{}\n", crate::signature::HEADER, signer.image);
        for f in FILES {
            fs::write(t.join(f), f).unwrap();
            sums += &format!("{}  {f}\n", &oci::digest(f.as_bytes())[7..]);
        }
        fs::write(t.join(SUMS), &sums).unwrap();
        let signed = signer.listed(sums.as_bytes(), 1).unwrap();
        assert_eq!(all_signed(&t, &signed), Ok(()));
        fs::write(t.join("late"), "x").unwrap();
        assert_eq!(all_signed(&t, &signed), Err("late is not signed".into()));
        fs::remove_dir_all(&t).unwrap();
    }

    /// Of the bundles there were, the one the system runs on outlives any number of updates; one that never started
    /// is not kept.
    #[test]
    fn the_running_bundle_is_kept() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let var = t.join("var");
        let update = |n: &str, running: Option<&Running>| {
            let release = format!("{}\n", &n[..1]);
            let files = [("vmlinuz", n), ("bundle.img", "m"), ("cmdline", ""), ("release", &release), ("native", "X")];
            let files = files.map(|(name, data)| (name, data.as_bytes()));
            let b = format!("registry.invalid/o/{n}:latest");
            let (dir, digest) = bundle_layout(&t.join(n), &b, &files);
            let l = Layout::standin(&t.join(n), &dir, &digest);
            put(&Source::of(&b, Some(&l), None), &var, running).unwrap();
        };
        let kernel = |dir: &str| fs::read_to_string(var.join(dir).join("vmlinuz")).ok();
        let both = || (kernel(DIR), kernel(PREVIOUS));
        let are = |a: &str, b: &str| (Some(a.to_string()), Some(b.to_string()));
        let on = |dir: &str| Running(text(&var.join(dir).join(DIGESTS)).unwrap());
        update("1", None);
        update("2", None);
        assert_eq!(both(), (Some("2".into()), None), "neither is known to start");
        let two = on(DIR);
        // Not the bundle's: it does not stop an update.
        fs::create_dir(var.join(DIR).join("lost+found")).unwrap();
        update("3", Some(&two));
        assert_eq!(both(), are("3", "2"));
        update("4", Some(&two));
        assert_eq!(both(), are("4", "2"), "3 never started");
        update("4", Some(&two));
        assert_eq!(both(), are("4", "2"));
        update("5", Some(&on(DIR)));
        assert_eq!(both(), are("5", "4"));
        update("6", None);
        assert_eq!(both(), are("6", "4"), "an update from outside");
        let six = on(DIR);
        update("6a", Some(&six));
        assert_eq!(both(), are("6a", "6"));
        update("6b", Some(&six));
        assert_eq!(both(), are("6b", "6"));
        assert!(!var.join(NEW).exists());
        // On its first try, not marked good yet; then marked.
        fs::write(var.join(DIR).join(TRIES), "1\n").unwrap();
        update("7", Some(&on(DIR)));
        assert_eq!(both(), are("7", "6"));
        fs::write(var.join(DIR).join(TRIES), "good\n").unwrap();
        update("8", Some(&on(DIR)));
        assert_eq!(both(), are("8", "7"));
        assert!(!var.join(DIR).join(TRIES).exists(), "a new one is tried anew");
        // Another bundle of the kernel it runs.
        fs::write(var.join(DIR).join(KERNEL), "9").unwrap();
        update("9", Some(&on(DIR)));
        assert_eq!(both(), are("9", "7"));
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn a_directory_for_the_modules_of_each_bundle() {
        let t = std::env::temp_dir().join(format!("psboot-install-modules-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let modules = t.join("usr/lib/modules");
        module_dirs(&t, &[], &["7.1-ps5".into()]);
        assert!(!modules.exists(), "not a root of packages");
        fs::create_dir_all(modules.join("6.12-distro")).unwrap();
        for (dir, r) in [(DIR, "7.2-ps5\n"), (PREVIOUS, "7.1-ps5\n")] {
            fs::create_dir_all(t.join("var").join(dir)).unwrap();
            fs::write(t.join("var").join(dir).join("release"), r).unwrap();
        }
        let first = releases(&t.join("var"));
        module_dirs(&t, &[], &first);
        let there = || {
            let mut v: Vec<_> = fs::read_dir(&modules).unwrap().map(|e| e.unwrap().file_name()).collect();
            v.sort();
            v
        };
        assert_eq!(there(), ["6.12-distro", "7.1-ps5", "7.2-ps5"]);
        fs::write(t.join("var").join(PREVIOUS).join("release"), "../x\n").unwrap();
        module_dirs(&t, &first, &releases(&t.join("var")));
        assert_eq!(there(), ["6.12-distro", "7.2-ps5"]);
        // Alpine's.
        fs::rename(t.join("usr/lib"), t.join("lib")).unwrap();
        module_dirs(&t, &[], &["7.3-ps5".into()]);
        assert!(t.join("lib/modules/7.3-ps5").is_dir() && !modules.exists());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn one_run_at_a_time() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let first = locked(&t, 0).unwrap();
        assert_eq!(fs::metadata(t.join(LOCK)).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(locked(&t, 0).unwrap_err().contains("still runs"));
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = t.clone();
        let second = std::thread::spawn(move || tx.send(locked(&dir, 60).map(drop)).unwrap());
        assert!(rx.recv_timeout(std::time::Duration::from_millis(200)).is_err(), "it waits");
        drop(first);
        assert_eq!(rx.recv(), Ok(Ok(())));
        second.join().unwrap();
        fs::remove_file(t.join(LOCK)).unwrap();
        std::os::unix::fs::symlink("elsewhere", t.join(LOCK)).unwrap();
        assert!(locked(&t, 0).is_err() && !t.join("elsewhere").exists());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn a_mark_for_the_stub() {
        let t = std::env::temp_dir().join(format!("psboot-install-kernel-mark-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(&t).unwrap();
        assert_eq!((mark_in(&t), mark_in(&t)), (Ok(true), Ok(false)));
        assert_eq!(fs::read_dir(t.join(MARKER)).unwrap().count(), 0);
        fs::remove_dir_all(&t).unwrap();
        fs::write(&t, "").unwrap();
        assert!(mark_in(&t).is_err());
        fs::remove_file(&t).unwrap();
        let stub = Some("psboot-stub 0.2.0");
        assert!(by_the_stub(stub, Some("EDK II 1.00")) && by_the_stub(stub, None));
        assert!(!by_the_stub(stub, Some("Das U-Boot 8233.1")) && !by_the_stub(None, None));
        assert!(!by_the_stub(Some("systemd-boot 259"), None));
    }

    #[test]
    fn directories_swap() {
        let t = std::env::temp_dir().join(format!("psboot-install-exchange-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        for (d, f) in [("a", "old"), ("b", "new")] {
            fs::create_dir_all(t.join(d)).unwrap();
            fs::write(t.join(d).join(f), "").unwrap();
        }
        exchange(&t.join("a"), &t.join("b")).unwrap();
        assert!(t.join("a/new").is_file() && t.join("b/old").is_file());
        fs::remove_dir_all(&t).unwrap();
    }
}
