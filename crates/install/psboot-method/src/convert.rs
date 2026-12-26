//! `convert` converts a root in place, on the devices the installer names. It converts ext4 to btrfs
//! (btrfs-convert), ostree to composefs or back, or both. For the other backend it installs the image beside the old
//! install and brings along the old install's /var, its changes to /etc and the kernel arguments that were added to
//! an ostree install. When composefs needs an ESP and there is none, the platform makes one after the root. The old
//! install stays in a directory at the top of the root ([`moving::Aside`]), and ext4's copy in ext2_saved, until
//! `--finish`. The method runs in the runtime, which has the tools.
mod cleanup;
mod esp;
mod etc;
mod moving;
mod old;
mod plan;

pub use cleanup::{finish, rollback};

use crate::bootc::{self, Backend, EFI_MOUNT, EXT4, Filesystem, Install, TARGET};
use crate::shared;
use crate::sys::{Res, ask, live, log, ok, platform_program, probe, run, unused, with_mounted, with_mounted_as};
use esp::{drop_composefs_boot, owned};
use etc::{ETC_CARRIED, carry_etc_once};
use moving::{
    Aside, At, FINISH_STOPPED, ROLLBACK_STOPPED, deployments, install_once, installed, keep, move_old, mutable,
    resume_move, resume_says, var_of, waiting,
};
use old::{Entry, esp_entries, old_install};
use plan::{FsStep, Now, plan};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

const SAVED: &str = "ext2_saved";

fn other(b: Backend) -> Backend {
    match b {
        Backend::Ostree => Backend::Composefs,
        Backend::Composefs => Backend::Ostree,
    }
}

fn err(p: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |e| format!("{}: {e}", p.display())
}

/// The installer's devices: the root, and the ESP for composefs (it may hold the platform's loader).
pub struct Drive {
    pub root: String,
    pub esp: String,
    /// The ESP holds nothing to keep: a composefs install makes its file system.
    pub format_esp: bool,
    /// There is no ESP yet: the root shrinks to this many sectors for the one the platform makes after it.
    pub shrink_for_esp: Option<u64>,
    /// The user's command for convert on this drive, for the hints.
    pub again: String,
}

/// What `convert` is asked for: None keeps what the root has.
pub struct Want {
    pub fs: Option<&'static Filesystem>,
    pub backend: Option<Backend>,
    pub image: Option<String>,
    /// The OCI image layout that image is installed from ([`bootc::oci_dir`]).
    pub source: Option<String>,
}

/// The root's backend (the old install's when a conversion is half way), and where the old install waits then.
fn backend_of(root: &str) -> Res<(Backend, Option<Aside>)> {
    let mut r = Err(format!("{root} holds neither an ostree nor a composefs install"));
    with_mounted_as(root, &["-o", "ro"], |m| {
        let half = waiting(m)?.map(|w| w.0);
        r = match (half, m.join("ostree/deploy").is_dir(), m.join("state/deploy").is_dir()) {
            (Some(a), _, _) => Ok((a.backend, Some(a))),
            (_, true, _) => Ok((Backend::Ostree, None)),
            (_, _, true) => Ok((Backend::Composefs, None)),
            _ => return Ok(()),
        };
        Ok(())
    })?;
    r
}

