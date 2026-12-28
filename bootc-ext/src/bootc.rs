//! What this program knows of bootc: how to hold an image back, how to hear of one, and how to get a script into the
//! initramfs. bootc has no hooks for any of it yet; when it gets some, this is the file that changes.
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Has the initramfs of the image itself run initramfs.sh from /etc, which bootc carries over to each new image, just as
/// it does with the kernel's arguments. systemd 256 and later turns this credential into a drop-in with
///
///     [Service]
///     ExecStartPre=-/bin/sh /sysroot/etc/bootc-ext/initramfs.sh
const ARGUMENT: &str = concat!(
    "systemd.set_credential_binary=systemd.unit-dropin.initrd-parse-etc.service~bootc-ext:",
    "W1NlcnZpY2VdCkV4ZWNTdGFydFByZT0tL2Jpbi9zaCAvc3lzcm9vdC9ldGMvYm9vdGMtZXh0L2luaXRyYW1mcy5zaAo="
);
/// The name that bootc keeps it under.
const SOURCE: &str = "bootc-ext";

pub fn run(args: &[impl AsRef<str>]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
    let status = Command::new("bootc").args(&args).status().context("starting bootc")?;
    if !status.success() {
        bail!("bootc {} failed with {status}", args.join(" "));
    }
    Ok(())
}

pub fn output(command: &mut Command) -> Result<String> {
    let out = command
        .stderr(std::process::Stdio::inherit())
        .output()
        .with_context(|| format!("{command:?}"))?;
    if !out.status.success() {
        bail!("{command:?} failed with {}", out.status);
    }
    Ok(String::from_utf8(out.stdout)?)
}

/// The machine-readable status, which bootc keeps stable.
pub struct Host(pub Value);

impl Host {
    pub fn read() -> Result<Self> {
        let text = output(Command::new("bootc").args(["status", "--json", "--format-version=1"]))?;
        Ok(Self(serde_json::from_str(&text)?))
    }

    fn entry(&self, which: &str) -> &Value {
        &self.0["status"][which]
    }

    /// Names the image that boots next, if it is another one.
    pub fn staged(&self) -> Option<String> {
        let digest = |e: &Value| e["image"]["imageDigest"].as_str().map(String::from);
        let (staged, booted) = (self.entry("staged"), self.entry("booted"));
        // New kernel arguments for the same image are also staged with ostree.
        if staged.is_null() || digest(staged).is_some() && digest(staged) == digest(booted) {
            return None;
        }
        id(staged)
    }

    /// It waits for `release`.
    pub fn held(&self) -> bool {
        self.entry("staged")["downloadOnly"] == true
    }
}

fn id(entry: &Value) -> Option<String> {
    if let Some(verity) = entry["composefs"]["verity"].as_str() {
        return Some(verity.into());
    }
    let o = &entry["ostree"];
    Some(format!("{}.{}", o["checksum"].as_str()?, o["deploySerial"].as_u64()?))
}

/// Can `bootc VERB` download an image without having it boot next?
pub fn can_hold(verb: &str) -> bool {
    let has = |verb, option| {
        let out = Command::new("bootc").args([verb, "--help"]).output();
        out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(option))
    };
    has(verb, "--download-only") && has("upgrade", "--from-downloaded")
}

pub fn release(args: &[String]) -> Result<()> {
    run(&[&["upgrade".into(), "--from-downloaded".into()], args].concat())
}

/// Sets or removes the argument above.
pub fn initramfs_hook(on: bool) -> Result<()> {
    let host = Host::read()?;
    if !host.entry("booted")["composefs"].is_null() {
        return in_entries(&host, on);
    }
    let running = fs::read_to_string("/proc/cmdline")?.contains(ARGUMENT);
    if running == on && host.entry("staged").is_null() {
        return Ok(());
    }
    // bootc would stage the image anew, and not held back.
    if host.held() {
        bail!("an update is waiting: finish it with `bootc-ext upgrade` first");
    }
    let known = Command::new("bootc")
        .args(["loader-entries", "set-options-for-source", "--help"])
        .output()?;
    if known.status.success() {
        let options = ["--options", ARGUMENT];
        let options = if on { &options[..] } else { &[] };
        return run(
            &[&["loader-entries", "set-options-for-source", "--source", SOURCE], options].concat()
        );
    }
    let how = if on { "--append-if-missing" } else { "--delete-if-present" };
    output(Command::new("rpm-ostree").arg("kargs").arg(format!("{how}={ARGUMENT}")))
        .context("this bootc cannot change kernel arguments, and neither could rpm-ostree")
        .map(drop)
}

