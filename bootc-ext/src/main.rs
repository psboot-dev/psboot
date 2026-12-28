//! bootc with plugins. What bootc can do goes to bootc; docs/plugins.md is for the rest.
mod bootc;
mod mkdir;
mod plugin;

use anyhow::{Context, Result, bail};
use bootc::Host;
use plugin::{Event, Plugin};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, exit};

const ETC: &str = "/etc/bootc-ext";
const RUN: &str = "/run/bootc-ext";
const VAR: &str = "/var/lib/bootc-ext";
/// Puts the program on PATH: a system extension for any image, as /usr/local is often the image's too.
const EXTENSION: &str = "/var/lib/extensions/bootc-ext-cli";
const FILE_CONTEXTS: &str = "/etc/selinux/targeted/contexts/files/file_contexts";
const UNITS: [(&str, &str); 2] = [
    ("bootc-ext-staged.path", include_str!("../units/bootc-ext-staged.path")),
    ("bootc-ext-staged.service", include_str!("../units/bootc-ext-staged.service")),
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = start(&args) {
        eprintln!("error: {e:#}");
        exit(1);
    }
}

fn start(args: &[String]) -> Result<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        ["built-in", "mkdir", ..] => mkdir::main(&args[2..]),
        ["internal", "staged"] => tell_staged().map(drop),
        ["internal", "edit-entries", on, ..] => bootc::edit_entries(on == "on", &args[3..]),
        ["self-install"] => self_install(),
        ["self-uninstall"] => self_uninstall(),
        ["plugins"] => {
            plugin::all().iter().for_each(|p| println!("{}", p.describe()));
            Ok(())
        }
        ["status", ..] => status(args),
        ["upgrade" | "update", ..] => update("upgrade", &args[1..]),
        ["switch", ..] => update("switch", &args[1..]),
        [] | ["help" | "--help" | "-h"] => help(),
        _ => other(args),
    }
}

fn help() -> Result<()> {
    println!("bootc-ext {}: bootc with plugins\n", env!("CARGO_PKG_VERSION"));
    println!(
        "  upgrade, switch   as bootc's, but the new image is only used once the plugins are ready for it"
    );
    println!("  status            also of the plugins");
    println!("  plugins           list them");
    println!("  self-install      set this program up, or a newer one; self-uninstall removes it");
    for (name, help) in plugin::all().into_iter().flat_map(|p| p.commands) {
        println!("  {name:<17} {help}");
    }
    println!("\nEverything else goes to bootc:\n");
    Err(Command::new("bootc").arg("--help").exec().into())
}

/// A plugin's command, or bootc's.
fn other(args: &[String]) -> Result<()> {
    let plugins = plugin::all();
    let Some(p) = plugins.iter().find(|p| p.commands.contains_key(&args[0])) else {
        return Err(Command::new("bootc").args(args).exec()).context("starting bootc");
    };
    let done = p.run(args)?;
    if !done.success() {
        exit(done.code().unwrap_or(1));
    }
    initramfs(&plugins)
}

fn status(args: &[String]) -> Result<()> {
    let is_json = args.iter().any(|a| ["--json", "--format=json", "json"].contains(&a.as_str()));
    let mut text = String::new();
    if is_json {
        text = bootc::output(Command::new("bootc").args(args))?;
    } else {
        bootc::run(args)?;
    }
    let host = Host::read()?.0;
    let mut all = Map::new();
    for p in plugin::all().iter().filter(|p| p.wants(Event::Status)) {
        match p.send(Event::Status, &host) {
            Ok(r) if is_json => {
                all.insert(p.name.clone(), json!({ "message": r.message, "status": r.status }));
            }
            Ok(r) if r.message.is_empty() => {}
            Ok(r) => println!("\n{}: {}", p.name, r.message),
            Err(e) => eprintln!("warning: {e:#}"),
        }
    }
    if is_json {
        let mut v: Value = serde_json::from_str(&text)?;
        v["plugins"] = all.into();
        println!("{v}");
    }
    Ok(())
}