pub fn start(d: &Drive, w: &Want, yes: bool) -> Res {
    let root = d.root.as_str();
    // The root must not be the running system's, so nothing on it may be mounted.
    unused(root)?;
    let (kind, uuid) = probe(root)?;
    let fs_now = Filesystem::named(&kind)?;
    let mut pending = None;
    with_mounted_as(root, &["-o", "ro"], |m| {
        match waiting(m)? {
            Some((_, At::Back)) => return Err(ROLLBACK_STOPPED.into()),
            Some((_, At::Gone)) => return Err(FINISH_STOPPED.into()),
            Some((aside, At::Moving)) => pending = Some(aside),
            _ => {}
        }
        Ok(())
    })?;
    if let Some(aside) = pending {
        // What else convert does is read from the old install once all of it is in its place.
        let what = format!("This {}; then it says what else it does and asks again.", resume_says(aside));
        ask(yes, &what, "CONVERT")?;
        with_mounted(root, |m| resume_move(m, aside))?;
    }
    let (backend_now, half) = backend_of(root)?;
    let aside = half.unwrap_or(Aside::new(backend_now));
    let mut saved = false;
    with_mounted_as(root, &["-o", "ro"], |m| {
        saved = m.join(SAVED).is_dir();
        Ok(())
    })?;
    let esp = d.shrink_for_esp.is_none();
    let now = Now { fs: fs_now.name, backend: backend_now, half_way: half.is_some(), saved, esp };
    let fs = w.fs.unwrap_or(fs_now);
    let backend = w.backend.unwrap_or(if half.is_some() { other(backend_now) } else { backend_now });
    let p = plan(&now, fs.name, backend).map_err(|e| format!("{root}: {e}"))?;
    if p.backend.is_none() && w.source.is_some() {
        return Err("--source: only another backend installs an image".into());
    }
    let shrink = d.shrink_for_esp.filter(|_| p.shrink);
    let entries = match backend_now {
        Backend::Composefs if p.backend.is_some() => esp_entries(&d.esp),
        _ => vec![],
    };
    if shrink.is_some() {
        // The installer makes the ESP after the root, so its program must be there before anything shrinks.
        platform_program().map_err(|e| format!("{e}: nothing would make the ESP"))?;
    } else if let Some(to) = p.backend {
        bootc::check_esp(root, &d.esp, to)?;
    }
    // An earlier run installed the image: only what comes after is left to do.
    let mut there = None;
    let (image, added) = match p.backend {
        Some(to) => {
            let mut old = None;
            with_mounted_as(root, &["-o", "ro"], |m| {
                let at = if half.is_some() { m.join(aside.dir) } else { m.to_path_buf() };
                let o = old_install(&at, backend_now, &entries)?;
                there = (half.is_some() && installed(&at, &o.var)).then(|| images(m, to));
                old = Some(o);
                Ok(())
            })?;
            let old = old.unwrap();
            if let (Some(asked), Some(there)) = (&w.image, &there) {
                same_image(asked, there)?;
            }
            let image = w.image.clone().or(old.image.clone());
            let image = match there {
                Some(_) => image.unwrap_or_default(),
                None => image.ok_or("name the image to install")?,
            };
            log(&format!("old install: /{} of {image}", old.deploy.display()));
            if !old.options.is_empty() {
                log(&format!("its arguments: {}", old.options));
            }
            if !old.packages.is_empty() {
                log(&format!("NOT carried over, the old install's package changes: {}", old.packages));
            }
            let added = old.added.unwrap_or_else(|e| {
                log(&format!("NOT carried over: kernel arguments added by hand ({e})"));
                vec![]
            });
            if !added.is_empty() {
                log(&format!("carried over, the kernel arguments added to it: {}", added.join(" ")));
            }
            (Some(image), added)
        }
        None => (None, vec![]),
    };
    if p.backend == Some(Backend::Composefs) && shrink.is_none() && !d.format_esp && there.is_none() {
        shared::takes_one(&d.esp, half.is_some(), |top| owned(top, &uuid).map(|o| (o.entries, o.files)))?;
    }
    let mut what = vec![];
    if let Some(s) = shrink {
        what.push(format!("shrinks {root} to {} MiB for an ESP on {}", s >> 11, d.esp));
    }
    match p.fs {
        Some(FsStep::ToBtrfs) => what.push(format!("makes {root} btrfs (ext4's copy stays in {SAVED} until --finish)")),
        Some(FsStep::BackToExt4) => {
            what.push(format!("puts back the ext4 in {SAVED} on {root}, LOSING what was written since btrfs-convert"))
        }
        None => {}
    }
    if let (Some(b), Some(_)) = (p.backend, &there) {
        what.push(format!(
            "finishes the conversion to {}, whose install is there already; the old one stays in /{} until --finish",
            b.name(),
            aside.dir
        ));
    } else if let (Some(i), Some(b)) = (&image, p.backend) {
        let old = aside.dir;
        let from = w.source.as_ref().map_or(String::new(), |s| format!(" from {s}"));
        what.push(format!(
            "installs {i}{from} on {} beside the old install, which stays in /{old} until --finish",
            b.name()
        ));
        if !added.is_empty() {
            what.push(format!("gives it the kernel arguments added to the old install ({})", added.join(" ")));
        }
    }
    ask(yes, &format!("This {}.", what.join(", ")), "CONVERT")?;

    if let Some(sectors) = shrink {
        if fs_now.name == EXT4.name {
            // The first e2fsck may fix things, and the second must find nothing.
            let _ = live("e2fsck", &["-f", "-y", root]);
            live("e2fsck", &["-f", "-n", root])?;
            log(&format!("shrinking {root}'s ext4 to {} MiB", sectors >> 11));
            live("resize2fs", &[root, &format!("{}K", sectors / 2)])?;
        } else {
            log(&format!("shrinking {root}'s btrfs to {} MiB", sectors >> 11));
            with_mounted(root, |m| {
                live("btrfs", &["filesystem", "resize", &(sectors * 512).to_string(), &m.to_string_lossy()])
            })?;
        }
        // The platform program adds the ESP to the partition table and tells the kernel.
        live(&platform_program()?, &["esp"])?;
        bootc::check_esp(root, &d.esp, Backend::Composefs)?;
    }
    match p.fs {
        Some(FsStep::ToBtrfs) => {
            log(&format!("converting {root} to btrfs; ext4's copy stays in {SAVED} until --finish"));
            // btrfs keeps ext4's label and UUID because the entries that stay name the root by them.
            live("btrfs-convert", &["-L", "--uuid", "copy", root])?;
        }
        Some(FsStep::BackToExt4) => {
            log(&format!("putting back {root}'s ext4 from {SAVED}"));
            live("btrfs-convert", &["-r", root])?;
        }
        None => {}
    }
    ok("udevadm", &["settle", "--timeout=10"]);
    let (Some(image), Some(to)) = (image, p.backend) else {
        unsafe { libc::sync() };
        log(&format!("done: the same install, now on {}", fs.name));
        return Ok(());
    };
    if to == Backend::Composefs && fs.name == EXT4.name {
        // composefs wants fs-verity.
        live("tune2fs", &["-O", "verity", root])?;
    }
    let source = w.source.as_deref();
    let args: Vec<String> = added.into_iter().flat_map(|a| ["--karg".into(), a]).collect();
    let b =
        Beside { image: &image, source, root, esp: &d.esp, fs, aside, to, entries: &entries, args: &args, uuid: &uuid };
    beside(&b, d.format_esp)?;
    // The new install's tree tells the installer to put the platform's loader from that tree on the ESP, when the system
    // mounts it and boots from it: composefs's always, ostree's when it is the root's own (`--format-esp`).
    match to {
        Backend::Composefs => {
            bootc::mount_deployment("/deployment")?;
            bootc::write_tree("/deployment")?;
        }
        Backend::Ostree if d.format_esp => bootc::write_tree(TARGET)?,
        Backend::Ostree => {}
    }
    unsafe { libc::sync() };
    log(&format!("done: start Linux from it; when it works: {} --finish", d.again));
    log(&format!("if it does not: {} --rollback, from the other drive", d.again));
    Ok(())
}

