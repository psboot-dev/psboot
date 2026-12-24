//! The bootc install method: /usr/libexec/psboot-install/method in the runtime (build/runtime). An installer
//! (psboot-install, or psboot-ps5's ps5-install) runs it chrooted there for every root and for `convert`, by the
//! method contract in docs/contracts.md. The installer names the devices, and the method asks the installer's
//! METHOD_PLATFORM program for the steps that depend on the platform.
mod bootc;
mod convert;
mod shared;
mod sys;

use bootc::{Backend, Filesystem, Install};
use convert::Drive;
use std::process::exit;
use sys::Res;

/// The method contracts this method speaks, the newest first. The installer names the run's in METHOD_CONTRACT.
/// .github/workflows/runtime.yml tags the runtime with each.
const CONTRACTS: [&str; 2] = ["4", "3"];

/// What 0.1's installers, which know no `METHOD_PLATFORM env`, need on the PS5: bootctl checks the ESP's partition type
/// with libblkid, which cannot read the M.2 SSD's partition table.
const ENV_3: (&str, &str) = ("SYSTEMD_RELAX_ESP_CHECKS", "1");

const USAGE: &str = "\
The bootc install method, which an installer runs in its runtime (method contracts 4 and 3).

Usage (an installer's `method` command runs it, and its --target, where it has one, stands for DRIVE; on the PS5:
sudo ps5-install method convert --target m2|usb ...):
  convert DRIVE [--filesystem FS] [--backend BACKEND] [--image IMAGE] [--source oci:DIR]
                        convert a root in place, from another drive's Linux: ext4 to btrfs; btrfs back to
                        the ext4 in ext2_saved, losing what was written since; or to another backend,
                        installing IMAGE (default: the one the root follows) beside the old install, with its
                        /var and /etc changes, and the kernel arguments added to an ostree install
  convert DRIVE --rollback   go back to the old install (the file system stays)
  convert DRIVE --finish     delete the old install and ext4's copy
  -y, --yes             do not ask
  DRIVE: --root DEV --esp DEV --label LABEL [--format-esp] [--shrink-for-esp SECTORS]

Run by the installer:
  install --image IMAGE [--source oci:DIR] --part PART [--esp ESP | --shared-esp ESP] [--home HOME]
          --filesystem FS --backend BACKEND --label LABEL [-- BOOTC ARGS]
  backends [--shared-esp ESP]
                        what each backend needs of an image, the one to offer first at the top
  contract              the method contract it speaks: METHOD_CONTRACT's when it does, else its newest

--esp ESP is formatted for the root's boot files. --shared-esp ESP (composefs only) keeps the platform's loader,
which stays: it is not formatted, bootctl installs nothing there, every file on it before is there after, the
same, or the install fails; it must be its disk's only ESP that bootc sees, hold no other system's boot entries
and have 256 MiB free.

--home HOME: the installed system mounts the file system on the partition HOME, which is not written, on /home.

