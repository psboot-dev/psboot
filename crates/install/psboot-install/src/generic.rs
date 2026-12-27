//! A platform whose targets are `target=free` ([`crate::free`]) and `part` ([`crate::chosen`]), for psboot-install:
//! what it updates from and its kernel bundle in the config a platform's build puts in psboot's initramfs
//! ([`psboot_images::installer::CONF`]), if any. No boot files, no Wi-Fi handed over, no drives for the method, no progress page. Its program ([`COMMANDS`]) is
//! psboot-install's, whose command line removes and repairs what an install in free space wrote.
use crate::Res;
use crate::chosen::Chosen;
use crate::free::Free;
use crate::partition::Ordinary;
use crate::platform::{Bundle, Drive, Names, Platform};
use crate::program::{Args, Program, as_root, usage_error};
use crate::target::Target;
use psboot_images::installer::{COMMAND, CONF, FREE, KERNEL, NATIVE, PART, SIGNER, UPDATE, VARIANTS, Words};
use psboot_images::settings::{self, get};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::OnceLock;

pub struct Generic;

pub static GENERIC: Generic = Generic;

static NAMES: Names = Names {
    words: Words::OWN,
    installer: COMMAND,
    settings: "psboot-install.conf",
    time: "psboot-install.time",
    // The progress page's, which this platform does not serve.
    title: "",
    restart_into: "",
    store_again: "psboot-install store, or psboot's \"Download to a USB drive\"",
    store_users: "psboot-install and psboot's Install from bootc",
};
/// The config's update source ([`psboot_images::installer::update`]), or why it has none.
static SOURCE: OnceLock<Res<String>> = OnceLock::new();
/// The config's kernel bundle ([`KERNEL`], [`NATIVE`]).
static BUNDLE: OnceLock<Option<Bundle>> = OnceLock::new();
/// The others ([`VARIANTS`]).
static OTHERS: OnceLock<Vec<(String, String)>> = OnceLock::new();
/// Who signs them ([`SIGNER`]).
static SIGNED_BY: OnceLock<Option<String>> = OnceLock::new();

/// The config at `path`, before the platform is set.
pub fn load(path: &Path) -> Res {
    let conf = match std::fs::read_to_string(path) {
        Err(e) if e.kind() == ErrorKind::NotFound && path == Path::new("/").join(CONF) => String::new(),
        r => r.map_err(|e| format!("{}: {e}", path.display()))?,
    };
    let _ = SOURCE.set(update_from(&conf).map_err(|e| format!("{}: {e}", path.display())));
    let _ = BUNDLE.set(bundle_from(&conf));
    let _ = OTHERS.set(variants_from(&conf).map_err(|e| format!("{}: {e}", path.display()))?);
    let _ = SIGNED_BY.set(get(&conf, SIGNER).map(String::from));
    Ok(())
}

/// The update source the config `conf` names.
pub fn update_from(conf: &str) -> Res<String> {
    let url = psboot_images::installer::update(conf)?;
    url.map(String::from).ok_or_else(|| format!("no {UPDATE}= in the installer's config: this platform has no update"))
}

/// The kernel bundle the config `conf` names.
pub fn bundle_from(conf: &str) -> Option<Bundle> {
    Some(Bundle { image: get(conf, KERNEL)?.into(), native: get(conf, NATIVE).map(String::from) })
}

/// The other bundles the config `conf` names: (condition, artifact).
fn variants_from(conf: &str) -> Res<Vec<(String, String)>> {
    let words: Vec<&str> = get(conf, VARIANTS).unwrap_or_default().split_whitespace().collect();
    words
        .chunks(2)
        .map(|c| match c {
            [condition, image] if crate::variant::valid(condition) => Ok((condition.to_string(), image.to_string())),
            _ => Err(format!("{VARIANTS}={}: not pairs of a condition and an artifact", words.join(" "))),
        })
        .collect()
}

/// The loaded config's update source.
pub fn update() -> Res<&'static str> {
    SOURCE.get().expect("the installer's config is loaded first").as_deref().map_err(Clone::clone)
}