struct Beside<'a> {
    image: &'a str,
    source: Option<&'a str>,
    root: &'a str,
    esp: &'a str,
    fs: &'static Filesystem,
    aside: Aside,
    to: Backend,
    /// The old install's boot entries, where they are on the ESP.
    entries: &'a [Entry],
    /// More arguments for bootc install: the kernel arguments that come along.
    args: &'a [String],
    /// The root's file system's.
    uuid: &'a str,
}

/// The images that the deployments of `b` on `m` follow.
fn images(m: &Path, b: Backend) -> Vec<String> {
    let origin = |d: &PathBuf| {
        let beside = d.with_file_name(format!("{}.origin", d.file_name()?.to_string_lossy()));
        let file = if b == Backend::Ostree { beside } else { d.join(beside.file_name()?) };
        bootc::image_ref(&fs::read_to_string(file).ok()?)
    };
    deployments(m, b).iter().filter_map(origin).collect()
}

/// Refuses to convert to `asked` where bootc's install is done, of `there`.
fn same_image(asked: &str, there: &[String]) -> Res {
    if there.iter().any(|i| i == asked) {
        return Ok(());
    }
    let of = if there.is_empty() { "an image that it does not name".into() } else { there.join(", ") };
    Err(format!(
        "the new install is there already, of {of}, not of {asked}: convert without an image goes on with it, \
         --rollback goes back"
    ))
}