IMAGE is the registry's, which the installed system follows. --source oci:DIR installs it from DIR, an OCI image
layout holding that one image (skopeo copy --preserve-digests docker://IMAGE@DIGEST oci:DIR), fetching nothing.";

/// sysexits.h's EX_USAGE.
const EXIT_USAGE: i32 = 64;

fn usage_error(msg: &str) -> ! {
    eprintln!("method: {msg}\n\n{USAGE}");
    exit(EXIT_USAGE)
}

/// `--name value` and `--name=value` options, switches, the words, and what follows `--`.
#[derive(Default)]
struct Args {
    opts: Vec<(String, String)>,
    switches: Vec<String>,
    words: Vec<String>,
    rest: Vec<String>,
}

const SWITCHES: [&str; 6] = ["-y", "--yes", "--rollback", "--finish", "--format-esp", "-h"];
const INSTALL_OPTS: [&str; 9] =
    ["image", "source", "part", "esp", "shared-esp", "home", "filesystem", "backend", "label"];
const CONVERT_OPTS: [&str; 8] = ["root", "esp", "label", "shrink-for-esp", "filesystem", "backend", "image", "source"];

impl Args {
    fn parse(argv: impl IntoIterator<Item = String>) -> Res<Args> {
        let mut a = Args::default();
        let mut argv = argv.into_iter();
        while let Some(arg) = argv.next() {
            if arg == "--" {
                a.rest.extend(argv);
                break;
            }
            if SWITCHES.contains(&arg.as_str()) || arg == "--help" {
                a.switches.push(arg);
            } else if let Some(o) = arg.strip_prefix("--") {
                let (name, value) = match o.split_once('=') {
                    Some((n, v)) => (n.to_string(), v.to_string()),
                    None => (o.to_string(), argv.next().ok_or_else(|| format!("--{o} needs a value"))?),
                };
                a.opts.push((name, value));
            } else if arg.starts_with('-') && arg.len() > 1 {
                return Err(format!("unknown option {arg}"));
            } else {
                a.words.push(arg);
            }
        }
        Ok(a)
    }

    fn opt(&self, name: &str) -> Option<&str> {
        self.opts.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn need(&self, name: &str) -> Res<&str> {
        self.opt(name).ok_or_else(|| format!("no --{name}"))
    }

    fn has(&self, s: &str) -> bool {
        self.switches.iter().any(|w| w == s)
    }

    /// The first option that is not one of allowed.
    fn unknown(&self, allowed: &[&str]) -> Option<&str> {
        self.opts.iter().map(|(n, _)| n.as_str()).find(|n| !allowed.contains(n))
    }
}

fn main() {
    let a = Args::parse(std::env::args().skip(1)).unwrap_or_else(|e| usage_error(&e));
    if a.has("-h") || a.has("--help") {
        println!("{USAGE}");
        exit(0);
    }
    let yes = a.has("-y") || a.has("--yes");
    let only = |allowed: &[&str]| {
        if let Some(o) = a.unknown(allowed) {
            usage_error(&format!("unknown option --{o}"))
        }
    };
    let r = match a.words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["backends"] => {
            only(&["shared-esp"]);
            contract().map(|_| print!("{}", bootc::backends(a.opt("shared-esp").is_some())))
        }
        ["contract"] => {
            println!("{}", contract().unwrap_or(CONTRACTS[0]));
            exit(0)
        }
        // The contract is checked first because an installer of another contract passes other options.
        ["install"] => begin().and_then(|_| {
            only(&INSTALL_OPTS);
            install(&a)
        }),
        ["convert", ref image @ ..] if image.len() < 2 => begin().and_then(|_| {
            only(&CONVERT_OPTS);
            convert(&a, image.first().copied(), yes)
        }),
        [] => usage_error("no command"),
        _ => usage_error(&format!("unknown command: {}", a.words.join(" "))),
    };
    if let Err(e) = r {
        sys::log(&e);
        exit(1);
    }
}

/// The one of [`CONTRACTS`] that the installer names.
fn contract() -> Res<&'static str> {
    let theirs = std::env::var("METHOD_CONTRACT").unwrap_or_default();
    CONTRACTS.into_iter().find(|c| *c == theirs).ok_or_else(|| {
        format!(
            "the installer speaks method contract {}, this method {}: the runtime and the installer do not match",
            if theirs.is_empty() { "none" } else { &theirs },
            CONTRACTS.join(" and ")
        )
    })
}

/// Checks the contract and sets the environment that the platform's drives need.
fn begin() -> Res {
    let env = match contract()? {
        "3" => vec![(ENV_3.0.into(), ENV_3.1.into())],
        _ => sys::platform_env()?,
    };
    for (k, v) in env {
        unsafe { std::env::set_var(k, v) };
    }
    Ok(())
}