/// `bootc upgrade` or `bootc switch`, with the new image held back until the plugins are ready for it.
fn update(verb: &str, args: &[String]) -> Result<()> {
    let all = [&[verb.to_string()], args].concat();
    let has = |options: &[&str]| args.iter().any(|a| options.contains(&a.as_str()));
    if has(&["--check"]) {
        bootc::run(&all)?;
        return news(Event::Check);
    }
    // Whoever holds it back by hand gets the plugins' work from bootc-ext-staged.path.
    if has(&["--download-only", "--from-downloaded", "--mutate-in-place", "--help", "-h"]) {
        return bootc::run(&all);
    }
    let hold = bootc::can_hold(verb);
    let (first, last) = split(args);
    if hold {
        bootc::run(&[&[verb.into(), "--download-only".into()], &first[..]].concat())?;
    } else {
        eprintln!("warning: this bootc cannot hold an image back until the plugins are ready");
        bootc::run(&[&[verb.into()], &first[..]].concat())?;
    }
    if !tell_staged().context(match hold {
        true => {
            "the new image is downloaded, but held back; try again, or use it anyway with `bootc upgrade \
             --from-downloaded`"
        }
        false => "the new image is used all the same",
    })? {
        return if verb == "upgrade" { news(Event::Update) } else { Ok(()) };
    }
    if Host::read()?.held() {
        return bootc::release(&last);
    }
    // It was not held back in the first place.
    if last.is_empty() { Ok(()) } else { bootc::run(&all) }
}

/// The options about restarting are for the end.
fn split(args: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut first, mut last) = (Vec::new(), Vec::new());
    let mut args = args.iter().cloned();
    while let Some(a) = args.next() {
        if a == "--soft-reboot" {
            last.push(a);
            last.extend(args.next());
        } else if a == "--apply" || a.starts_with("--soft-reboot=") {
            last.push(a);
        } else {
            first.push(a);
        }
    }
    (first, last)
}

/// The image is the same: have the plugins look for something new of their own.
fn news(event: Event) -> Result<()> {
    let host = Host::read()?.0;
    for p in plugin::all().iter().filter(|p| p.wants(event)) {
        let r = p.send(event, &host)?;
        if r.pending || !r.message.is_empty() {
            println!(
                "{}: {}",
                p.name,
                if r.message.is_empty() { "something new" } else { &r.message }
            );
        }
    }
    Ok(())
}

/// Which plugins are done with which image.
#[derive(Default, Deserialize, Serialize)]
struct Told {
    image: String,
    done: Vec<String>,
}

/// False if no other image is staged. Whichever comes first, `update` or the service, tells the plugins, and the other
/// one waits.
fn tell_staged() -> Result<bool> {
    fs::create_dir_all(RUN)?;
    let lock = fs::File::create(format!("{RUN}/lock"))?;
    lock.lock()?;
    let host = Host::read()?;
    let Some(image) = host.staged() else { return Ok(false) };
    let file = format!("{RUN}/staged.json");
    let mut told: Told =
        fs::read(&file).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
    if told.image != image {
        told = Told { image, ..Told::default() };
    }
    let mut failed = Vec::new();
    for p in plugin::all().iter().filter(|p| p.wants(Event::Staged)) {
        if told.done.contains(&p.name) {
            continue;
        }
        println!("{}: preparing for the new image", p.name);
        match p.send(Event::Staged, &host.0) {
            Ok(r) => {
                if !r.message.is_empty() {
                    println!("{}: {}", p.name, r.message);
                }
                told.done.push(p.name.clone());
                fs::write(&file, serde_json::to_vec(&told)?)?;
            }
            Err(e) => {
                eprintln!("error: {e:#}");
                failed.push(p.name.clone());
            }
        }
    }
    if !failed.is_empty() {
        bail!("not ready for the new image: {}", failed.join(", "));
    }
    Ok(true)
}

