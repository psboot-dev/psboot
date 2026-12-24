//! The method's side of the method contract (docs/contracts.md): the number it answers, the installers it
//! refuses, and the environment it gives the tools it runs, a stand-in `blkid` here, which fails.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const RELAX: &str = "SYSTEMD_RELAX_ESP_CHECKS";

/// `method ARGS` for an installer that names `contract`, with its program `platform`: its exit status and output.
fn method(dir: &Path, contract: Option<&str>, platform: Option<&Path>, args: &[&str]) -> (Option<i32>, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_psboot-method"));
    c.args(args).env_clear().env("PATH", format!("{}:/usr/sbin:/usr/bin", dir.display()));
    c.envs(contract.map(|v| ("METHOD_CONTRACT", v))).envs(platform.map(|p| ("METHOD_PLATFORM", p)));
    let o = c.output().unwrap();
    (o.status.code(), String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned())
}

fn program(dir: &Path, name: &str, script: &str) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn contract() {
    let d = std::env::temp_dir().join(format!("psboot-method-contract-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    program(&d, "blkid", &format!("echo \"TYPE=$1 relax=${RELAX} mine=$MINE\" >>{}/ran; exit 1", d.display()));
    let platform = program(&d, "platform", "[ \"$*\" = env ] && echo MINE=yes");
    let ran = || fs::read_to_string(d.join("ran")).unwrap_or_default();

    for (installer, answer) in [(Some("3"), "3\n"), (Some("4"), "4\n"), (Some("5"), "4\n"), (None, "4\n")] {
        assert_eq!(method(&d, installer, None, &["contract"]), (Some(0), answer.into()), "{installer:?}");
    }

    // Before anything is written, so without the platform's environment.
    let boot = "composefs usr/lib/systemd/boot/efi/systemd-boot*.efi systemd-boot\n";
    for (args, needs_boot) in [(&["backends"][..], true), (&["backends", "--shared-esp", "/dev/sda1"], false)] {
        let (code, out) = method(&d, Some("4"), None, args);
        assert!(code == Some(0) && out.starts_with("ostree\ncomposefs "), "{out}");
        assert!(out.contains(boot) == needs_boot, "{out}");
        assert!(out.contains("\ncomposefs initramfs:usr/lib/bootc/initramfs-setup bootc's initramfs-setup"), "{out}");
    }
    assert_eq!(method(&d, Some("4"), None, &["backends", "--part", "p"]).0, Some(64));

    // A root that is a file: convert probes it first and stops there.
    let root = d.join("root");
    fs::write(&root, "").unwrap();
    let root = root.to_string_lossy();
    let convert = ["convert", "--root", &root, "--esp", "/dev/null", "--label", "l", "--backend", "composefs", "-y"];
    for (installer, theirs) in [(Some("5"), "5"), (Some(""), "none"), (None, "none")] {
        let (code, out) = method(&d, installer, Some(&platform), &convert);
        let why = format!("the installer speaks method contract {theirs}, this method 4 and 3: the runtime");
        assert!(code == Some(1) && out.contains(&why), "{out}");
    }
    assert_eq!(ran(), "");

    // 0.1's installers: the PS5's variable, `env` not asked for, the image as the last word.
    let refuses = program(&d, "refuses", "echo \"unknown step: $*\"; exit 1");
    let (code, out) = method(&d, Some("3"), Some(&refuses), &[&convert[..], &["ghcr.io/o/x:1"]].concat());
    assert!(code == Some(1) && out.ends_with(": no file system\n") && !out.contains("unknown step"), "{out}");
    assert_eq!(ran(), "TYPE=-p relax=1 mine=\n");
    fs::remove_file(d.join("ran")).unwrap();

    let (code, out) = method(&d, Some("4"), Some(&platform), &[&convert[..], &["--image", "ghcr.io/o/x:1"]].concat());
    assert!(code == Some(1) && out.ends_with(": no file system\n"), "{out}");
    assert_eq!(ran(), "TYPE=-p relax= mine=yes\n");
    fs::remove_file(d.join("ran")).unwrap();

    let (code, out) = method(&d, Some("4"), Some(&platform), &[&convert[..], &["--image=o/x", "o/y"]].concat());
    assert!(code == Some(64) && out.starts_with("method: --image and o/y: one image or the other"), "{out}");
    // Without the platform's environment nothing runs.
    let (code, out) = method(&d, Some("4"), Some(&refuses), &convert);
    assert!(code == Some(1) && out.contains("env failed"), "{out}");
    let (code, out) = method(&d, Some("4"), None, &convert);
    assert!(code == Some(1) && out.contains("METHOD_PLATFORM is not set"), "{out}");
    assert_eq!(ran(), "");
    fs::remove_dir_all(&d).unwrap();
}