fn convert(a: &Args, image: Option<&str>, yes: bool) -> Res {
    let shrink_for_esp =
        a.opt("shrink-for-esp").map(|s| s.parse().map_err(|_| format!("--shrink-for-esp {s}: sectors")));
    let d = Drive {
        root: a.need("root")?.into(),
        esp: a.need("esp")?.into(),
        format_esp: a.has("--format-esp"),
        shrink_for_esp: shrink_for_esp.transpose()?,
        again: std::env::var("METHOD_COMMAND").ok().filter(|c| !c.is_empty()).unwrap_or_else(|| "convert".into()),
    };
    // The contract requires --label. The method does not use it because bootc names the root by its UUID.
    a.need("label")?;
    if a.has("--rollback") {
        return convert::rollback(&d, yes);
    }
    if a.has("--finish") {
        return convert::finish(&d, yes);
    }
    // Contract 3 has IMAGE as the last word.
    let image = match (a.opt("image"), image) {
        (Some(_), Some(word)) => usage_error(&format!("--image and {word}: one image or the other")),
        (named, word) => named.or(word),
    };
    let fs = a.opt("filesystem").map(Filesystem::named).transpose()?;
    let backend = a.opt("backend").map(str::parse).transpose()?;
    let source = source(a)?.map(String::from);
    convert::start(&d, &convert::Want { fs, backend, image: image.map(String::from), source }, yes)
}

/// `--source oci:DIR`'s DIR, which holds an OCI image layout.
fn source(a: &Args) -> Res<Option<&str>> {
    let dir = a.opt("source").map(bootc::oci_dir).transpose()?;
    dir.map(bootc::has_layout).transpose()?;
    Ok(dir)
}

fn install(a: &Args) -> Res {
    let mut args = a.rest.clone();
    if let Some(home) = a.opt("home") {
        args.extend(["--karg".into(), bootc::home_mount(home)?]);
    }
    let i = Install {
        image: a.need("image")?,
        source: source(a)?,
        part: a.need("part")?,
        esp: a.opt("esp"),
        shared_esp: a.opt("shared-esp"),
        fs: Filesystem::named(a.need("filesystem")?)?,
        backend: a.need("backend")?.parse()?,
        args: &args,
    };
    // The installer labels the root with --label once the method is done. bootc names the root by its UUID.
    a.need("label")?;
    shared_esp_ok(&i)?;
    bootc::install(&i)
}