/// Installs the image beside the old install and brings along the old /etc changes and /var. A step that an earlier
/// run finished is skipped.
fn beside(b: &Beside, fresh_esp: bool) -> Res {
    bootc::mount_target(b.root, b.fs)?;
    let t = Path::new(TARGET);
    let from = b.aside.backend;
    let old_root = t.join(b.aside.dir);
    if !old_root.exists() {
        move_old(t, b.aside)?;
    }
    let old = old_install(&old_root, from, b.entries)?;

    let dep = install_once(t, &old_root, &old.var, b.to, || {
        match b.to {
            Backend::Composefs if fresh_esp => bootc::mkfs_esp(b.root, b.esp, b.to)?,
            Backend::Composefs => drop_composefs_boot(b.esp, b.uuid)?,
            Backend::Ostree => {}
        }
        // bootc wants an empty root, and it accepts directories that are mount points.
        let hide: Vec<PathBuf> = keep().map(|n| t.join(n)).filter(|p| p.is_dir()).collect();
        for h in &hide {
            run("mount", &["-t", "tmpfs", "-o", "size=1M,mode=0700", "tmpfs", &h.to_string_lossy()])?;
        }
        let i = Install {
            image: b.image,
            source: b.source,
            part: b.root,
            esp: Some(b.esp),
            shared_esp: None,
            fs: b.fs,
            backend: b.to,
            args: b.args,
        };
        let d = bootc::deploy(&i);
        for h in &hide {
            let _ = Command::new("umount").arg(h).status();
        }
        d?;
        // bootc leaves the root read-only.
        run("mount", &["-o", "remount,rw", TARGET])?;
        if b.to == Backend::Ostree {
            // boot-efi.mount's mount point: /boot is read-only once booted.
            fs::create_dir_all(t.join(EFI_MOUNT)).map_err(|e| format!("{EFI_MOUNT}: {e}"))?;
        }
        Ok(())
    })?;

    let od = old_root.join(&old.deploy);
    // What /etc changed against: ostree keeps it in /usr/etc; composefs's is in its image, which is the new
    // deployment's when both are the same image.
    let base = match from {
        Backend::Ostree => od.join("usr/etc"),
        Backend::Composefs => {
            log(
                "/etc: changes against the new install's image; a newer image than the old install's counts its own changes too",
            );
            dep.join("usr/etc")
        }
    };
    carry_etc_once(&old_root.join(ETC_CARRIED), &od.join("etc"), &base, &dep.join("etc"))?;

    move_var(&old_root.join(&old.var), &var_of(t, &dep, b.to))
}

/// Puts old_var, the old install's /var, in place of new_var, the new install's. The image's /var goes by way of
/// var.image beside it, which a run that stopped in between leaves behind.
fn move_var(old_var: &Path, new_var: &Path) -> Res {
    let image_var = new_var.with_file_name("var.image");
    let remove_image_var = || {
        mutable(&image_var)?;
        fs::remove_dir_all(&image_var).map_err(err(&image_var))
    };
    if image_var.is_dir() {
        remove_image_var()?;
    }
    if !old_var.is_dir() {
        return Ok(());
    }
    if new_var.exists() {
        fs::rename(new_var, &image_var).map_err(err(new_var))?;
        remove_image_var()?;
    }
    fs::rename(old_var, new_var).map_err(err(old_var))?;
    log("/var: the old install's, moved");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_image_is_refused() {
        let d = std::env::temp_dir().join(format!("psboot-method-image-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (ostree, composefs) = (d.join("ostree/deploy/default/deploy"), d.join("state/deploy"));
        for dep in [ostree.join("1.0"), composefs.join("ab")] {
            fs::create_dir_all(dep).unwrap();
        }
        let origin = "[origin]\ncontainer-image-reference = ostree-unverified-image:docker://ghcr.io/a/b:1\n";
        assert!(images(&d, Backend::Ostree).is_empty());
        fs::write(ostree.join("1.0.origin"), origin).unwrap();
        fs::write(composefs.join("ab/ab.origin"), origin).unwrap();
        for b in Backend::ALL {
            assert_eq!(images(&d, b), ["ghcr.io/a/b:1"]);
        }
        let there = images(&d, Backend::Ostree);
        assert_eq!(same_image("ghcr.io/a/b:1", &there), Ok(()));
        assert!(same_image("ghcr.io/a/c:1", &there).unwrap_err().contains("of ghcr.io/a/b:1, not of ghcr.io/a/c:1"));
        assert!(same_image("ghcr.io/a/c:1", &[]).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn var_moved() {
        let d = std::env::temp_dir().join(format!("psboot-method-var-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (old_var, new_var, image_var) = (d.join("old/var"), d.join("new/var"), d.join("new/var.image"));
        // A run stopped after the image's /var became var.image, before it was deleted.
        for v in [&old_var, &image_var] {
            fs::create_dir_all(v.join("lib")).unwrap();
        }
        fs::write(old_var.join("home"), "old").unwrap();
        move_var(&old_var, &new_var).unwrap();
        assert!(!old_var.exists() && !image_var.exists());
        assert_eq!(fs::read_to_string(new_var.join("home")).unwrap(), "old");
        fs::create_dir_all(old_var.join("lib")).unwrap();
        fs::write(old_var.join("home"), "older").unwrap();
        move_var(&old_var, &new_var).unwrap();
        assert!(!old_var.exists() && !image_var.exists());
        assert_eq!(fs::read_to_string(new_var.join("home")).unwrap(), "older");
        fs::remove_dir_all(&d).unwrap();
    }
}
