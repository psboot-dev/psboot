//! `install` makes the file systems and runs `bootc install to-filesystem`. bootc's backends and the file systems a
//! root can have are here too.
use crate::shared::{self, Bootctl};
use crate::sys::{Res, live_env, log, ok, output, platform, probe, run};
use std::fs;
use std::path::Path;
use std::str::FromStr;

/// Where the root stays mounted, writable, when the method is done. The installer labels it there.
pub const TARGET: &str = "/target";
/// The installed system's tree, written when the method is done.
pub const TREE: &str = "/run/psboot-install/tree";
/// boot-efi.mount's mount point. The install makes it because /boot is read-only once the system is booted.
pub const EFI_MOUNT: &str = "boot/efi";
/// The ESP's GPT partition type.
const ESP_TYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Ostree,
    Composefs,
}

impl Backend {
    pub const ALL: [Backend; 2] = [Backend::Ostree, Backend::Composefs];

    pub fn name(self) -> &'static str {
        match self {
            Backend::Ostree => "ostree",
            Backend::Composefs => "composefs",
        }
    }
}

impl FromStr for Backend {
    type Err = String;

    fn from_str(name: &str) -> Res<Backend> {
        Backend::ALL
            .into_iter()
            .find(|b| b.name() == name)
            .ok_or_else(|| format!("backend {name}: ostree or composefs"))
    }
}

pub struct Filesystem {
    pub name: &'static str,
    /// mkfs.<name>'s options: overwrite whatever is there, and for ext4 fs-verity, which composefs wants, and 1% of
    /// the blocks reserved for root, not 5%.
    pub mkfs: &'static [&'static str],
    pub mount_options: &'static str,
    /// Kernel arguments that mount the root with mount_options.
    pub kargs: &'static [&'static str],
}

pub static EXT4: Filesystem =
    Filesystem { name: "ext4", mkfs: &["-F", "-O", "verity", "-m", "1"], mount_options: "defaults", kargs: &[] };
static BTRFS: Filesystem = Filesystem {
    name: "btrfs",
    mkfs: &["-f"],
    mount_options: "compress=zstd:1",
    kargs: &["rootflags=compress=zstd:1"],
};
static XFS: Filesystem = Filesystem { name: "xfs", mkfs: &["-f"], mount_options: "defaults", kargs: &[] };

impl Filesystem {
    pub fn named(name: &str) -> Res<&'static Filesystem> {
        [&EXT4, &BTRFS, &XFS]
            .into_iter()
            .find(|f| f.name == name)
            .ok_or_else(|| format!("filesystem {name}: ext4, btrfs or xfs"))
    }
}

/// What each backend needs of an image, as the contract's `backends` prints it. bootc's bootctl takes systemd-boot from
/// the image, but with a shared ESP it installs none ([`shared`]).
pub fn backends(shared_esp: bool) -> String {
    let systemd_boot = "composefs usr/lib/systemd/boot/efi/systemd-boot*.efi systemd-boot\n";
    format!(
        "ostree\n{}composefs initramfs:usr/lib/bootc/initramfs-setup bootc's initramfs-setup, which mounts the root\n",
        if shared_esp { "" } else { systemd_boot }
    )
}

pub struct Install<'a> {
    /// What the installed system follows: a registry's image.
    pub image: &'a str,
    /// The OCI image layout that the image is installed from ([`oci_dir`]). None means the registry.
    pub source: Option<&'a str>,
    pub part: &'a str,
    pub esp: Option<&'a str>,
    /// An ESP that keeps the platform's loader, for composefs's kernels and entries beside it ([`shared`]).
    pub shared_esp: Option<&'a str>,
    pub fs: &'static Filesystem,
    pub backend: Backend,
    /// More arguments for bootc install.
    pub args: &'a [String],
}

/// composefs's boot files go to the ESP bootc takes for a root on `part`: with that backend it must be `esp`.
pub fn check_esp(part: &str, esp: &str, backend: Backend) -> Res {
    if backend == Backend::Composefs {
        platform(&["devices", part])?;
        bootc_takes(part, esp, false)?;
    }
    Ok(())
}