/// Puts what the plugins want run in the initramfs where it looks.
fn initramfs(plugins: &[Plugin]) -> Result<()> {
    let mut wanted = BTreeMap::new();
    for p in plugins.iter().filter(|p| p.wants(Event::Initramfs)) {
        for path in p.send(Event::Initramfs, &Value::Null)?.scripts {
            let file = path.file_name().context("a script without a name")?.to_string_lossy();
            wanted.insert(format!("{}-{file}", p.name), fs::read(&path)?);
        }
    }
    let dir = Path::new(ETC).join("initramfs.d");
    let mut there = BTreeMap::new();
    for file in dir.read_dir().into_iter().flatten().flatten() {
        there.insert(file.file_name().to_string_lossy().into_owned(), fs::read(file.path())?);
    }
    if wanted == there {
        return Ok(());
    }
    // First, so that it is tried again if it fails.
    bootc::initramfs_hook(!wanted.is_empty())?;
    fs::create_dir_all(&dir)?;
    fs::write(Path::new(ETC).join("initramfs.sh"), include_str!("initramfs.sh"))?;
    for old in there.keys().filter(|name| !wanted.contains_key(*name)) {
        fs::remove_file(dir.join(old))?;
    }
    for (name, text) in &wanted {
        fs::write(dir.join(name), text)?;
    }
    println!("This takes effect with the next boot.");
    Ok(())
}

fn systemctl(args: &[&str]) -> Result<()> {
    bootc::output(Command::new("systemctl").args(args)).map(drop)
}

/// /usr is the image's, so this runs from /var, with its units in /etc.
fn self_install() -> Result<()> {
    let bin = Path::new(VAR).join("bin");
    let (new, to) = (bin.join(".new"), bin.join("bootc-ext"));
    fs::create_dir_all(&bin)?;
    fs::create_dir_all(Path::new(VAR).join("plugins"))?;
    fs::copy(std::env::current_exe()?, &new)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    if Path::new("/sys/fs/selinux/enforce").exists() {
        // Or else systemd may not start it.
        bootc::output(Command::new("chcon").args(["-t", "bin_t"]).arg(&new))?;
    }
    fs::rename(&new, &to)?;
    for (name, text) in UNITS {
        fs::write(Path::new("/etc/systemd/system").join(name), text)?;
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--quiet", "--now", UNITS[0].0])?;
    let release = Path::new(EXTENSION).join("usr/lib/extension-release.d");
    fs::create_dir_all(&release)?;
    fs::write(release.join("extension-release.bootc-ext-cli"), "ID=_any\n")?;
    fs::create_dir_all(Path::new(EXTENSION).join("usr/bin"))?;
    let link = Path::new(EXTENSION).join("usr/bin/bootc-ext");
    if fs::symlink_metadata(&link).is_err() {
        std::os::unix::fs::symlink(&to, link)?;
    }
    if Path::new(FILE_CONTEXTS).exists() {
        bootc::output(Command::new("setfiles").args([
            "-F",
            "-r",
            EXTENSION,
            FILE_CONTEXTS,
            EXTENSION,
        ]))?;
    }
    systemctl(&["enable", "--quiet", "systemd-sysext.service"])?;
    systemctl(&["reload-or-restart", "systemd-sysext.service"])?;
    println!("Installed: `bootc-ext` is now on PATH.");
    Ok(())
}

fn self_uninstall() -> Result<()> {
    if Path::new(ETC).join("initramfs.d").exists() {
        bootc::initramfs_hook(false)?;
    }
    systemctl(&["disable", "--quiet", "--now", UNITS[0].0])?;
    for (name, _) in UNITS {
        let _ = fs::remove_file(Path::new("/etc/systemd/system").join(name));
    }
    for dir in [ETC, VAR, RUN, EXTENSION] {
        let _ = fs::remove_dir_all(dir);
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&["reload-or-restart", "systemd-sysext.service"])
}

#[cfg(test)]
mod tests {
    #[test]
    fn split() {
        let args = ["--quiet", "--apply", "img", "--soft-reboot", "auto", "--soft-reboot=auto"]
            .map(String::from);
        let (first, last) = super::split(&args);
        assert_eq!(first, ["--quiet", "img"]);
        assert_eq!(last, ["--apply", "--soft-reboot", "auto", "--soft-reboot=auto"]);
    }
}
