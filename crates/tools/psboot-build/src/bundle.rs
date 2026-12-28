//! `psboot-build bundle`: a kernel bundle (docs/kernel-bundle.md), which psboot boots for an image whose kernel the
//! machine does not run. bundle.img is an archive the kernel unpacks after the image's initramfs: the kernel's modules,
//! the firmware, bundle/initrd's unit, and bundle/run with PSBOOT_BUNDLE_RUN over it, which the unit puts in /run. The
//! image's initramfs must start systemd (dracut's do), be initramfs-tools' or busybox and a script (namiOS') or, for
//! another init, have an /init that keeps the /run it finds.
use super::{Result, bzimage, depmod, pack, run, scratch};
use psboot_formats::cpio;
use psboot_formats::kernel_bundle::{
    ARCHIVE, CMDLINE, DIR, EFI, ESP, FILE_MAX, FILES, FORMAT, KERNEL, NATIVE, OPTIONAL, RELEASE, SIGNER, SUMS, TO_RUN,
    TO_RUN_OWN, UNITS, VERSION, kept,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};

/// bundle/: paths, st_modes and bytes (a link's target).
const BUNDLE: &[(&str, u32, &[u8])] = include!(concat!(env!("OUT_DIR"), "/bundle.rs"));

/// psbootctl's units, as [`BUNDLE`].
const PSBOOTCTL_UNITS: &[(&str, u32, &[u8])] = include!(concat!(env!("OUT_DIR"), "/units.rs"));
/// What those of them that put psboot on the ESP are named by.
const UPDATE_UNIT: &str = "psboot-update.service";
/// And when, in a bundle: a drop-in of bundle/ for it.
const UPDATE_CONF: &str = "update.conf";

/// Where the archive has the bundle's own files.
const LIB: &str = "usr/lib/psboot-kernel";

/// zstd's level: an archive of every module, which the initramfs' level would take long over.
const LEVEL: u8 = 12;

/// The archive's files by path: st_mode and bytes (a link's target).
type Tree = BTreeMap<String, (u32, Vec<u8>)>;

/// What a bundle takes besides its modules, from PSBOOT_BUNDLE_NATIVE= and the others.
#[derive(Default)]
pub struct Inputs {
    /// The configuration symbols by which an image's own kernel is one the machine runs.
    pub native: Vec<String>,
    pub kernel: Option<PathBuf>,
    pub cmdline: Option<PathBuf>,
    pub firmware: Option<PathBuf>,
    pub run: Option<PathBuf>,
    pub updater: Option<PathBuf>,
    pub psbootctl: Option<PathBuf>,
    /// psboot.efi, with uboot-shim beside it where the machine starts it so.
    pub efi: Option<PathBuf>,
    /// Files of the ESP psboot was started from, unpacked after the archive.
    pub esp: Vec<String>,
    /// A platform's own files beside the bundle's, by their names.
    pub files: Vec<PathBuf>,
    /// The artifact the bundle is pushed as, and the workflow that signs it there.
    pub image: Option<String>,
    pub signer: Option<String>,
}

impl Inputs {
    pub fn from_env() -> Inputs {
        let var = |k: &str| std::env::var_os(format!("PSBOOT_BUNDLE_{k}")).filter(|v| !v.is_empty());
        let path = |k: &str| var(k).map(PathBuf::from);
        let words = |k: &str| {
            let v = var(k).unwrap_or_default();
            v.to_string_lossy().split_whitespace().map(String::from).collect()
        };
        Inputs {
            native: words("NATIVE"),
            kernel: path("KERNEL"),
            cmdline: path("CMDLINE"),
            firmware: path("FIRMWARE"),
            run: path("RUN"),
            updater: path("UPDATER"),
            psbootctl: path("PSBOOTCTL"),
            efi: path("EFI"),
            esp: words("ESP"),
            files: words("FILES").into_iter().map(PathBuf::from).collect(),
            image: words("IMAGE").pop(),
            signer: words("SIGNER").pop(),
        }
    }
}

fn at(p: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |e| format!("{}: {e}", p.display())
}