impl Platform for Generic {
    fn names(&self) -> &'static Names {
        &NAMES
    }

    /// The drive drive= and drive_size= name: size_gib= of its free space or all of it, or its partitions root_part=
    /// and home_part=.
    fn target(&self, conf: &str) -> Res<Box<dyn Target>> {
        match get(conf, settings::TARGET) {
            Some(FREE) => {
                let (name, bytes) = settings::drive(conf)?.ok_or("target=free without drive= and drive_size=")?;
                let esp = settings::checked(conf, settings::ESP)?;
                Ok(Box::new(Free::new(name, bytes, settings::size_gib(conf)?, esp)))
            }
            Some(PART) => Ok(Box::new(Chosen::new(&Ordinary, conf)?)),
            t => Err(format!("the installer settings have target={}, not target={FREE} or {PART}", t.unwrap_or(""))),
        }
    }

    fn installs_to(&self, _disk: &str) -> Option<&'static str> {
        None
    }

    fn handed_wifi(&self) -> Option<(String, Option<String>)> {
        None
    }

    fn drive(&self, target: &str) -> Res<Drive> {
        Err(format!("--target {target}: this installer names no drives for the method"))
    }

    /// `devices DEV`, which every install asks for, is nothing here: lsblk and bootc read an ordinary GPT
    /// themselves. `devices DEV ESP`, for a root beside psboot on its ESP: a udev database in which that ESP is its
    /// disk's only one ([`crate::free::devices`]). `esp` is a conversion's, which this installer does not do.
    fn step(&self, step: &[String]) -> Res {
        match step.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["devices", _] => Ok(()),
            ["devices", dev, esp] => crate::free::devices(dev, esp),
            _ => Err(format!("unknown step: {}", step.join(" "))),
        }
    }

    fn env(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// None: psboot's Install from bootc shows the log and cancels the install itself.
    fn progress_page(&self) -> bool {
        false
    }

    /// psboot's Install from bootc, or psboot-install auto, runs it.
    fn retry(&self) -> &'static str {
        "install again to retry"
    }

    fn kernel_bundle(&self) -> Option<Bundle> {
        BUNDLE.get().cloned().flatten()
    }

    fn kernel_variants(&self) -> Vec<(String, String)> {
        OTHERS.get().cloned().unwrap_or_default()
    }

    fn kernel_signer(&self) -> Option<String> {
        SIGNED_BY.get().cloned().flatten()
    }
}

const USAGE: &str = "\
Installs a bootc image in a new partition in a drive's free space, nothing on the drive's
other partitions changed but, on a Mac's disk, the number of those after it, or in a partition chosen on the drive
(target=part): psboot's Install from bootc runs it.

Usage:
  psboot-install auto ROOT --settings FILE [--net IFACE]
                                 install as FILE says (image=, target=free, drive= and drive_size=, size_gib=,
                                 label=..., esp= for composefs; or target=part, root_part=, home_part=); ROOT is
                                 LABEL=<the root's label>
  psboot-install remove DRIVE N [--esp PARTITION]
                                 delete partition N of DRIVE (sda, /dev/nvme0n1) and all on it, when this
                                 installer installed to it (its GPT name starts with psboot:); on a Mac's
                                 disk the partitions after it get a number one lower
  psboot-install repair DRIVE    write the copy of DRIVE's partition table that a write cut short left damaged
                                 again from its other copy; the partitions stay as they are
  psboot-install partitioner     download the partitioning tool into RAM
  psboot-install partition DRIVE [-- PROGRAM ARGS...]
                                 run it, or PROGRAM, on DRIVE as a disk of its own (PSBOOT_DISKS: its node), a
                                 Mac's without its iBoot and recovery. What the tool formats is written at once,
                                 DRIVE's partition table when it ends. Partitions that are not Linux's can only be
                                 deleted (PSBOOT_OTHERS: them, and what is lost)
  psboot-install store IMAGE --to DRIVE [--live]
                                 store IMAGE, the installer runtime and the kernel bundle IMAGE needs, if any, in
                                 the image store (psboot/images/) on DRIVE, a FAT, exFAT or ext4 partition or the
                                 directory one is mounted on, for an install without the network; with IMAGE's
                                 live files, to try it in psboot's menu
  psboot-install update --esp PARTITION [--check] [--net IFACE]
                                 psboot's boot files on PARTITION, the ESP psboot was started from, as the
                                 directory the config's update= names has them (its SHA256SUMS): the files that
                                 differ downloaded and checked first, then each replaced; nothing else written
  psboot-install kernel [ROOT]   the kernel bundle in the /var of ROOT (a root mounted there), else of this
                                 system, from the artifact PSBOOT_KERNEL_BUNDLE, the bundle's own or the
                                 config's kernel= names, when it changed; the OS's timer runs it (psboot's
                                 docs/kernel-bundle.md)
  psboot-install kernel --channel NAME [ROOT]
                                 the same from the channel latest, beta or pre of that artifact, now and by later
                                 updates
  psboot-install kernel --to DIR  the platform's into psboot's own directory DIR (psboot/ on the mounted ESP), for a
                                 live image and a system just installed from one
  psboot-install signed DIR IMAGE WORKFLOW
                                 whether the kernel bundle's files in DIR, to be pushed as IMAGE, are signed by the
                                 GitHub workflow WORKFLOW, as an install that names it as the signer checks them
  psboot-install clock           a clock that is not set (it reads earlier than this build) set to the time the
                                 registry of the installer's runtime says
  psboot-install method ARGS...  the commands of the runtime's install method (build/runtime in psboot's repository)