/// Makes a FAT file system on `esp`, the ESP of a root on `part`, once [`check_esp`] has passed it.
pub fn mkfs_esp(part: &str, esp: &str, backend: Backend) -> Res {
    check_esp(part, esp, backend)?;
    log(&format!("making a FAT file system on {esp}, the ESP"));
    run("mkfs.vfat", &["-F", "32", esp])
}

/// Mounts part at [`TARGET`].
pub fn mount_target(part: &str, fs: &Filesystem) -> Res {
    fs::create_dir_all(TARGET).map_err(|e| format!("{TARGET}: {e}"))?;
    run("mount", &["-t", fs.name, "-o", fs.mount_options, part, TARGET])
}

/// Mounts the composefs install's deployment read-only at d.
pub fn mount_deployment(d: &str) -> Res {
    fs::create_dir_all(d).map_err(|e| format!("{d}: {e}"))?;
    run("bootc", &["install", "mount", &format!("--sysroot={TARGET}"), "--latest", "--read-only", d])
}

pub fn write_tree(tree: &str) -> Res {
    let dir = Path::new(TREE).parent().unwrap();
    fs::create_dir_all(dir).and_then(|_| fs::write(TREE, tree)).map_err(|e| format!("{TREE}: {e}"))
}

pub fn install(i: &Install) -> Res {
    if let Some(esp) = i.esp {
        mkfs_esp(i.part, esp, i.backend)?;
    }
    let kept = i.shared_esp.map(shared::before).transpose()?;
    let made = root(i);
    match &kept {
        Some(kept) => kept.after(made)?,
        None => made?,
    }
    // bootc leaves the root read-only, and the installer labels it.
    run("mount", &["-o", "remount,rw", TARGET])?;
    let tree = match i.backend {
        Backend::Composefs => {
            let d = "/deployment";
            mount_deployment(d)?;
            d.to_string()
        }
        Backend::Ostree => {
            has_entry(Path::new(TARGET))?;
            let efi = Path::new(TARGET).join(EFI_MOUNT);
            fs::create_dir_all(&efi).map_err(|e| format!("{}: {e}", efi.display()))?;
            TARGET.to_string()
        }
    };
    write_tree(&tree)
}

/// Makes the root's file system, mounts it at [`TARGET`] and runs bootc's install onto it.
fn root(i: &Install) -> Res {
    log(&format!("making a {} file system on {}", i.fs.name, i.part));
    run(&format!("mkfs.{}", i.fs.name), &[i.fs.mkfs, &[i.part]].concat())?;
    // udev handles the new file system's change events before bootc looks at it.
    ok("udevadm", &["settle", "--timeout=10"]);
    mount_target(i.part, i.fs)?;
    deploy(i)
}

/// Checks that bootc wrote a boot entry in the ostree root's /boot. The loader boots the root by that entry.
fn has_entry(root: &Path) -> Res {
    let dir = root.join("boot/loader/entries");
    let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
    match entries.filter(|e| e.path().extension().is_some_and(|x| x == "conf")).count() {
        0 => Err(format!("bootc wrote no boot entry in {}", dir.display())),
        _ => Ok(()),
    }
}