/// Whether the link `from` names a file by a path that stays in `top`, where `from` is.
fn stays_in(from: &Path, top: &Path) -> bool {
    let (Ok(target), Ok(rel)) = (fs::read_link(from), from.strip_prefix(top)) else { return false };
    let mut p = rel.parent().unwrap_or(rel).to_path_buf();
    for c in target.components() {
        match c {
            Component::Normal(n) => p.push(n),
            Component::CurDir => {}
            Component::ParentDir if p.pop() => {}
            _ => return false,
        }
    }
    let file = |p: &Path| fs::canonicalize(p).ok().filter(|p| p.is_file());
    file(from).is_some_and(|f| file(&top.join(p)) == Some(f))
}

/// `from` as `to` in `tree`, and what is below it but its entries named in `skip`: directories, files and links.
/// With `top`, the directory all of it is in: a link to a file there stays one, any other is what it names, and is
/// left out when that is nothing.
fn add(from: &Path, to: &str, top: Option<&Path>, skip: &[&str], tree: &mut Tree) -> Result {
    let mut m = fs::symlink_metadata(from).map_err(at(from))?;
    if let Some(top) = top.filter(|t| m.file_type().is_symlink() && !stays_in(from, t)) {
        m = match fs::metadata(from) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && from != top => {
                eprintln!("{}: a link to nothing, left out", from.display());
                return Ok(());
            }
            m => m.map_err(at(from))?,
        };
    }
    let perm = m.permissions().mode() & 0o7777;
    if m.file_type().is_symlink() {
        let target = fs::read_link(from).map_err(at(from))?;
        tree.insert(to.into(), (cpio::LINK | 0o777, target.into_os_string().into_encoded_bytes()));
    } else if m.is_file() {
        tree.insert(to.into(), (cpio::FILE | perm, fs::read(from).map_err(at(from))?));
    } else if m.is_dir() {
        tree.insert(to.into(), (cpio::DIR | perm, vec![]));
        for e in fs::read_dir(from).map_err(at(from))? {
            let name = e.map_err(at(from))?.file_name().to_string_lossy().into_owned();
            if !skip.contains(&name.as_str()) {
                add(&from.join(&name), &format!("{to}/{name}"), top, &[], tree)?;
            }
        }
    } else {
        return Err(format!("{}: neither a file, a directory nor a link", from.display()));
    }
    Ok(())
}

/// `top` and what `tree` has below it as files at `dir`, for depmod.
fn write_out(tree: &Tree, top: &str, dir: &Path) -> Result {
    for (p, (mode, b)) in tree {
        let Some(rel) = p.strip_prefix(top).filter(|r| r.is_empty() || r.starts_with('/')) else { continue };
        let to = dir.join(rel.trim_start_matches('/'));
        match mode & 0o170000 {
            cpio::DIR => fs::create_dir_all(&to),
            cpio::LINK => symlink(std::ffi::OsStr::from_bytes(b), &to),
            _ => fs::write(&to, b),
        }
        .map_err(at(&to))?;
    }
    Ok(())
}

/// Whether the modules.dep of `mods` in `tree` has all its modules: one added after depmod ran is found by no one.
fn indexed(tree: &Tree, mods: &str) -> bool {
    let dep = tree.get(&format!("{mods}/modules.dep")).map(|f| String::from_utf8_lossy(&f.1)).unwrap_or_default();
    let listed: BTreeSet<&str> = dep.lines().filter_map(|l| l.split_once(':').map(|(m, _)| m)).collect();
    let module = |p: &str| [".ko", ".ko.gz", ".ko.xz", ".ko.zst"].iter().any(|e| p.ends_with(e));
    let mut files = tree.iter().filter(|(_, f)| f.0 & 0o170000 == cpio::FILE);
    !listed.is_empty()
        && files.all(|(p, _)| p.strip_prefix(mods).is_none_or(|p| !module(p) || listed.contains(&p[1..])))
}

/// An error for a file no system would take ([`FILE_MAX`]).
fn fits(p: &Path) -> Result {
    let size = fs::metadata(p).map_err(at(p))?.len();
    if size > FILE_MAX {
        return Err(format!("{}: {} bytes, more than the {FILE_MAX} a file of a bundle may have", p.display(), size));
    }
    Ok(())
}