Options:
  -y, --yes            do not ask
  --name NAME          remove: only while partition N is named NAME
  --to DRIVE           store: where the image store is
  --live               store: and IMAGE's live files
  --settings FILE      auto: the settings to follow
  --net IFACE          auto, update: the network is up on IFACE already (psboot's): no Wi-Fi or DHCP
  --esp PARTITION      update: the ESP to update; remove: psboot's ESP, where the root's boot entries
                       (composefs's) and the kernels under EFI/Linux that only they name are deleted too
  --check              update: say what would change, and write nothing
  --config FILE        the platform's config (default /etc/psboot/install.conf, where there is one): update=, the
                       https:// URL of psboot's boot files for update; kernel=, the kernel bundle an image whose
                       kernel the machine does not run gets; native=, its symbols; variants=, other bundles for
                       images whose kernel sets a symbol or that are a distribution's, as pairs \"CONFIG_X IMAGE\"
                       or \"fedora:45 IMAGE\"; signer=, the GitHub workflow that signs them
  -h, --help           show this";

/// psboot-install's program: the generic platform's config, and the commands that change a drive's free space.
pub struct Commands;

pub static COMMANDS: Commands = Commands;

/// The platform's config: `--config`, else the tests' PSBOOT_INSTALL_PLATFORM, else the initramfs's.
fn conf(a: &Args) -> String {
    a.value("--config")
        .map(String::from)
        .or_else(|| crate::config::hook("PLATFORM"))
        .unwrap_or_else(|| format!("/{CONF}"))
}

impl Program for Commands {
    fn command(&self) -> &'static str {
        "psboot-install"
    }

    fn usage(&self) -> &'static str {
        USAGE
    }

    fn options(&self) -> &'static [(&'static str, bool)] {
        &[("--name", true), ("--check", false), ("--config", true), ("--esp", true)]
    }

    /// The config's, where there is one: the bundle names its artifact.
    fn kernel_bundle(&self, a: &Args) -> Option<String> {
        std::fs::read_to_string(conf(a)).ok().and_then(|c| settings::get(&c, KERNEL).map(String::from))
    }

    fn kernel_signer(&self, a: &Args) -> Option<String> {
        std::fs::read_to_string(conf(a)).ok().and_then(|c| settings::get(&c, SIGNER).map(String::from))
    }

    fn kernel_variants(&self, a: &Args) -> Res<Vec<(String, String)>> {
        std::fs::read_to_string(conf(a)).map_or_else(|_| Ok(vec![]), |c| variants_from(&c))
    }

    fn setup(&self, a: &Args) -> Res {
        load(Path::new(&conf(a)))
    }

    fn run(&self, a: &Args, words: &[&str]) -> Option<Res> {
        let esp = a.value("--esp");
        let r = match words {
            ["remove", drive, n] => as_root().and_then(|()| match n.parse() {
                Ok(n) => crate::free::remove(drive, n, a.value("--name"), esp, a.yes),
                Err(_) => usage_error(&format!("{n}: not a partition number")),
            }),
            ["repair", drive] => as_root().and_then(|()| crate::free::repair(drive, a.yes)),
            ["partitioner"] => as_root().and_then(|()| crate::runtime::get_partitioner()),
            ["partition", drive, program @ ..] => {
                as_root().and_then(|()| crate::partition::command(&Ordinary, drive, program))
            }
            ["update"] => as_root().and_then(|()| match esp {
                Some(esp) => update().and_then(|url| crate::update::command(url, esp, a.switch("--check"))),
                None => usage_error("update needs --esp PARTITION"),
            }),
            _ => return None,
        };
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_its_config_names() {
        assert_eq!(update_from("update=https://asahi.psboot.dev/esp/\n"), Ok("https://asahi.psboot.dev/esp".into()));
        assert_eq!(update_from(""), Err("no update= in the installer's config: this platform has no update".into()));
        assert_eq!(update_from("update=http://h/esp\n"), Err("update=http://h/esp: not an https:// URL".into()));
        assert_eq!(bundle_from("native=CONFIG_A\n"), None);
        assert_eq!(
            bundle_from("kernel=ghcr.io/a/b:latest\nnative=CONFIG_A CONFIG_B\n"),
            Some(Bundle { image: "ghcr.io/a/b:latest".into(), native: Some("CONFIG_A CONFIG_B".into()) })
        );
        assert_eq!(variants_from("kernel=ghcr.io/a/b:latest\n"), Ok(vec![]));
        let pair = |s: &str, i: &str| (s.to_string(), i.to_string());
        assert_eq!(
            variants_from("variants=CONFIG_A ghcr.io/a/b-a:latest CONFIG_B,arch ghcr.io/a/b-b:latest\n"),
            Ok(vec![pair("CONFIG_A", "ghcr.io/a/b-a:latest"), pair("CONFIG_B,arch", "ghcr.io/a/b-b:latest")])
        );
        assert!(variants_from("variants=ghcr.io/a/b:latest\n").is_err());
        let conf = std::env::temp_dir().join(format!("psboot-install-conf-{}", std::process::id()));
        let text =
            "kernel=ghcr.io/a/b:latest\nsigner=https://github.com/a/b/w@main\nvariants=CONFIG_A ghcr.io/a/b-a:latest\n";
        std::fs::write(&conf, text).unwrap();
        let a = Args::parse(["--config".into(), conf.to_string_lossy().into_owned()], COMMANDS.options()).unwrap();
        assert_eq!(COMMANDS.kernel_bundle(&a).as_deref(), Some("ghcr.io/a/b:latest"));
        assert_eq!(COMMANDS.kernel_signer(&a).as_deref(), Some("https://github.com/a/b/w@main"));
        assert_eq!(COMMANDS.kernel_variants(&a), Ok(vec![pair("CONFIG_A", "ghcr.io/a/b-a:latest")]));
        std::fs::remove_file(&conf).unwrap();
        crate::platform::set(&GENERIC);
        let target = |conf: &str| GENERIC.target(conf).map(|t| t.name());
        assert!(target("target=free\ndrive=psboot-none\ndrive_size=1\n").is_ok());
        assert_eq!(target("target=free\n"), Err("target=free without drive= and drive_size=".into()));
        assert_eq!(
            target("target=free\ndrive=sda\ndrive_size=1\nsize_gib=x\n"),
            Err("size_gib=x: not a number of GiB".into())
        );
        assert_eq!(
            target("target=usb\n"),
            Err("the installer settings have target=usb, not target=free or part".into())
        );
        assert_eq!(
            target("target=free\ndrive=sda\ndrive_size=1\nesp=sda1\n"),
            Err("esp sda1: a partition's device, as /dev/nvme0n1p4".into())
        );
        assert!(target("target=free\ndrive=sda\ndrive_size=1\nesp=/dev/sda1\n").is_ok());
        let part = "target=part\ndrive=sda\ndrive_size=1\n";
        assert_eq!(target(part), Err("target=part without root_part=".into()));
        assert_eq!(target(&format!("{part}root_part=sda1\n")), Err("root_part sda1: a partition's GUID".into()));
        assert!(target(&format!("{part}root_part=01234567-89ab-cdef-0123-456789abcdef\n")).is_ok());
        let step = |s: &[&str]| GENERIC.step(&s.iter().map(|w| w.to_string()).collect::<Vec<_>>());
        assert_eq!(step(&["devices", "/dev/nvme0n1p5"]), Ok(()));
        assert_eq!(step(&["esp"]), Err("unknown step: esp".into()));
        assert!(!GENERIC.progress_page());
    }
}