/// Runs `bootc install to-filesystem` onto the root mounted at [`TARGET`].
pub fn deploy(i: &Install) -> Res {
    // bootc finds the ESP with lsblk, which reads udev's database. The platform writes that database where udev
    // cannot read the partition table, or where the database must show a shared ESP as its disk's only one.
    match i.shared_esp {
        Some(esp) => {
            platform(&["devices", i.part, esp])?;
            bootc_takes(i.part, esp, true)?;
        }
        None => platform(&["devices", i.part])?,
    }
    let bootctl = i.shared_esp.map(|_| Bootctl::new()).transpose()?;
    let path = bootctl.as_ref().map(Bootctl::path);
    let how = match i.source {
        Some(dir) => format!("of {} from {dir}, fetching nothing,", i.image),
        None => format!("from {}; the download goes straight", i.image),
    };
    log(&format!("bootc install to-filesystem {how} onto {}", i.part));
    let (source, target_ref) =
        (format!("--source-imgref={}", source_imgref(i)), format!("--target-imgref={}", i.image));
    let spec = root_mount_spec(&probe(i.part)?.1);
    let mut args = vec!["install", "to-filesystem", &source, &target_ref, &spec, "--skip-fetch-check"];
    args.extend(backend_args(i.backend));
    args.extend(i.fs.kargs.iter().flat_map(|k| ["--karg", k]));
    let esp = match i.backend {
        Backend::Composefs if !mounts(i.args, BOOT) => Some(esp_mount(&probe(&bootc_esp(i.part)?)?.1, BOOT)),
        Backend::Ostree if !mounts(i.args, BOOT_EFI) => ostree_esp(i.part).map(|uuid| esp_mount(&uuid, BOOT_EFI)),
        _ => None,
    };
    args.extend(esp.iter().flat_map(|k| ["--karg", k.as_str()]));
    args.extend(i.args.iter().map(String::as_str));
    args.push(TARGET);
    // On an SELinux host where bootc still cannot enter install_t, bootc installs in permissive mode.
    let mut env = vec![("BOOTC_SETENFORCE0_FALLBACK", "1")];
    env.extend(path.as_deref().map(|p| ("PATH", p)));
    live_env("bootc", &args, &env)
}

/// The ESPs on the disk of `part` as bootc finds them, in its order: the partitions lsblk lists with an ESP's type,
/// which it reads from udev's database, else (no database) blkid's.
fn esps_on(part: &str) -> Res<Vec<String>> {
    let disk = output("lsblk", &["-ndo", "PKNAME", part])?;
    let disk = format!("/dev/{}", disk.trim());
    let listed = output("lsblk", &["-rnpo", "NAME,PARTTYPE", &disk])?;
    let udev = Path::new("/run/udev/data").exists();
    let blkid = |dev: &str| {
        let t = output("blkid", &["-p", "-o", "value", "-s", "PART_ENTRY_TYPE", dev]);
        t.ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
    };
    Ok(esps_in(&listed, &disk, &|dev| if udev { None } else { blkid(dev) }))
}

/// The ESPs in the lines of `lsblk -rnpo NAME,PARTTYPE DISK`. `probe` gives a partition's type where lsblk has none.
fn esps_in(listed: &str, disk: &str, probe: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut esps = vec![];
    for l in listed.lines() {
        let mut w = l.split_whitespace();
        let Some(dev) = w.next().filter(|d| *d != disk) else { continue };
        let kind = w.next().map(String::from).or_else(|| probe(dev));
        if kind.is_some_and(|k| k.eq_ignore_ascii_case(ESP_TYPE)) {
            esps.push(dev.to_string());
        }
    }
    esps
}

/// Checks that the ESP bootc takes, the first on the root's disk, is `esp`, and with `only` that it is the disk's only
/// one. bootc then never writes to another system's ESP.
fn bootc_takes(part: &str, esp: &str, only: bool) -> Res {
    let canon = |d: &str| fs::canonicalize(d).map_or_else(|_| d.to_string(), |p| p.to_string_lossy().into_owned());
    let esps: Vec<String> = esps_on(part)?.iter().map(|d| canon(d)).collect();
    match takes(&esps, &canon(esp), only) {
        true => Ok(()),
        false => Err(format!(
            "bootc would not take {esp} for the ESP: the ESPs on the disk of {part} are {}; not installing",
            if esps.is_empty() { "none".into() } else { esps.join(", ") }
        )),
    }
}

/// Whether bootc, which takes the first of `esps`, takes `esp`, and with `only` whether it is the only one.
fn takes(esps: &[String], esp: &str, only: bool) -> bool {
    esps.first().is_some_and(|e| e == esp) && (!only || esps.len() == 1)
}

/// The ESP bootc puts composefs's boot files on: the first on the root's disk that lsblk lists.
fn bootc_esp(part: &str) -> Res<String> {
    esps_on(part)?.into_iter().next().ok_or_else(|| format!("no ESP on the disk of {part} for composefs's boot files"))
}