/// psbootctl in the archive's bin/, and its units on it: the one that puts psboot on the ESP only for a bundle that
/// `has_efi`.
fn add_psbootctl(from: &Path, has_efi: bool, tree: &mut Tree) -> Result {
    let bin = format!("{TO_RUN_OWN}/bin");
    tree.insert(bin.clone(), (cpio::DIR | 0o755, vec![]));
    tree.insert(format!("{bin}/psbootctl"), (cpio::FILE | 0o755, fs::read(from).map_err(at(from))?));
    for (p, mode, b) in PSBOOTCTL_UNITS.iter().filter(|(p, ..)| has_efi || !p.ends_with(UPDATE_UNIT)) {
        let b = match mode & 0o170000 {
            cpio::FILE => String::from_utf8_lossy(b)
                .replace("/usr/bin/psbootctl", "/run/psboot-kernel/bin/psbootctl")
                .replace("/usr/lib/psboot/psboot.efi", &format!("/var/{DIR}/{}", EFI[0]))
                .into_bytes(),
            _ => b.to_vec(),
        };
        tree.insert(format!("{TO_RUN}/systemd/system/{p}"), (*mode, b));
    }
    for (_, mode, b) in BUNDLE.iter().filter(|(p, ..)| has_efi && *p == UPDATE_CONF) {
        let dir = format!("{TO_RUN}/systemd/system/{UPDATE_UNIT}.d");
        tree.insert(dir.clone(), (cpio::DIR | 0o755, vec![]));
        tree.insert(format!("{dir}/10-bundle.conf"), (*mode, b.to_vec()));
    }
    Ok(())
}

