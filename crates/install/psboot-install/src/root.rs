//! The root file system, which the runtime makes with its method.
use crate::auto::Step;
use crate::config::config;
use crate::platform::{Bundle, names, platform};
use crate::runtime::Esp;
use crate::store::{self, Found};
use crate::{Dev, Res, confirm, log};
use psboot_bootc_layout::Bootc;
use psboot_core::bls::Layout;
use psboot_images::settings::{Backend, EXT4, Filesystem};
use psboot_registry::find_layer;
use std::path::{Path, PathBuf};

/// psboot as an image ships it, relative to its root: the UKI of psboot's kernel and stage-1, with U-Boot
/// (uboot-shim) beside it where a platform starts it so.
pub const PSBOOT_EFI: &str = "usr/lib/psboot/psboot.efi";

/// The root to make: its file system, label and bootc backend, the runtime that makes it, and what of the image
/// and the runtime is taken from image stores.
pub struct Root {
    pub fs: &'static Filesystem,
    pub label: String,
    pub backend: Backend,
    pub runtime: String,
    pub stored: Found,
}

impl Root {
    pub fn new(fs: &'static Filesystem, label: &str, backend: Backend, runtime: Option<String>) -> Res<Root> {
        fs.check_label(label)?;
        let runtime = runtime.unwrap_or_else(|| config().runtime.clone());
        Ok(Root { fs, label: label.into(), backend, runtime, stored: Found::default() })
    }

    /// From settings, where empty means the default.
    pub fn parse(fs: &str, label: &str, backend: &str, runtime: Option<String>) -> Res<Root> {
        let fs = if fs.is_empty() { &EXT4 } else { Filesystem::named(fs)? };
        let backend = if backend.is_empty() { Backend::default() } else { backend.parse()? };
        Root::new(fs, label, backend, runtime)
    }
}

impl Root {
    /// image and the runtime in the image stores on drives but `skip`'s ([`store::find`]).
    pub fn look_in_stores(&mut self, image: &str, skip: &[String]) -> Res {
        self.stored = store::find(image, &self.runtime, skip)?;
        Ok(())
    }

    /// What no store has, the platform's kernel bundle too, looked up where it comes from, before anything is
    /// written: (what, the lookup's error).
    pub fn look_up_the_rest(&self, image: &str) -> Vec<(String, String)> {
        let mut failed = vec![];
        let why = |e: String, bad: &Option<String>| match bad {
            Some(bad) => format!("{e}; {bad}"),
            None => e,
        };
        if self.stored.image.is_none()
            && let Err(e) = find_layer(image)
        {
            failed.push((format!("the image {image}"), why(e, &self.stored.bad_image)));
        }
        if self.stored.runtime.is_none()
            && let Err(e) = find_runtime(self)
        {
            failed.push((format!("the installer runtime {}", self.runtime), why(e, &self.stored.bad_runtime)));
        }
        failed.extend(self.stored.look_up_the_bundle());
        failed
    }
}

impl Found {
    /// The platform's kernel bundle ([`Found::look_up_bundle`]) in its registry: (what, the lookup's error).
    pub fn look_up_the_bundle(&self) -> Option<(String, String)> {
        let find = |b: &str| crate::kernel::look_up(b, None);
        self.look_up_bundle(platform().kernel_bundle(), find, crate::kernel::registry_native, names().words.command)
    }

    /// Without the network, the kernel bundle the image from a store needs and no store has: (what, what to do).
    pub fn bundle_offline(&self) -> Option<(String, String)> {
        let no = || "no network".to_string();
        self.look_up_bundle(platform().kernel_bundle(), |_| Err(no()), |_| Err(no()), names().words.command)
    }