/// The ESP an ostree install mounts on /boot/efi, by its file system's UUID: its disk's only one, which ostree's bootc
/// does not choose. None where the disk has none, or several (another system's may be first), or it has no FAT yet.
fn ostree_esp(part: &str) -> Option<String> {
    let esps = esps_on(part).inspect_err(|e| log(&format!("no ESP for /boot/efi: {e}"))).ok()?;
    let [esp] = &esps[..] else {
        if !esps.is_empty() {
            log(&format!("nothing on /boot/efi: the disk of {part} has the ESPs {}", esps.join(", ")));
        }
        return None;
    };
    match probe(esp) {
        Ok((kind, uuid)) if kind == "vfat" => Some(uuid),
        _ => {
            log(&format!("nothing on /boot/efi: {esp} has no FAT"));
            None
        }
    }
}

/// Where the installed system mounts its ESP: composefs's on its image's empty /boot, where bootc and bootctl look for
/// the boot entries; ostree's on /boot/efi, where psbootctl updates the platform's loader.
const BOOT: &str = "/boot";
const BOOT_EFI: &str = "/boot/efi";

/// The kernel argument that mounts the ESP with the file system UUID `esp_uuid` on `at`, as the boot loader no longer
/// does. systemd-gpt-auto-generator would mount it, but on a composefs root that root= names it finds no disk under
/// the overlay and mounts nothing; on a Mac it would also take the disk's first ESP, which need not be this one. bootc
/// carries the argument into every later entry, as it does its own systemd.mount-extra= for a separate /boot.
fn esp_mount(esp_uuid: &str, at: &str) -> String {
    format!(
        "systemd.mount-extra=UUID={esp_uuid}:{at}:vfat:umask=0077,shortname=winnt,nofail,x-systemd.device-timeout=30s"
    )
}

/// The kernel argument that mounts the file system on the partition `home` on /var/home, which /home is in every bootc
/// image: read from the command line, it is carried into every later deployment.
pub fn home_mount(home: &str) -> Res<String> {
    let (kind, uuid) = probe(home)?;
    let fs = Filesystem::named(&kind).map_err(|e| format!("{home}, for /home: {e}"))?;
    Ok(home_karg(fs, &uuid))
}

/// systemd splits the argument at its colons and then reads escapes.
fn home_karg(fs: &Filesystem, uuid: &str) -> String {
    format!("systemd.mount-extra=UUID={uuid}:/var/home:{}:{}", fs.name, fs.mount_options.replace(':', "\\x3a"))
}

/// Whether the arguments for bootc already mount something on `at`: convert's from the old install, say.
fn mounts(args: &[String], at: &str) -> bool {
    args.iter()
        .filter_map(|a| a.strip_prefix("--karg=").unwrap_or(a).strip_prefix("systemd.mount-extra="))
        .any(|m| m.split(':').nth(1) == Some(at))
}

/// The root= of every entry bootc writes: the file system's UUID, which needs no partition table that udev can read.
/// The method names it because an image's install config would win over bootc's default (the UUID findmnt finds),
/// and newer bootc writes no root= at all for systemd-boot (discoverable partitions).
fn root_mount_spec(uuid: &str) -> String {
    format!("--root-mount-spec=UUID={uuid}")
}

/// bootc's source, in containers-image's syntax: the registry's image, or the OCI image layout's only image.
fn source_imgref(i: &Install) -> String {
    match i.source {
        Some(dir) => format!("oci:{dir}"),
        None => format!("registry:{}", i.image),
    }
}

/// `--source oci:DIR`'s DIR: an absolute path without a colon, which containers-image would take for the image's
/// name in the layout (`org.opencontainers.image.ref.name`); without one it takes the layout's only image.
pub fn oci_dir(source: &str) -> Res<&str> {
    match source.strip_prefix("oci:") {
        Some(dir) if dir.starts_with('/') && !dir.contains(':') => Ok(dir),
        _ => Err(format!("--source {source}: oci:DIR, DIR an absolute path without a colon")),
    }
}

/// Checks that dir holds an OCI image layout before anything is written. containers-image refuses a layout that
/// holds several images.
pub fn has_layout(dir: &str) -> Res {
    match Path::new(dir).join("index.json").is_file() {
        true => Ok(()),
        false => Err(format!("{dir}: no OCI image layout (no index.json)")),
    }
}