/// The bundle of `modules`, the kernel's `<version>/`, in `out`: vmlinuz, bundle.img, cmdline, release, native, units,
/// esp with `esp`, and psboot.efi and uboot-shim with `efi`.
pub fn make(modules: &Path, out: &Path, i: &Inputs) -> Result {
    if i.native.is_empty() {
        return Err("PSBOOT_BUNDLE_NATIVE: no symbols of the machine's own kernels".into());
    }
    let mut names: Vec<&str> = FILES.into_iter().chain(OPTIONAL).collect();
    for f in &i.files {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !kept(name) || names.contains(&name) {
            return Err(format!("PSBOOT_BUNDLE_FILES: {}: a name of the bundle's own", f.display()));
        }
        names.push(name);
    }
    let mut kernels = vec![];
    for e in fs::read_dir(modules).map_err(at(modules))? {
        let e = e.map_err(at(modules))?;
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            kernels.push(e.path());
        }
    }
    let [kdir] = &kernels[..] else {
        return Err(format!("expected one kernel's modules in {}", modules.display()));
    };
    let kver = kdir.file_name().unwrap().to_string_lossy().into_owned();
    let kernel = i.kernel.clone().unwrap_or_else(|| kdir.join("vmlinuz"));
    if !kernel.is_file() {
        return Err(format!("no kernel: {}", kernel.display()));
    }
    let bytes = fs::read(&kernel).map_err(at(&kernel))?;
    if let Some(r) = bzimage::release(&bytes).filter(|r| *r != kver) {
        return Err(format!("{}: the kernel is {r}, the modules are {kver}'s", kernel.display()));
    }

    let mut tree = Tree::new();
    let made =
        ["usr", "usr/lib", "usr/lib/modules", LIB, "etc", "etc/systemd", "etc/systemd/system", "conf", "conf/conf.d"];
    for d in made.into_iter().map(String::from).chain([format!("{LIB}/firmware"), WANTS.into()]) {
        tree.insert(d, (cpio::DIR | 0o755, vec![]));
    }
    // The modules only: the kernel is the bundle's vmlinuz, and the image's initramfs is its own.
    let mods = format!("usr/lib/modules/{kver}");
    add(kdir, &mods, None, &["vmlinuz", "initramfs.img", "System.map", "build", "source"], &mut tree)?;
    if !indexed(&tree, &mods) {
        // depmod -b reads <base>/lib/modules.
        let w = scratch()?;
        let at_w = w.join("lib/modules").join(&kver);
        write_out(&tree, &mods, &at_w)?;
        run(depmod().arg("-b").arg(&*w).arg(&kver))?;
        for e in fs::read_dir(&at_w).map_err(at(&at_w))? {
            let name = e.map_err(at(&at_w))?.file_name().to_string_lossy().into_owned();
            if name.starts_with("modules.") {
                add(&at_w.join(&name), &format!("{mods}/{name}"), None, &[], &mut tree)?;
            }
        }
    }
    if tree.get(&format!("{mods}/modules.dep")).is_none_or(|f| f.1.is_empty()) {
        return Err(format!("no modules.dep for {kver}"));
    }
    if let Some(f) = &i.firmware {
        add(f, &format!("{LIB}/firmware"), Some(f), &[], &mut tree)?;
    }

    for (p, mode, b) in BUNDLE {
        let to = match *p {
            "initrd" | UPDATE_CONF => continue,
            "initrd/initrd.sh" => (format!("{LIB}/initrd.sh"), cpio::FILE | 0o755),
            "initrd/psboot-kernel-initrd.service" => (format!("etc/systemd/system/{UNIT}"), cpio::FILE | 0o644),
            "initrd/initramfs-tools.conf" => ("conf/conf.d/psboot-kernel".into(), cpio::FILE | 0o644),
            p if p == "run" || p.starts_with("run/") => (format!("{LIB}/{p}"), *mode),
            p => return Err(format!("bundle/{p}: not one of its files")),
        };
        tree.insert(to.0, (to.1, b.to_vec()));
    }
    if let Some(p) = &i.psbootctl {
        add_psbootctl(p, i.efi.is_some(), &mut tree)?;
    }
    if let Some(r) = &i.run {
        add(r, TO_RUN, None, &[], &mut tree)?;
    }
    if let Some(u) = &i.updater {
        let b = fs::read(u).map_err(at(u))?;
        tree.insert(format!("{TO_RUN_OWN}/update"), (cpio::FILE | 0o755, b));
    }
    match (&i.image, &i.signer) {
        (Some(image), Some(signer)) => {
            let to = format!("{TO_RUN_OWN}/{SIGNER}");
            tree.insert(to, (cpio::FILE | 0o644, format!("{image} {signer}\n").into_bytes()));
        }
        (None, Some(_)) => return Err("SIGNER without IMAGE".into()),
        _ => {}
    }
    tree.insert(format!("{WANTS}/{UNIT}"), (cpio::LINK | 0o777, format!("../{UNIT}").into_bytes()));
    let system = format!("{TO_RUN}/systemd/system/");
    let files = tree.iter().filter(|(_, (mode, _))| mode & 0o170000 == cpio::FILE);
    let units = files.filter_map(|(p, _)| p.strip_prefix(&system).filter(|n| !n.contains('/')).map(String::from));
    let units: Vec<String> = units.collect();

    fs::create_dir_all(out).map_err(at(out))?;
    let img = out.join(ARCHIVE);
    // Every file root's, as a package's are, and of one time (cpio::write's): the same files make the same archive,
    // which an update then leaves alone.
    pack(&tree.into_iter().map(|(p, (m, b))| (p, m, b)).collect(), &img, LEVEL)?;
    let vmlinuz = out.join(KERNEL);
    fs::copy(&kernel, &vmlinuz).map_err(at(&vmlinuz))?;
    let mut cmdline =
        "# The bundle's firmware before the image's.\nfirmware_class.path=/run/psboot-kernel/firmware\n".to_string();
    if let Some(c) = &i.cmdline {
        cmdline.push_str(&fs::read_to_string(c).map_err(at(c))?);
    }
    let lines = |words: &[String]| words.iter().map(|w| format!("{w}\n")).collect::<String>();
    let esp = out.join(ESP);
    let _ = fs::remove_file(&esp);
    for name in EFI {
        let to = out.join(name);
        let _ = fs::remove_file(&to);
        let Some(from) = i.efi.as_ref().map(|e| if name == EFI[0] { e.clone() } else { e.with_file_name(name) }) else {
            continue;
        };
        if name == EFI[0] || from.is_file() {
            fs::copy(&from, &to).map_err(at(&from))?;
            fs::set_permissions(&to, fs::Permissions::from_mode(0o644)).map_err(at(&to))?;
        }
    }
    let mut written = vec![(out.join(CMDLINE), cmdline), (out.join(RELEASE), format!("{kver}\n"))];
    written.push((out.join(NATIVE), lines(&i.native)));
    written.push((out.join(UNITS), lines(&units)));
    written.push((out.join(FORMAT), format!("{VERSION}\n")));
    if !i.esp.is_empty() {
        written.push((esp, lines(&i.esp)));
    }
    for (p, text) in written {
        fs::write(&p, text).map_err(at(&p))?;
    }
    for f in &i.files {
        let to = out.join(f.file_name().unwrap_or_default());
        fs::copy(f, &to).map_err(at(f))?;
        fs::set_permissions(&to, fs::Permissions::from_mode(0o644)).map_err(at(&to))?;
    }
    names.retain(|f| out.join(f).is_file());
    names.iter().try_for_each(|f| fits(&out.join(f)))?;
    for p in [img, vmlinuz] {
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).map_err(at(&p))?;
    }
    let sums = out.join(SUMS);
    let _ = fs::remove_file(&sums);
    if let Some(image) = &i.image {
        let mut text = format!("# psboot kernel bundle {image}\n");
        for f in names {
            let p = out.join(f);
            let digest = psboot_images::oci::digest(&fs::read(&p).map_err(at(&p))?);
            text.push_str(&format!("{}  {f}\n", digest.trim_start_matches("sha256:")));
        }
        fs::write(&sums, text).map_err(at(&sums))?;
    }
    println!("kernel bundle {kver} in {}", out.display());
    Ok(())
}