/// bootc cannot change kernel arguments with composefs yet, so this edits the entries of the running and the next image.
fn in_entries(host: &Host, on: bool) -> Result<()> {
    if host.entry("booted")["composefs"]["bootType"] != "Bls" {
        bail!("the kernel arguments of a unified kernel image cannot be changed");
    }
    let ids: Vec<String> = ["booted", "staged"].iter().filter_map(|e| id(host.entry(e))).collect();
    // A mount namespace of its own, as /sysroot is read-only and the ESP often not mounted.
    let script = r#"mount -o remount,rw /sysroot
        disk=$(lsblk -snrpo PATH,TYPE "$(findmnt -nvo SOURCE /sysroot)" | awk '$2 == "disk" { print $1; exit }')
        esp=$(lsblk -nrpo PATH,PARTTYPE "$disk" | awk '$2 == "c12a7328-f81f-11d2-ba4b-00a0c93ec93b" { print $1; exit }')
        mkdir -p /run/bootc-ext/esp
        [ -z "$esp" ] || mount "$esp" /run/bootc-ext/esp
        exec "$@""#;
    let me = std::env::current_exe()?;
    let args = ["internal", "edit-entries", if on { "on" } else { "off" }];
    let status = Command::new("unshare")
        .args(["-m", "sh", "-ec", script, "sh"])
        .arg(me)
        .args(args)
        .args(&ids)
        .status()?;
    if !status.success() {
        bail!("no boot entry could be changed");
    }
    Ok(())
}

pub fn edit_entries(on: bool, ids: &[String]) -> Result<()> {
    let mut found = false;
    for boot in ["/sysroot/boot", "/run/bootc-ext/esp"] {
        for dir in ["loader/entries", "loader/entries.staged"] {
            for file in Path::new(boot).join(dir).read_dir().into_iter().flatten().flatten() {
                let (path, Ok(old)) = (file.path(), fs::read_to_string(file.path())) else {
                    continue;
                };
                let Some(new) = edited(&old, on, ids) else { continue };
                found = true;
                if new != old {
                    replace(&path, &new)?;
                }
            }
        }
    }
    if !found {
        bail!("no entry of the running image");
    }
    Ok(())
}

/// None if it is not for one of these images.
fn edited(entry: &str, on: bool, ids: &[String]) -> Option<String> {
    let options = entry
        .lines()
        .find(|l| l.starts_with("options") && ids.iter().any(|i| l.contains(i.as_str())))?;
    let mut words: Vec<&str> = options.split(' ').filter(|w| *w != ARGUMENT).collect();
    if on {
        words.push(ARGUMENT);
    }
    Some(entry.replace(options, &words.join(" ")))
}

fn replace(path: &PathBuf, text: &str) -> Result<()> {
    let new = path.with_extension("new");
    fs::write(&new, text)?;
    fs::File::open(&new)?.sync_all()?;
    fs::rename(&new, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn argument() {
        let (_, base64) = ARGUMENT.split_once("bootc-ext:").unwrap();
        let text =
            output(Command::new("sh").args(["-c", "echo $1 | base64 -d", "sh", base64])).unwrap();
        assert_eq!(text, "[Service]\nExecStartPre=-/bin/sh /sysroot/etc/bootc-ext/initramfs.sh\n");
    }

    #[test]
    fn status() {
        let entry = |digest: &str, id: &str| json!({ "image": { "imageDigest": digest }, "composefs": { "verity": id } });
        let host =
            |staged| Host(json!({ "status": { "booted": entry("a", "1"), "staged": staged } }));
        assert_eq!(host(Value::Null).staged(), None);
        assert_eq!(host(entry("a", "1")).staged(), None);
        assert_eq!(host(entry("b", "2")).staged().unwrap(), "2");
        let ostree =
            json!({ "ostree": { "checksum": "c", "deploySerial": 0 }, "downloadOnly": true });
        assert_eq!(host(ostree.clone()).staged().unwrap(), "c.0");
        assert!(host(ostree).held() && !host(entry("b", "2")).held());
    }

    #[test]
    fn entries() {
        let entry = "title X\noptions root=UUID=1 composefs=ab rw\ninitrd /i\n";
        let on = edited(entry, true, &["ab".into()]).unwrap();
        assert_eq!(
            on,
            format!("title X\noptions root=UUID=1 composefs=ab rw {ARGUMENT}\ninitrd /i\n")
        );
        assert_eq!(edited(&on, true, &["ab".into()]).unwrap(), on);
        assert_eq!(edited(&on, false, &["ab".into()]).unwrap(), entry);
        assert_eq!(edited(entry, true, &["cd".into()]), None);
    }
}
