//! A kernel bundle (psboot's README, "Another kernel") in a root's /var: `psboot-install kernel`, which the OS's
//! timer runs on the bundle's kernel, and an install of an image whose kernel is not one the machine runs.
use crate::platform::{Bundle, platform};
use crate::root::image_root;
use crate::runtime;
use crate::store::Layout;
use crate::{Res, log};
use psboot_bootc_layout::root_var;
use psboot_core::kernel_bundle::configs;
use psboot_formats::kernel_bundle::{DIGESTS, DIR, EFI, FILES, GOOD, OPTIONAL, PREVIOUS, RUN, TRIES, native_in, words};
use psboot_images::oci::Image;
use psboot_registry::store as st;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Beside the bundle's files: the artifact they came from.
const IMAGE: &str = "image";
/// The artifact, in place of any other.
pub const ENV: &str = "PSBOOT_KERNEL_BUNDLE";

/// The artifact: [`ENV`], else the one the bundle in `var` came from, else `default` (the platform's).
pub fn image(var: Option<&Path>, default: Option<&str>) -> Option<String> {
    let env = std::env::var(ENV).ok();
    let kept = || fs::read_to_string(var?.join(DIR).join(IMAGE)).ok();
    let named = |i: Option<String>| i.map(|i| i.trim().to_string()).filter(|i| !i.is_empty());
    named(env).or_else(|| named(kept())).or_else(|| named(default.map(String::from)))
}

/// `kernel [ROOT]`: the bundle in the /var of ROOT (an install's root, mounted), else of this system, from the
/// artifact [`image`] names.
pub fn command(root: Option<&str>, default: Option<&str>) -> Res {
    let (var, running) = match root {
        Some(r) => (root_var(Path::new(r))?, None),
        None => (PathBuf::from("/var"), Running::here()),
    };
    let image = image(Some(&var), default).ok_or_else(|| format!("no kernel bundle named: {ENV}= names one"))?;
    put(&image, &var, None, running.as_ref()).map(drop)
}

/// The bundle this system runs on: its digests as psboot left them in [`RUN`]; a psboot that leaves none, or a bundle
/// without them, is known by its kernel's release.
struct Running {
    digests: Option<String>,
    release: String,
}

impl Running {
    fn here() -> Option<Running> {
        let run = Path::new(RUN);
        let digests = text(&run.join(DIGESTS));
        run.is_dir()
            .then(|| Running { digests, release: text(Path::new("/proc/sys/kernel/osrelease")).unwrap_or_default() })
    }

    /// Whether it is the bundle in `dir`.
    fn is(&self, dir: &Path) -> bool {
        match &self.digests {
            Some(d) => text(&dir.join(DIGESTS)).as_ref() == Some(d),
            None => text(&dir.join("release")).as_ref() == Some(&self.release),
        }
    }
}