    /// The kernel bundle `platform` names, when no store has a good copy: the lookup by `find` that failed.
    /// - An image from a store: looked up when its layers say that it needs the bundle.
    /// - An image from a registry: looked up anyway, as nothing says so before it is written.
    ///
    /// `read` gives the artifact's symbols where the platform gives none; `command` is the one that stores an image.
    fn look_up_bundle(
        &self,
        platform: Option<Bundle>,
        find: impl Fn(&str) -> Res,
        read: impl FnOnce(&str) -> Res<String>,
        command: &str,
    ) -> Option<(String, String)> {
        let b = crate::kernel::image(None, platform.as_ref().map(|b| b.image.as_str()))?;
        if self.kernel.is_some() {
            return None;
        }
        let why = |e: String| match &self.bad_kernel {
            Some(bad) => format!("{e}; {bad}"),
            None => e,
        };
        let what = format!("the kernel bundle {b}, which an image whose kernel this machine does not run needs");
        match &self.image {
            Some(l) => match crate::kernel::needed_by_layers(&l.dir, &l.image, platform, read) {
                Ok(None) => None,
                Ok(Some(_)) => find(&b).err().map(|e| {
                    let again = match self.bad_kernel {
                        Some(_) => why(e),
                        None => format!(
                            "{e}; store the image again with {command} store while the network is up, which keeps the \
                             bundle beside it"
                        ),
                    };
                    (format!("the kernel bundle {b}, which the image needs"), again)
                }),
                Err(e) => Some((what, why(e))),
            },
            // With the platform's symbols an image whose kernel the machine runs needs no bundle: a failed lookup
            // does not stop it.
            None => match find(&b) {
                Err(e) if crate::kernel::given(platform, &b).is_some() => {
                    log(&format!("{what}: {e}"));
                    None
                }
                r => r.err().map(|e| (what, why(e))),
            },
        }
    }
}

/// The runtime, where the registry has it, or in a store.
pub fn find_runtime(r: &Root) -> Res {
    let runtime = &r.runtime;
    if r.stored.runtime.is_none() {
        crate::runtime::by_digest(runtime)?;
        find_layer(runtime)?;
    }
    log(&format!("{runtime}: there"));
    Ok(())
}

/// What the install of image as root says erases, logged and asked about: `part`, and `esp` when it is one to format.
/// The step runs until the root is written.
pub fn begin(image: &str, (part, p): (&str, Dev), root: &Root, esp: Option<&Esp>, yes: bool) -> Res<Step> {
    let step = Step::start("writing the image")?;
    let (fs, backend) = (root.fs.name, root.backend.name());
    log(&format!("installs {image} as {fs} on {backend} to {part} ({} MiB)", p.size >> 20));
    let what = match esp {
        Some(Esp::Format(e)) => format!("{part} and {e}"),
        _ => part.to_string(),
    };
    confirm(yes, &format!("This erases {what}."))?;
    Ok(step)
}

/// Where the image's /usr is: an ostree root's one deployment, else dir itself.
pub fn image_root(dir: &Path) -> Res<PathBuf> {
    if !dir.join("ostree").is_dir() {
        return Ok(dir.to_path_buf());
    }
    Bootc.trees(dir).into_iter().find(|p| p.is_dir()).ok_or_else(|| "no deployment in the new root".into())
}