/// composefs puts kernels and entries on the ESP on the root's disk, for systemd-boot, which the platform's loader may
/// stand in for. ostree puts its entries in the root's /boot.
fn backend_args(backend: Backend) -> &'static [&'static str] {
    match backend {
        Backend::Composefs => &["--composefs-backend", "--bootloader=systemd", "--generic-image"],
        Backend::Ostree => &["--bootloader=none"],
    }
}

/// The registry image an ostree origin's container-image-reference pulls: ostree-rs-ext's
/// `<signature policy>:<transport>:<image>`, without the first two.
pub fn image_ref(origin: &str) -> Option<String> {
    // composefs's origin writes `key = value`.
    let r = origin.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == "container-image-reference").then_some(v.trim())
    })?;
    let (policy, rest) = r.split_once(':')?;
    let image = match policy {
        "ostree-unverified-registry" => Some(rest),
        "ostree-remote-registry" => rest.split_once(':').map(|(_, i)| i),
        "ostree-unverified-image" | "ostree-image-signed" => from_registry(rest),
        "ostree-remote-image" => rest.split_once(':').and_then(|(_, i)| from_registry(i)),
        _ => from_registry(r),
    };
    image.filter(|i| !i.is_empty()).map(String::from)
}

/// The image of a registry transport's reference; none for the other transports (oci:, containers-storage:).
fn from_registry(r: &str) -> Option<&str> {
    r.strip_prefix("registry:").or_else(|| r.strip_prefix("docker://"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_refs() {
        let o = |v: &str| image_ref(&format!("[origin]\ncontainer-image-reference={v}\n"));
        assert_eq!(o("ostree-unverified-registry:ghcr.io/a/b:latest").as_deref(), Some("ghcr.io/a/b:latest"));
        assert_eq!(o("ostree-unverified-image:docker://ghcr.io/a/b").as_deref(), Some("ghcr.io/a/b"));
        assert_eq!(o("ostree-unverified-image:registry:ghcr.io/a/b").as_deref(), Some("ghcr.io/a/b"));
        assert_eq!(o("ostree-image-signed:docker://quay.io/x:1").as_deref(), Some("quay.io/x:1"));
        assert_eq!(o("ostree-remote-registry:fedora:quay.io/x").as_deref(), Some("quay.io/x"));
        assert_eq!(o("ostree-remote-image:fedora:registry:quay.io/x").as_deref(), Some("quay.io/x"));
        assert_eq!(o("ostree-unverified-image:oci:/tmp/x"), None);
        assert_eq!(o("ostree-unverified-registry:"), None);
        assert_eq!(image_ref("[origin]\nrefspec=fedora:fedora/x\n"), None);
        let spaced = "[origin]\ncontainer-image-reference = ostree-unverified-image:docker://ghcr.io/a/b\n";
        assert_eq!(image_ref(spaced).as_deref(), Some("ghcr.io/a/b"));
    }

    #[test]
    fn entries() {
        let t = std::env::temp_dir().join(format!("psboot-method-entries-{}", std::process::id()));
        let dir = t.join("boot/loader/entries");
        assert!(has_entry(&t).unwrap_err().starts_with("bootc wrote no boot entry"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("README"), "").unwrap();
        assert!(has_entry(&t).is_err());
        fs::write(dir.join("ostree-1.conf"), "title x\n").unwrap();
        assert_eq!(has_entry(&t), Ok(()));
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn sources() {
        assert_eq!(oci_dir("oci:/run/psboot-install/source"), Ok("/run/psboot-install/source"));
        for bad in ["oci:/a/b:latest", "oci:rel", "oci:", "registry:ghcr.io/a/b", "/a/b", "oci-archive:/a.tar"] {
            assert_eq!(oci_dir(bad), Err(format!("--source {bad}: oci:DIR, DIR an absolute path without a colon")));
        }
        let mut i = Install {
            image: "ghcr.io/a/ps5-b:stable",
            source: None,
            part: "/dev/p",
            esp: None,
            shared_esp: None,
            fs: &EXT4,
            backend: Backend::Ostree,
            args: &[],
        };
        assert_eq!(source_imgref(&i), "registry:ghcr.io/a/ps5-b:stable");
        i.source = Some("/run/s");
        assert_eq!(source_imgref(&i), "oci:/run/s");
    }

    #[test]
    fn esps() {
        let listed = "/dev/sda \n/dev/sda1 c12a7328-f81f-11d2-ba4b-00a0c93ec93b\n/dev/sda2\n\
                      /dev/sda3 C12A7328-F81F-11D2-BA4B-00A0C93EC93B\n/dev/sda4 b921b045-1df0-41c3-af44-4c6f280d3fae\n";
        let none = |_: &str| None;
        assert_eq!(esps_in(listed, "/dev/sda", &none), ["/dev/sda1", "/dev/sda3"]);
        // No type from lsblk: blkid's, where there is no udev database.
        let blkid = |d: &str| (d == "/dev/sda2").then(|| ESP_TYPE.to_string());
        assert_eq!(esps_in(listed, "/dev/sda", &blkid), ["/dev/sda1", "/dev/sda2", "/dev/sda3"]);
        assert!(esps_in("/dev/sda\n", "/dev/sda", &none).is_empty());
    }

    #[test]
    fn taken() {
        let two = ["/dev/sda1".to_string(), "/dev/sda3".to_string()];
        assert!(takes(&two, "/dev/sda1", false));
        assert!(!takes(&two, "/dev/sda3", false));
        assert!(!takes(&two, "/dev/sda1", true));
        assert!(takes(&two[..1], "/dev/sda1", true));
        assert!(!takes(&[], "/dev/sda1", false));
    }

    #[test]
    fn esp_mounts() {
        assert_eq!(
            esp_mount("ABCD-1234", BOOT),
            "systemd.mount-extra=UUID=ABCD-1234:/boot:vfat:umask=0077,shortname=winnt,nofail,x-systemd.device-timeout=30s"
        );
        assert_eq!(
            esp_mount("ABCD-1234", BOOT_EFI),
            "systemd.mount-extra=UUID=ABCD-1234:/boot/efi:vfat:umask=0077,shortname=winnt,nofail,x-systemd.device-timeout=30s"
        );
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(mounts(&args(&["--karg", &esp_mount("ABCD-1234", BOOT)]), BOOT));
        assert!(!mounts(&args(&["--karg", &esp_mount("ABCD-1234", BOOT)]), BOOT_EFI));
        assert!(mounts(&args(&["--karg=quiet", "--karg=systemd.mount-extra=LABEL=b:/boot:ext4"]), BOOT));
        assert!(!mounts(&args(&["--karg", "systemd.mount-extra=UUID=x:/boot/efi:vfat"]), BOOT));
        assert!(mounts(&args(&["--karg", "systemd.mount-extra=UUID=x:/boot/efi:vfat"]), BOOT_EFI));
        assert!(!mounts(&args(&["--karg", "systemd.mount-extra=PARTLABEL=home:/var/home:ext4", "quiet"]), BOOT));
    }

    #[test]
    fn homes_argument() {
        let karg = |fs| home_karg(Filesystem::named(fs).unwrap(), "ab");
        assert_eq!(karg("ext4"), "systemd.mount-extra=UUID=ab:/var/home:ext4:defaults");
        assert_eq!(karg("btrfs"), r"systemd.mount-extra=UUID=ab:/var/home:btrfs:compress=zstd\x3a1");
        for fs in ["ext4", "btrfs", "xfs"] {
            assert_eq!(karg(fs).matches(':').count(), 3, "{fs}");
            assert!(!mounts(&["--karg".into(), karg(fs)], BOOT));
        }
    }

    #[test]
    fn root_mount_specs() {
        let uuid = "2a527c94-8e2c-4bb8-b908-4523641de005";
        assert_eq!(root_mount_spec(uuid), format!("--root-mount-spec=UUID={uuid}"));
    }

    #[test]
    fn names() {
        assert_eq!(Filesystem::named("btrfs").map(|f| f.name), Ok("btrfs"));
        assert_eq!(Filesystem::named("zfs").err().as_deref(), Some("filesystem zfs: ext4, btrfs or xfs"));
        assert_eq!("composefs".parse(), Ok(Backend::Composefs));
        assert_eq!("x".parse::<Backend>().err().as_deref(), Some("backend x: ostree or composefs"));
    }
}