/// A file's text without the space around it, when there is any.
fn text(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// After an install and before its boot files, `tree` the method's installed tree, its root on the runtime's
/// [`runtime::TARGET`]: the platform's bundle in the root's /var when the image's kernel is not one the machine runs;
/// from `stored` when given, an image store's layout of it, checked (`kernel` of [`crate::store::Found`]), and nothing
/// of it read from the registry.
pub fn for_install_with(tree: &Path, stored: Option<&Layout>) -> Res {
    let read = |image: &str| match stored {
        Some(l) => native_of(st::files(&l.dir, &l.digest, &["native"])?),
        None => registry_native(image),
    };
    let Some(image) = needed(tree, platform().kernel_bundle(), read)? else { return Ok(()) };
    let target = Path::new(runtime::DIR).join(runtime::TARGET.trim_start_matches('/'));
    log(&format!("the image's kernel is not one this machine runs: the kernel bundle {image}"));
    let var = root_var(&target)?;
    put(&image, &var, stored, None).map(drop).map_err(|e| format!("the kernel bundle, which the image needs: {e}"))
}

/// The psboot.efi of the bundle an install put in the new root's /var, when it has one.
pub(crate) fn installed_efi() -> Option<PathBuf> {
    let target = Path::new(runtime::DIR).join(runtime::TARGET.trim_start_matches('/'));
    Some(root_var(&target).ok()?.join(DIR).join(EFI[0])).filter(|p| p.is_file())
}

/// The bundle the image in `tree` needs, if any ([`needs`]).
fn needed(tree: &Path, platform: Option<Bundle>, read: impl FnOnce(&str) -> Res<String>) -> Res<Option<String>> {
    let configs = || Ok(configs(&image_root(tree)?, None).iter().filter_map(|c| fs::read_to_string(c).ok()).collect());
    needs(configs, platform, read)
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
    // An image whose kernel says nothing of itself is booted as it is: no bundle is asked for.
    let configs = configs()?;
    if configs.is_empty() {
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
    native_of(psboot_registry::files(image, &["native"])?)
}

fn native_of(files: Vec<(String, Vec<u8>)>) -> Res<String> {
    Ok(files.first().map(|(_, d)| String::from_utf8_lossy(d).into_owned()).unwrap_or_default())
}

fn at(p: &Path, e: std::io::Error) -> String {
    format!("{}: {e}", p.display())
}

/// image's files into var's bundle, unless it has them already: written beside it, then swapped in whole; from
/// `stored` when given (an image store's layout of image, checked). The bundle there is kept as the previous one when
/// it is the `running` one. Whether the files were new.
fn put(image: &str, var: &Path, stored: Option<&Layout>, running: Option<&Running>) -> Res<bool> {
    let dir = var.join(DIR);
    let from = stored.map_or_else(|| image.to_string(), |l| l.to_string());
    let digests = match stored {
        Some(l) => st::digests(&l.dir, &l.digest)?,
        None => psboot_registry::digests(image)?,
    };
    if fs::read_to_string(dir.join(DIGESTS)).is_ok_and(|d| d.trim() == digests)
        && FILES.iter().all(|f| dir.join(f).is_file())
    {
        log(&format!("{}: the kernel bundle from {from} is current", dir.display()));
        return Ok(false);
    }
    let names: Vec<&str> = FILES.iter().copied().chain(OPTIONAL).collect();
    let files = match stored {
        Some(l) => st::files(&l.dir, &l.digest, &names)?,
        None => psboot_registry::files(image, &names)?,
    };
    if let Some(f) = FILES.iter().find(|f| !files.iter().any(|(n, _)| n == *f)) {
        return Err(format!("{image} has no {f}"));
    }
    let new = dir.with_file_name("kernel.new");
    if let Some(r) = running {
        keep(&dir, &var.join(PREVIOUS), &new, r)?;
    }
    let _ = fs::remove_dir_all(&new);
    fs::create_dir_all(&new).map_err(|e| at(&new, e))?;
    let (digests, named) = (format!("{digests}\n"), format!("{image}\n"));
    let kept = [(DIGESTS, digests.as_bytes()), (IMAGE, named.as_bytes())];
    for (name, data) in files.iter().map(|(n, d)| (n.as_str(), d.as_slice())).chain(kept) {
        let p = new.join(name);
        File::create(&p).and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all())).map_err(|e| at(&p, e))?;
    }
    place(&new, &dir)?;
    let release =
        files.iter().find(|(n, _)| n == "release").map(|(_, d)| String::from_utf8_lossy(d).trim().to_string());
    log(&format!("{}: the kernel {} from {from}", dir.display(), release.unwrap_or_default()));
    Ok(true)
}