/// The psboot.efi of the kernel bundle the install put in the root's /var, which is the machine's; else the one the
/// image ships, in the deployment under dir.
pub fn image_psboot(dir: &Path) -> Res<PathBuf> {
    if let Some(efi) = crate::kernel::installed_efi() {
        return Ok(efi);
    }
    let efi = image_root(dir)?.join(PSBOOT_EFI);
    if !efi.is_file() {
        return Err(format!("{}: the image has no psboot ({PSBOOT_EFI})", efi.display()));
    }
    Ok(efi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// image_root as it was before psboot-bootc-layout listed the deployments.
    fn old_image_root(dir: &Path) -> Option<PathBuf> {
        if !dir.join("ostree").is_dir() {
            return Some(dir.to_path_buf());
        }
        fs::read_dir(dir.join("ostree/deploy"))
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|os| fs::read_dir(os.path().join("deploy")).into_iter().flatten().flatten())
            .map(|d| d.path())
            .find(|p| p.is_dir())
    }

    /// The kernel bundle before anything is written: for an image from a store, looked up only when its layers say
    /// it needs it and no store has it, and refused then when the lookup fails; for one from the registry, looked up
    /// as before.
    #[test]
    fn the_bundle_looked_up() {
        const B: &str = "ghcr.io/a/platform:latest";
        let t = std::env::temp_dir().join(format!("psboot-install-root-bundle-{}", std::process::id()));
        let given = || Some(Bundle { image: B.into(), native: Some("CONFIG_X86_PS5".into()) });
        let offline = |_: &str| -> Res { Err("failed to lookup address information".into()) };
        let unasked = |b: &str| -> Res { panic!("{b}: looked up") };
        let unread = |b: &str| -> Res<String> { panic!("{b}: its native read") };
        let root = |config: Option<&str>, kernel: bool| {
            let _ = fs::remove_dir_all(&t);
            fs::create_dir_all(&t).unwrap();
            let digest = crate::live::tests::layout(&t, config);
            let mut r = Root::new(&EXT4, "x", Backend::Ostree, Some("rt".into())).unwrap();
            r.stored.image = Some(store::Layout::standin(&t, &t.join("layout"), &digest));
            if kernel {
                let (dir, d) = crate::kernel::tests::bundle_layout(&t, B, &[("vmlinuz", b"k")]);
                r.stored.kernel = Some(store::Layout::standin(&t, &dir, &d));
            }
            r
        };

        // Needed, in no store and not found: refused, saying what to do.
        let r = root(Some("CONFIG_X86_PS5=n"), false);
        let (what, e) = r.stored.look_up_bundle(given(), offline, unread, "psboot-install").unwrap();
        assert_eq!(what, format!("the kernel bundle {B}, which the image needs"));
        assert_eq!(
            e,
            "failed to lookup address information; store the image again with psboot-install \
             store while the network is up, which keeps the bundle beside it"
        );
        assert_eq!(r.stored.look_up_bundle(given(), |_| Ok(()), unread, "psboot-install"), None);
        // In a store: not looked up.
        let r = root(Some("CONFIG_X86_PS5=n"), true);
        assert_eq!(r.stored.look_up_bundle(given(), unasked, unread, "psboot-install"), None);
        // A kernel the machine runs, or one that says nothing of itself, in a store without the bundle (an older
        // one's): not looked up.
        for config in [Some("CONFIG_X86_PS5=y"), None] {
            let r = root(config, false);
            assert_eq!(r.stored.look_up_bundle(given(), unasked, unread, "psboot-install"), None, "{config:?}");
        }
        // A bad copy alone in the stores: nothing to an image that needs no bundle, else looked up, and why it is bad
        // said when that fails.
        let bad = |config| {
            let mut r = root(Some(config), false);
            r.stored.bad_kernel = Some("the copy is bad; store it again".into());
            r
        };
        let r = bad("CONFIG_X86_PS5=y");
        assert_eq!(r.stored.look_up_bundle(given(), unasked, unread, "x"), None);
        let r = bad("CONFIG_X86_PS5=n");
        assert_eq!(r.stored.look_up_bundle(given(), |_| Ok(()), unread, "x"), None);
        let (_, e) = r.stored.look_up_bundle(given(), offline, unread, "x").unwrap();
        assert_eq!(e, "failed to lookup address information; the copy is bad; store it again");
        // No bundle named: nothing.
        assert_eq!(root(Some("CONFIG_X86_PS5=n"), false).stored.look_up_bundle(None, unasked, unread, "x"), None);

        // From the registry: a failed lookup stops it only without the platform's symbols.
        let mut r = root(None, false);
        r.stored.image = None;
        assert_eq!(r.stored.look_up_bundle(given(), offline, unread, "x"), None);
        let what = format!("the kernel bundle {B}, which an image whose kernel this machine does not run needs");
        let without = Some(Bundle { image: B.into(), native: None });
        assert_eq!(
            r.stored.look_up_bundle(without, offline, unread, "x"),
            Some((what, "failed to lookup address information".into()))
        );
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn image_root_as_before() {
        let t = std::env::temp_dir().join(format!("psboot-install-image-root-{}", std::process::id()));
        let same = |want: Option<PathBuf>| {
            assert_eq!(image_root(&t).ok(), old_image_root(&t));
            assert_eq!(image_root(&t).ok(), want);
        };
        fs::create_dir_all(&t).unwrap();
        same(Some(t.clone()));
        fs::create_dir_all(t.join("ostree/deploy/default/deploy")).unwrap();
        same(None);
        fs::write(t.join("ostree/deploy/default/deploy/ab.0.origin"), "").unwrap();
        same(None);
        fs::create_dir_all(t.join("ostree/deploy/default/deploy/ab.0")).unwrap();
        same(Some(t.join("ostree/deploy/default/deploy/ab.0")));
        fs::remove_dir_all(&t).unwrap();
    }
}
