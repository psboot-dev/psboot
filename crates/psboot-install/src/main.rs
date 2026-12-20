//! psboot-install: psboot's own installer, psboot_install with the generic platform ([`psboot_install::generic`]),
//! as psboot's "Install Linux…" runs it: a new partition in a drive's free space, nothing on another partition
//! changed but, on a Mac's disk, the number of those after it; `remove` deletes one again; `update` puts
//! psboot's new boot files on its ESP.
use psboot_images::installer::{CONF, KERNEL};
use psboot_images::settings;
use psboot_install::generic::{self, GENERIC};
use psboot_install::{Args, Program, Res, as_root, config, free, main_with, update, usage_error};
use std::path::Path;

const USAGE: &str = "\
Installs a Linux image from an image list in a new partition in a drive's free space, nothing on the drive's
other partitions changed but, on a Mac's disk, the number of those after it: psboot's Install Linux… runs it.

Usage:
  psboot-install auto ROOT --settings FILE [--net IFACE]
                                 install as FILE says (image=, target=free, drive= and drive_size=, size_gib=,
                                 label=..., esp= for composefs); ROOT is LABEL=<the root's label>
  psboot-install remove DRIVE N [--esp PARTITION]
                                 delete partition N of DRIVE (sda, /dev/nvme0n1) and all on it, when this
                                 installer made it (its GPT name starts with psboot:); the partitions after
                                 it get a number one lower
  psboot-install repair DRIVE    write the copy of DRIVE's partition table that a write cut short left damaged
                                 again from its other copy; the partitions stay as they are
  psboot-install store IMAGE --to DRIVE [--live]
                                 store IMAGE, the installer runtime and the kernel bundle IMAGE needs, if any, in
                                 the image store (psboot/images/) on DRIVE, a FAT, exFAT or ext4 partition or the
                                 directory one is mounted on, for an install without the network; with IMAGE's
                                 live files for psboot's Try Linux…
  psboot-install update --esp PARTITION [--check] [--net IFACE]
                                 psboot's boot files on PARTITION, the ESP psboot was started from, as the
                                 directory the config's update= names has them (its SHA256SUMS): the files that
                                 differ downloaded and checked first, then each replaced; nothing else written
  psboot-install kernel [ROOT]   the kernel bundle in the /var of ROOT (a root mounted there), else of this
                                 system, from the artifact PSBOOT_KERNEL_BUNDLE, the bundle's own or the
                                 config's kernel= names, when it changed; the OS's timer runs it (psboot's README,
                                 \"Another kernel\")
  psboot-install method ARGS...  the image list's own commands, in its runtime (see the list's README)

Options:
  -y, --yes            do not ask
  --name NAME          remove: only while partition N is named NAME
  --to DRIVE           store: where the image store is
  --catalog URL        store: the catalog to read (default: the image list's)
  --live               store: and IMAGE's live files
  --settings FILE      auto: the settings to follow
  --net IFACE          auto, update: the network is up on IFACE already (psboot's): no Wi-Fi or DHCP
  --esp PARTITION      update: the ESP to update; remove: psboot's ESP, where the root's boot entries
                       (composefs's) and the kernels under EFI/Linux that only they name are deleted too
  --check              update: say what would change, and write nothing
  --config FILE        the platform's config (default /etc/psboot/install.conf): list=, its catalog list;
                       update=, the https:// URL of psboot's boot files for update; kernel=, the kernel
                       bundle an image whose kernel the machine does not run gets; native=, its symbols
  -h, --help           show this";

/// psboot-install's own: the generic platform's config, and the commands that change a drive's free space.
struct Free;

/// The platform's config: `--config`, else the tests' PSBOOT_INSTALL_PLATFORM, else the initramfs's.
fn conf(a: &Args) -> String {
    a.value("--config").map(String::from).or_else(|| config::hook("PLATFORM")).unwrap_or_else(|| format!("/{CONF}"))
}

impl Program for Free {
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

    fn setup(&self, a: &Args) -> Res {
        generic::load(Path::new(&conf(a)))
    }

    fn run(&self, a: &Args, words: &[&str]) -> Option<Res> {
        let esp = a.value("--esp");
        let r = match words {
            ["remove", drive, n] => as_root().and_then(|()| match n.parse() {
                Ok(n) => free::remove(drive, n, a.value("--name"), esp, a.yes),
                Err(_) => usage_error(&format!("{n}: not a partition number")),
            }),
            ["repair", drive] => as_root().and_then(|()| free::repair(drive, a.yes)),
            ["update"] => as_root().and_then(|()| match esp {
                Some(esp) => generic::update().and_then(|url| update::command(url, esp, a.switch("--check"))),
                None => usage_error("update needs --esp PARTITION"),
            }),
            _ => return None,
        };
        Some(r)
    }
}

fn main() {
    main_with(&GENERIC, &Free)
}