/// Checks that --shared-esp comes without --esp and with composefs, which keeps its boot files on an ESP.
fn shared_esp_ok(i: &Install) -> Res {
    match (i.esp, i.shared_esp, i.backend) {
        (Some(_), Some(_), _) => Err("--esp and --shared-esp: one ESP or the other".into()),
        (_, Some(_), Backend::Ostree) => {
            Err("--shared-esp is for composefs: ostree keeps its boot files in /boot".into())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        let p = |v: &[&str]| Args::parse(v.iter().map(|s| s.to_string()));
        let a = p(&["install", "--image=i", "--part", "/dev/x", "--", "--karg", "a"]).unwrap();
        assert_eq!((a.opt("image"), a.opt("part")), (Some("i"), Some("/dev/x")));
        assert_eq!((a.words, a.rest), (vec!["install".to_string()], vec!["--karg".to_string(), "a".into()]));
        let a = p(&["convert", "-y", "--root", "/dev/r", "--esp=/dev/e", "--format-esp", "--finish"]).unwrap();
        assert!(a.has("-y") && a.has("--finish") && a.has("--format-esp") && a.opt("esp") == Some("/dev/e"));
        assert_eq!((a.opt("root"), a.unknown(&CONVERT_OPTS)), (Some("/dev/r"), None));
        assert_eq!(a.words, ["convert"]);
        assert_eq!(p(&["install", "--part"]).err().as_deref(), Some("--part needs a value"));
        assert_eq!(p(&["-x"]).err().as_deref(), Some("unknown option -x"));
        let a = p(&["convert", "--root", "r", "--filesytem", "btrfs"]).unwrap();
        assert_eq!(a.unknown(&CONVERT_OPTS), Some("filesytem"));
        let install = ["install", "--image=i", "--part", "p", "--esp", "e", "--filesystem", "f", "--backend", "b"];
        let a = p(&[&install[..], &["--source", "oci:/s", "--label", "l", "--", "--karg", "a"]].concat()).unwrap();
        assert_eq!(a.unknown(&INSTALL_OPTS), None);
        assert_eq!(a.unknown(&CONVERT_OPTS), Some("part"));
        assert_eq!((a.opt("image"), a.opt("source")), (Some("i"), Some("oci:/s")));
        let a = p(&["convert", "--root", "r", "--source=oci:/s", "img"]).unwrap();
        assert_eq!((a.unknown(&CONVERT_OPTS), a.opt("source")), (None, Some("oci:/s")));
        assert_eq!(a.words, ["convert", "img"]);
        let a = p(&["convert", "--root", "r", "--image", "img"]).unwrap();
        assert_eq!((a.unknown(&CONVERT_OPTS), a.opt("image"), a.words.len()), (None, Some("img"), 1));
        let a = p(&["install", "--home", "/dev/sda3", "--part", "p"]).unwrap();
        assert_eq!((a.opt("home"), a.unknown(&INSTALL_OPTS)), (Some("/dev/sda3"), None));
        assert_eq!(a.unknown(&CONVERT_OPTS), Some("home"));
        let a = p(&["install", "--shared-esp=/dev/nvme0n1p4", "--part", "p"]).unwrap();
        assert_eq!((a.opt("shared-esp"), a.opt("esp"), a.unknown(&INSTALL_OPTS)), (Some("/dev/nvme0n1p4"), None, None));
        assert_eq!(a.unknown(&CONVERT_OPTS), Some("shared-esp"));
    }

    #[test]
    fn shared_esps() {
        let i = |esp, shared, backend| Install {
            image: "i",
            source: None,
            part: "/dev/p",
            esp,
            shared_esp: shared,
            fs: &bootc::EXT4,
            backend,
            args: &[],
        };
        assert_eq!(shared_esp_ok(&i(None, Some("/dev/e"), Backend::Composefs)), Ok(()));
        assert_eq!(shared_esp_ok(&i(Some("/dev/e"), None, Backend::Composefs)), Ok(()));
        assert_eq!(shared_esp_ok(&i(None, None, Backend::Ostree)), Ok(()));
        let both = shared_esp_ok(&i(Some("/dev/e"), Some("/dev/e"), Backend::Composefs));
        assert_eq!(both.err().as_deref(), Some("--esp and --shared-esp: one ESP or the other"));
        let ostree = shared_esp_ok(&i(None, Some("/dev/e"), Backend::Ostree));
        assert_eq!(
            ostree.err().as_deref(),
            Some("--shared-esp is for composefs: ostree keeps its boot files in /boot")
        );
    }

    #[test]
    fn sources() {
        let src =
            |v: &[&str]| source(&Args::parse(v.iter().map(|s| s.to_string())).unwrap()).map(|d| d.map(String::from));
        assert_eq!(src(&["install", "--image", "i"]), Ok(None));
        let e = src(&["install", "--source", "oci:/a:latest"]);
        assert_eq!(e.err().as_deref(), Some("--source oci:/a:latest: oci:DIR, DIR an absolute path without a colon"));
        let t = std::env::temp_dir().join(format!("psboot-method-source-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let (dir, s) = (t.display().to_string(), format!("oci:{}", t.display()));
        assert_eq!(src(&["install", "--source", &s]), Err(format!("{dir}: no OCI image layout (no index.json)")));
        std::fs::write(t.join("index.json"), "{}").unwrap();
        assert_eq!(src(&["install", "--source", &s]), Ok(Some(dir)));
        std::fs::remove_dir_all(&t).unwrap();
    }
}