/// The unit that puts the bundle's files in /run, and where systemd starts it.
const UNIT: &str = "psboot-kernel-initrd.service";
const WANTS: &str = "etc/systemd/system/sysinit.target.wants";

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// The archive has the modules but the kernel and what is not a module, the firmware with its links out of it
    /// followed, psboot's files with RUN's over them and the updater; the other files say what `native`, `cmdline` and
    /// `esp` say.
    #[test]
    fn a_bundle() {
        let Ok(dir) = scratch() else { return };
        let (m, k) = (dir.join("modules"), dir.join("modules/7.0.1"));
        fs::create_dir_all(k.join("kernel/drivers")).unwrap();
        fs::write(k.join("kernel/drivers/a.ko"), "module").unwrap();
        fs::write(k.join("modules.dep"), "kernel/drivers/a.ko:\n").unwrap();
        fs::write(k.join("vmlinuz"), "kernel").unwrap();
        fs::write(k.join("System.map"), "map").unwrap();
        symlink("/usr/src/linux", k.join("build")).unwrap();
        let (fw, run) = (dir.join("fw"), dir.join("run"));
        fs::create_dir_all(fw.join("amdgpu")).unwrap();
        fs::write(dir.join("blob"), "firmware").unwrap();
        symlink(dir.join("blob"), fw.join("amdgpu/x.bin")).unwrap();
        fs::create_dir_all(fw.join("b")).unwrap();
        fs::write(fw.join("b/y.bin"), "y").unwrap();
        for (target, link) in [("../b/y.bin", "in"), ("../../fw/b/y.bin", "out"), ("../b", "dir"), ("../none", "none")]
        {
            symlink(target, fw.join("amdgpu").join(link)).unwrap();
        }
        fs::create_dir_all(run.join("systemd/system")).unwrap();
        fs::write(run.join("systemd/system/psboot-kernel.service"), "[Unit]\n").unwrap();
        fs::write(dir.join("cmdline"), "# PS5\nconsole=ttyS0\n").unwrap();
        fs::write(dir.join("update"), "#!/bin/sh\n").unwrap();
        fs::write(dir.join("psbootctl"), "ctl").unwrap();
        fs::write(dir.join("psboot-ps5.efi"), "MZ").unwrap();
        fs::write(dir.join("uboot-shim"), "shim").unwrap();
        fs::write(dir.join("packages.toml"), "[a]").unwrap();
        let out = dir.join("out");
        let mut i = Inputs {
            firmware: Some(fw),
            run: Some(run),
            cmdline: Some(dir.join("cmdline")),
            updater: Some(dir.join("update")),
            psbootctl: Some(dir.join("psbootctl")),
            efi: Some(dir.join("psboot-ps5.efi")),
            esp: vec!["vendorfw/firmware.cpio".into()],
            files: vec![dir.join("packages.toml")],
            ..Default::default()
        };
        assert!(make(&m, &out, &i).unwrap_err().starts_with("PSBOOT_BUNDLE_NATIVE"));
        i.signer = Some("https://github.com/a/b/w@main".into());
        i.native = vec!["CONFIG_X86_PS5".into(), "CONFIG_Y".into()];
        if Command::new("zstd").arg("-V").output().is_err() {
            return;
        }
        assert_eq!(make(&m, &out, &i), Err("SIGNER without IMAGE".into()));
        i.image = Some("ghcr.io/a/platform:latest".into());
        make(&m, &out, &i).unwrap();

        let read = |n: &str| fs::read_to_string(out.join(n)).unwrap();
        assert_eq!(read("vmlinuz"), "kernel");
        assert_eq!(read("release"), "7.0.1\n");
        assert_eq!(read("native"), "CONFIG_X86_PS5\nCONFIG_Y\n");
        assert_eq!(read("esp"), "vendorfw/firmware.cpio\n");
        assert!(read("cmdline").contains("firmware_class.path=/run/psboot-kernel/firmware\n# PS5\nconsole=ttyS0\n"));
        assert_eq!((read("psboot.efi"), read("uboot-shim")), ("MZ".into(), "shim".into()));
        for u in ["psboot-bless.service", "psboot-first-user.service", "psboot-kernel-update.timer"] {
            assert!(read("units").lines().any(|l| l == u), "{u} in {}", read("units"));
        }
        assert!(!read("units").contains('/'));
        let sums = read(SUMS);
        assert!(sums.starts_with("# psboot kernel bundle ghcr.io/a/platform:latest\n"));
        let listed: Vec<&str> = sums.lines().skip(1).filter_map(|l| l.split_once("  ").map(|(_, f)| f)).collect();
        assert_eq!(listed, FILES.into_iter().chain(OPTIONAL).chain(["packages.toml"]).collect::<Vec<_>>());
        i.files.push(dir.join("cmdline"));
        assert!(make(&m, &out, &i).unwrap_err().starts_with("PSBOOT_BUNDLE_FILES: "));
        i.files.pop();
        let checked = Command::new("sha256sum").args(["-c", "--quiet", SUMS]).current_dir(&out).status();
        assert!(checked.is_ok_and(|s| s.success()));
        let z = psboot_core::unzstd(&fs::read(out.join(ARCHIVE)).unwrap(), u64::MAX).unwrap();
        let entries = cpio::read(&z).unwrap();
        let get = |n: &str| entries.iter().find(|e| e.name == n).map(|e| (e.mode, e.data));
        let names: Vec<&str> = entries.iter().map(|e| e.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        assert_eq!(get("usr/lib/modules/7.0.1/kernel/drivers/a.ko").unwrap().1, b"module");
        for gone in ["vmlinuz", "System.map", "build"] {
            assert!(get(&format!("usr/lib/modules/7.0.1/{gone}")).is_none(), "{gone}");
        }
        assert_eq!(get("usr/lib/psboot-kernel/firmware/amdgpu/x.bin").unwrap(), (cpio::FILE | 0o644, &b"firmware"[..]));
        let fw = |n: &str| get(&format!("usr/lib/psboot-kernel/firmware/amdgpu/{n}"));
        assert_eq!(fw("in").unwrap(), (cpio::LINK | 0o777, &b"../b/y.bin"[..]));
        assert_eq!(fw("out").unwrap(), (cpio::FILE | 0o644, &b"y"[..]));
        assert_eq!(fw("dir/y.bin").unwrap(), (cpio::FILE | 0o644, &b"y"[..]));
        assert!(fw("none").is_none());
        let unit = get("usr/lib/psboot-kernel/run/systemd/system/psboot-kernel.service").unwrap();
        assert_eq!(unit.1, b"[Unit]\n");
        // What is off until somebody enables it is wanted by nothing, on a first boot either.
        let systemd = "usr/lib/psboot-kernel/run/systemd";
        let presets = get(&format!("{systemd}/system-preset/50-psboot.preset")).unwrap().1;
        for off in ["psboot-kernel-update.timer", "bootc-fetch-updates.timer"] {
            assert!(get(&format!("{systemd}/system/{off}")).is_some());
            assert!(get(&format!("{systemd}/system/timers.target.wants/{off}")).is_none());
            assert!(String::from_utf8_lossy(presets).contains(&format!("disable {off}\n")));
        }
        let wants = get("usr/lib/psboot-kernel/run/systemd/system/sysinit.target.wants/psboot-kernel.service");
        assert_eq!(wants.unwrap(), (cpio::LINK | 0o777, &b"../psboot-kernel.service"[..]));
        let (hook, wants) = ("psboot-kernel-hook.service", format!("{systemd}/system/multi-user.target.wants"));
        let unit = String::from_utf8_lossy(get(&format!("{systemd}/system/{hook}")).unwrap().1);
        assert!(unit.contains("\nExecCondition=/bin/sh /run/psboot-kernel/came-up.sh\n"), "{unit}");
        assert!(unit.contains(&format!("/var/{DIR}/{} good /'\n", psboot_formats::kernel_bundle::HOOK)), "{unit}");
        assert_eq!(get(&format!("{wants}/{hook}")).unwrap().1, format!("../{hook}").as_bytes());
        // psbootctl's units run the bundle's, on the psboot.efi in /var.
        assert_eq!(
            get("usr/lib/psboot-kernel/run/psboot-kernel/bin/psbootctl").unwrap(),
            (cpio::FILE | 0o755, &b"ctl"[..])
        );
        let system = "usr/lib/psboot-kernel/run/systemd/system";
        for (p, mode, _) in PSBOOTCTL_UNITS.iter().filter(|(_, m, _)| m & 0o170000 == cpio::FILE) {
            let (got, b) = get(&format!("{system}/{p}")).unwrap();
            let b = String::from_utf8_lossy(b);
            let runs = !p.ends_with(".service") || b.contains("ExecStart=/run/psboot-kernel/bin/psbootctl ");
            assert!(got == *mode && runs && !b.contains("=/usr/"), "{b}");
        }
        // Ubuntu's two units after boot-complete.target, out of the cycle with psboot-health.service.
        for u in ["grub2-common", "grub-initrd-fallback"] {
            let conf = get(&format!("{system}/{u}.service.d/psboot.conf")).unwrap();
            assert!(String::from_utf8_lossy(conf.1).contains("\nDefaultDependencies=no\n"));
        }
        let update = String::from_utf8_lossy(get(&format!("{system}/psboot-update.service")).unwrap().1).into_owned();
        assert!(update.contains("\nConditionPathExists=/var/lib/psboot/kernel/psboot.efi\n"), "{update}");
        let when = get(&format!("{system}/psboot-update.service.d/10-bundle.conf")).unwrap().1;
        assert!(String::from_utf8_lossy(when).contains("\nExecCondition=/bin/sh /run/psboot-kernel/came-up.sh\n"));
        let requires = get(&format!("{system}/boot-complete.target.requires/psboot-health.service")).unwrap();
        assert_eq!(requires, (cpio::LINK | 0o777, &b"../psboot-health.service"[..]));
        // Where psboot adds the digests of the bundle it boots.
        let run = format!("{}/psboot-kernel", psboot_formats::kernel_bundle::TO_RUN);
        assert_eq!(get(&run).unwrap().0 & 0o170000, cpio::DIR);
        assert_eq!(get("usr/lib/psboot-kernel/run/psboot-kernel/update").unwrap().0, cpio::FILE | 0o755);
        let signer = get("usr/lib/psboot-kernel/run/psboot-kernel/signer").unwrap().1;
        assert_eq!(signer, b"ghcr.io/a/platform:latest https://github.com/a/b/w@main\n");
        assert_eq!(get("usr/lib/psboot-kernel/initrd.sh").unwrap().0, cpio::FILE | 0o755);
        // What a unit runs of the bundle's scripts is there.
        let run = |n: &str| get(&format!("usr/lib/psboot-kernel/run/{n}"));
        for (_, mode, b) in BUNDLE.iter().filter(|(p, ..)| p.starts_with("run/systemd/")) {
            let text = if mode & 0o170000 == cpio::FILE { String::from_utf8_lossy(b) } else { "".into() };
            for s in text.lines().filter_map(|l| l.split_once("=/bin/sh /run/").or(l.split_once("=-/bin/sh /run/"))) {
                assert!(run(s.1).is_some(), "{}", s.1);
            }
        }
        assert_eq!(get("etc/systemd/system/psboot-kernel-initrd.service").unwrap().0, cpio::FILE | 0o644);
        let link = get("etc/systemd/system/sysinit.target.wants/psboot-kernel-initrd.service").unwrap();
        assert_eq!(link.1, b"../psboot-kernel-initrd.service");
        assert_eq!(get("conf/conf.d/psboot-kernel").unwrap().0, cpio::FILE | 0o644);
        assert!(entries.iter().all(|e| !e.name.starts_with('/') && !e.name.contains("..")));

        // Without psboot, nothing that puts one on the ESP; without psbootctl, none of its units.
        i.efi = None;
        make(&m, &out, &i).unwrap();
        assert!(!out.join("psboot.efi").exists() && !out.join("uboot-shim").exists());
        assert!(read("units").contains("psboot-bless.service\n") && !read("units").contains("psboot-update.service"));
        i.psbootctl = None;
        make(&m, &out, &i).unwrap();
        assert!(!read("units").contains("psboot-bless.service"));
    }

    /// psboot goes on the ESP only from the bundle that runs, once it is good.
    #[test]
    fn the_bundle_a_system_came_up_on() {
        let dir = scratch().unwrap();
        let (r, d) = (dir.join("run"), dir.join("kernel"));
        for p in [&r, &d] {
            fs::create_dir_all(p).unwrap();
        }
        let sh = Path::new(env!("CARGO_MANIFEST_DIR")).join("bundle/run/psboot-kernel/came-up.sh");
        let up = || Command::new("sh").arg(&sh).args([&r, &d]).stderr(std::process::Stdio::null()).status().unwrap();
        let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap();
        // The digests of the bundle that runs, of the one in /var, its tries and its release.
        for (runs, there, tries, kernel, want) in [
            (Some("a"), Some("a"), Some("good"), "", true),
            (Some("a"), Some("a"), Some("1"), "", false),
            (Some("a"), Some("a"), None, "", false),
            (Some("a"), Some("b"), Some("good"), "", false),
            (Some("a"), None, None, &*release, false),
            (None, Some("a"), None, &*release, true),
            (None, Some("a"), None, "none", false),
        ] {
            for (p, text) in [(r.join("digests"), runs), (d.join("digests"), there), (d.join("tries"), tries)] {
                let _ = fs::remove_file(&p);
                text.map(|t| fs::write(&p, format!("{t}\n")).unwrap());
            }
            fs::write(d.join("release"), kernel).unwrap();
            assert_eq!(up().success(), want, "{runs:?} {there:?} {tries:?} {kernel}");
        }
    }

    /// A module that modules.dep does not name needs depmod; a link and what is not a module do not.
    #[test]
    fn modules_indexed() {
        let file = |b: &str| (cpio::FILE | 0o644, b.as_bytes().to_vec());
        let mut tree = Tree::from([("m/7/kernel/a.ko.xz".into(), file("")), ("m/7/modules.order".into(), file(""))]);
        assert!(!indexed(&tree, "m/7"));
        tree.insert("m/7/modules.dep".into(), file(""));
        assert!(!indexed(&tree, "m/7"));
        tree.insert("m/7/modules.dep".into(), file("kernel/a.ko.xz: kernel/b.ko.xz\n"));
        tree.insert("m/7/weak-updates/a.ko.xz".into(), (cpio::LINK | 0o777, b"../kernel/a.ko.xz".to_vec()));
        assert!(indexed(&tree, "m/7"));
        tree.insert("m/7/kernel/b.ko.xz".into(), file(""));
        assert!(!indexed(&tree, "m/7"));
    }

    /// A file of the most a bundle's may have, and one of a byte more.
    #[test]
    fn a_file_too_large() {
        let dir = scratch().unwrap();
        let p = dir.join("bundle.img");
        let sized = |n| fs::File::create(&p).and_then(|f| f.set_len(n)).unwrap();
        sized(FILE_MAX);
        assert_eq!(fits(&p), Ok(()));
        sized(FILE_MAX + 1);
        assert!(fits(&p).unwrap_err().contains("bundle.img: 268435457 bytes"));
    }

    /// One kernel's modules, and a kernel.
    #[test]
    fn one_kernel() {
        let dir = scratch().unwrap();
        let i = Inputs { native: vec!["CONFIG_X".into()], ..Default::default() };
        assert!(make(&dir, &dir.join("out"), &i).unwrap_err().starts_with("expected one kernel"));
        fs::create_dir_all(dir.join("m/7.0.1")).unwrap();
        assert!(make(&dir.join("m"), &dir.join("out"), &i).unwrap_err().starts_with("no kernel"));
        // A bzImage of another release than the modules'.
        let mut k = vec![0; 0x400];
        k[0x202..0x206].copy_from_slice(b"HdrS");
        k[0x20f] = 1;
        k[0x300..0x306].copy_from_slice(b"6.9.1 ");
        fs::write(dir.join("m/7.0.1/vmlinuz"), k).unwrap();
        let e = make(&dir.join("m"), &dir.join("out"), &i).unwrap_err();
        assert!(e.ends_with("the kernel is 6.9.1, the modules are 7.0.1's"), "{e}");
    }
}