/// The bundle in `dir` as the one in `previous` too, by hard links made in `new`, when the system runs on it: an update
/// then leaves one that is known to start. What is in `previous` stays when the system runs on that, or on neither, or
/// has not come up whole on the one in `dir` yet ([`TRIES`]).
fn keep(dir: &Path, previous: &Path, new: &Path, running: &Running) -> Res {
    let tried = text(&dir.join(TRIES)).is_some_and(|t| t != GOOD);
    if running.is(previous) || !running.is(dir) || (tried && previous.is_dir()) {
        return Ok(());
    }
    let _ = fs::remove_dir_all(new);
    fs::create_dir_all(new).map_err(|e| at(new, e))?;
    for f in fs::read_dir(dir).map_err(|e| at(dir, e))? {
        let f = f.map_err(|e| at(dir, e))?;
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
        let plan = psboot_images::store::Plan::new(manifest.as_bytes(), &digest, Some(reference)).unwrap();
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
        let files: [(&str, &[u8]); 6] = [
            ("vmlinuz", b"kernel"),
            ("bundle.img", b"modules"),
            ("cmdline", b"quiet\n"),
            ("release", b"6.12.0-ps5\n"),
            ("native", b"CONFIG_X86_PS5\n"),
            ("other", b"not asked for"),
        ];
        let (dir, digest) = bundle_layout(&t, B, &files);
        let l = Layout::standin(&t, &dir, &digest);
        let var = t.join("var");
        assert_eq!(put(B, &var, Some(&l), None), Ok(true));
        let kept = var.join(DIR);
        for (name, data) in &files[..5] {
            assert_eq!(fs::read(kept.join(name)).unwrap(), *data, "{name}");
        }
        assert!(!kept.join("other").exists() && !kept.join(OPTIONAL[0]).exists());
        let layers: Vec<String> = l.image.layers.iter().map(|d| d.digest.clone()).collect();
        assert_eq!(fs::read_to_string(kept.join(DIGESTS)).unwrap(), format!("{}\n", layers.join(" ")));
        assert_eq!(fs::read_to_string(kept.join(IMAGE)).unwrap(), format!("{B}\n"));
        assert_eq!(image(Some(&var), None).as_deref(), Some(B));
        assert_eq!(put(B, &var, Some(&l), None), Ok(false));
        // Its native symbols, for a platform that gives none.
        fs::create_dir_all(t.join("tree/usr/lib/modules/6.1")).unwrap();
        fs::write(t.join("tree/usr/lib/modules/6.1/config"), "CONFIG_X86_PS5=y\n").unwrap();
        let bundle = Some(Bundle { image: B.into(), native: None });
        let stored = |_: &str| native_of(st::files(&l.dir, &l.digest, &["native"])?);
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
            put(&b, &var, Some(&Layout::standin(&t.join(n), &dir, &digest)), running).unwrap();
        };
        let kernel = |dir: &str| fs::read_to_string(var.join(dir).join("vmlinuz")).ok();
        let both = || (kernel(DIR), kernel(PREVIOUS));
        let are = |a: &str, b: &str| (Some(a.to_string()), Some(b.to_string()));
        let on = |dir: &str| Running { digests: text(&var.join(dir).join(DIGESTS)), release: "none".into() };
        update("1", None);
        update("2", None);
        assert_eq!(both(), (Some("2".into()), None), "neither is known to start");
        let two = on(DIR);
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
        // By the release alone: 6 again, of the same release, is not the one kept.
        let six = Running { digests: None, release: "6".into() };
        update("6a", Some(&six));
        assert_eq!(both(), are("6a", "6"));
        update("6b", Some(&six));
        assert_eq!(both(), are("6b", "6"));
        assert!(!var.join("lib/psboot/kernel.new").exists());
        // On its first try, not marked good yet; then marked.
        fs::write(var.join(DIR).join(TRIES), "1\n").unwrap();
        update("7", Some(&on(DIR)));
        assert_eq!(both(), are("7", "6"));
        fs::write(var.join(DIR).join(TRIES), "good\n").unwrap();
        update("8", Some(&on(DIR)));
        assert_eq!(both(), are("8", "7"));
        assert!(!var.join(DIR).join(TRIES).exists(), "a new one is tried anew");
        fs::remove_dir_all(&t).unwrap();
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
