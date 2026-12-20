//! What a plugin asks of psboot: screens, disks and mounts, downloads, and an entry to boot.
use super::files::ui_item;
use super::objects::{IN, PLUGINS, call, name_of};
use crate::boot::launch;
use crate::{Boot, log, scratch, title, ui};
use psboot_blk::probe::probe;
use psboot_blk::root::{Disks, Sysfs};
use psboot_core::{disk, home, uki};
#[cfg(feature = "net")]
use psboot_net::http;
use psboot_plugin::{self as abi, Answer, Disk, FromPlugin, Hook, Item, ToPlugin};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Where plugins' file systems are mounted, and the image file of each that is one.
pub(super) static MOUNTED: Mutex<Vec<(String, Option<PathBuf>)>> = Mutex::new(vec![]);

pub(super) fn answer(m: FromPlugin) -> ToPlugin {
    let Some((k, picked)) = asker(&m) else {
        return ToPlugin::Error("from a thread psboot did not start".into());
    };
    if on_screen(&m) && !picked {
        return ToPlugin::Error("only once one of its items is picked".into());
    }
    match m {
        FromPlugin::Spawn(id) => {
            std::thread::spawn(move || call(k, false, Hook::Thread(id)));
            ToPlugin::Ok
        }
        FromPlugin::Resolve(host) => resolve(&host),
        FromPlugin::Get { url, to, max, headers } => download(&url, &to, max, &headers),
        FromPlugin::Log(t) => {
            log!("{t}");
            ToPlugin::Ok
        }
        // On the console, as psboot's own panic is.
        FromPlugin::Panic(t) => crate::fail(format!("the {} plugin panicked: {t}", name_of(k))),
        FromPlugin::Choose { head, items, default } => choose(&head, &items, default),
        FromPlugin::Ask { label, note, text, secret } => ask(&label, &note, &text, secret),
        FromPlugin::Busy { text, note } => busy(&text, &note),
        FromPlugin::Tell { label, note } => tell(&label, &note),
        FromPlugin::Show { head, text } => {
            ui::show(title(), &head, &text);
            ToPlugin::Ok
        }
        FromPlugin::Disks => ToPlugin::Disks(disks()),
        FromPlugin::Drives => ToPlugin::Drives(drives()),
        FromPlugin::Mount(dev) => mount(&dev).map_or_else(ToPlugin::Error, ToPlugin::Text),
        FromPlugin::Uki(path) => match own_or(&path).and_then(|p| uki::info(&p).map_err(|e| e.to_string())) {
            Ok(i) => ToPlugin::Text(i.cmdline),
            Err(e) => ToPlugin::Error(e),
        },
        FromPlugin::Boot { title: what, kernel, initrd, cmdline, root } => {
            ToPlugin::Error(boot(what, &kernel, &initrd, &cmdline, &root))
        }
        FromPlugin::Restart => ToPlugin::Error(crate::power(crate::Power::Restart)),
        FromPlugin::Open(file) => open(k, file),
        FromPlugin::MayBoot => may_boot().map_or_else(|e| ToPlugin::Error(e.into()), |()| ToPlugin::Ok),
    }
}

/// The plugin this thread runs as, and whether one of its items was picked.
fn asker(m: &FromPlugin) -> Option<(usize, bool)> {
    // What is shown stays through a log line or a download.
    let keep = matches!(m, FromPlugin::Busy { .. } | FromPlugin::Get { .. } | FromPlugin::Log(_));
    IN.with(|i| {
        let mut i = i.borrow_mut();
        let i = i.as_mut()?;
        if !keep {
            i.busy = None;
        }
        Some((i.k, i.picked))
    })
}

fn on_screen(m: &FromPlugin) -> bool {
    matches!(
        m,
        FromPlugin::Choose { .. }
            | FromPlugin::Ask { .. }
            | FromPlugin::Busy { .. }
            | FromPlugin::Tell { .. }
            | FromPlugin::Show { .. }
            | FromPlugin::Boot { .. }
            | FromPlugin::Restart
            | FromPlugin::Open(_)
    )
}

fn choose(head: &str, items: &[Item], default: usize) -> ToPlugin {
    log!("{head}");
    let shown: Vec<ui::Item> = items.iter().map(ui_item).collect();
    if shown.is_empty() {
        return ToPlugin::Back;
    }
    let d = default.min(shown.len() - 1);
    match ui::choose(ui::Menu { title: head, entries: &shown, default: d, back: true, ..Default::default() }) {
        ui::Choice::Boot(i) => ToPlugin::Chose(i),
        _ => ToPlugin::Back,
    }
}

fn ask(label: &str, note: &str, text: &str, secret: bool) -> ToPlugin {
    log!("{label}?");
    let typed = match (secret, text.is_empty()) {
        (true, _) => ui::secret(title(), label, note),
        (false, true) => ui::ask(title(), label, note),
        (false, false) => ui::edit(title(), label, note, text),
    };
    typed.map_or(ToPlugin::Back, ToPlugin::Typed)
}

fn busy(text: &str, note: &str) -> ToPlugin {
    IN.with(|i| {
        let mut i = i.borrow_mut();
        let Some(i) = i.as_mut() else { return };
        match &mut i.busy {
            Some(b) => b.say(title(), text, note),
            None => i.busy = Some(ui::busy(title(), text, note)),
        }
    });
    ToPlugin::Ok
}

fn tell(label: &str, note: &str) -> ToPlugin {
    if !note.is_empty() {
        log!("{label}: {note}");
    }
    ui::tell(title(), label, note);
    ToPlugin::Ok
}

/// `file` to the other plugins, until one opens it.
fn open(k: usize, file: String) -> ToPlugin {
    let n = PLUGINS.lock().unwrap().len();
    let took = (0..n)
        .filter(|&o| o != k)
        .any(|o| matches!(call(o, true, Hook::Open(file.clone())), Answer::Roots(_) | Answer::Rescan));
    if took { ToPlugin::Ok } else { ToPlugin::Error("no plugin opens it".into()) }
}

#[cfg(feature = "net")]
fn resolve(host: &str) -> ToPlugin {
    match psboot_net::dns::resolve(host) {
        Ok(a) => ToPlugin::Text(a.to_string()),
        Err(e) => ToPlugin::Error(e.to_string()),
    }
}

#[cfg(not(feature = "net"))]
fn resolve(_: &str) -> ToPlugin {
    ToPlugin::Error("psboot has no network".into())
}

#[cfg(feature = "net")]
pub(super) fn download(url: &str, to: &str, max: u64, headers: &[String]) -> ToPlugin {
    match crate::network::get(url, Path::new(to), max, headers) {
        Ok(n) => ToPlugin::Text(n.to_string()),
        Err(e) => match http::status(&e) {
            Some(s) => ToPlugin::Status(abi::Status { code: s.code, authenticate: s.authenticate.clone() }),
            None => ToPlugin::Error(e.to_string()),
        },
    }
}

#[cfg(not(feature = "net"))]
pub(super) fn download(_: &str, _: &str, _: u64, _: &[String]) -> ToPlugin {
    ToPlugin::Error("psboot has no network".into())
}

fn disks() -> Vec<Disk> {
    let found = Sysfs.devices().into_iter().filter_map(|d| probe(&d).map(|f| (d, f)));
    found
        .map(|(d, f)| Disk { dev: d.display().to_string(), label: f.label, kind: f.kind.into(), uuid: f.uuid })
        .collect()
}

/// Every whole disk, blank ones too ([`psboot_blk::drives`]).
fn drives() -> Vec<abi::Drive> {
    let part = |p: psboot_blk::drives::Partition| abi::Part {
        n: p.n,
        start: p.start,
        size: p.size,
        name: p.name,
        kind: p.kind,
        fs: p.fs,
        label: p.label,
    };
    let drive = |d: psboot_blk::drives::Drive| abi::Drive {
        psboot: home::started_from(&d.name),
        name: d.name,
        size: d.size,
        sector: d.sector,
        removable: d.removable,
        usb: d.usb,
        model: d.model,
        table: d.table.name().into(),
        first: d.usable.0,
        end: d.usable.1,
        fs: d.fs,
        label: d.label,
        parts: d.parts.into_iter().map(part).collect(),
    };
    psboot_blk::drives::list().into_iter().map(drive).collect()
}

/// Mounts `dev` read-only under scratch::PLUGIN_MOUNTS, once; or an image file in a file system mounted there, by a loop device.
fn mount(dev: &str) -> Result<String, String> {
    let image = fs::canonicalize(dev).ok().filter(|p| p.starts_with(scratch::PLUGIN_MOUNTS) && p.is_file());
    let mut mounted = MOUNTED.lock().unwrap();
    if let Some((at, _)) = mounted.iter().find(|(_, i)| image.is_some() && *i == image) {
        return Ok(at.clone());
    }
    // Open until mounted.
    let looped = image.as_ref().map(|i| disk::loop_device(i).map_err(|e| format!("{dev}: {e}"))).transpose()?;
    let dev = looped.as_ref().map_or(Path::new(dev), |(d, _)| d.as_path());
    if looped.is_none() && !disks().iter().any(|d| Path::new(&d.dev) == dev) {
        return Err(format!("{}: no file system", dev.display()));
    }
    let at = format!("{}/{}", scratch::PLUGIN_MOUNTS, dev.file_name().unwrap_or_default().to_string_lossy());
    if !mounted.iter().any(|(m, _)| *m == at) {
        fs::create_dir_all(&at).map_err(|e| e.to_string())?;
        disk::peek_at(dev, &at, true).map_err(|e| e.to_string())?;
        mounted.push((at.clone(), image));
    }
    Ok(at)
}

/// Several initrds one after another, each from a 4-byte boundary, as GRUB puts them.
fn initrds<'a>(files: impl Iterator<Item = &'a str>) -> Result<PathBuf, String> {
    use std::io::Write;
    let to = PathBuf::from(scratch::PLUGIN_INITRD);
    fs::create_dir_all("/tmp").map_err(|e| e.to_string())?;
    let mut out = fs::File::create(&to).map(std::io::BufWriter::new).map_err(|e| e.to_string())?;
    let mut n = 0u64;
    for f in files {
        out.write_all(&[0; 3][..((4 - n % 4) % 4) as usize]).map_err(|e| e.to_string())?;
        n = n.next_multiple_of(4);
        let mut i = fs::File::open(f).map_err(|e| format!("{f}: {e}"))?;
        n += std::io::copy(&mut i, &mut out).map_err(|e| format!("{f}: {e}"))?;
    }
    out.flush().map_err(|e| e.to_string())?;
    Ok(to)
}

/// `path`, or for "" the file the running psboot was started from ([`home::image`]), on its partition mounted
/// read-only: a UKI of the running kernel's release.
fn own_or(path: &str) -> Result<PathBuf, String> {
    if !path.is_empty() {
        return Ok(path.into());
    }
    let none = "psboot does not know the file it was started from: no stub named it (StubImageIdentifier), as \
                psboot-stub does not over the network or on a disk without partitions";
    let (spec, file) = home::image().ok_or(none)?;
    let dev = disk::node(&spec).ok_or_else(|| format!("{spec}, which psboot was started from: not found"))?;
    let own = Path::new(&mount(&dev.display().to_string())?).join(&file);
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let uname = psboot_core::open_file(&own, 0).and_then(|mut f| uki::section(&mut f, 0, ".uname", 4096));
    match uname.map_err(|e| format!("{}: {e}", own.display()))? {
        Some(u) if String::from_utf8_lossy(&u).trim_end_matches('\0').trim() != release.trim() => {
            Err(format!("{}: not the psboot that is running, whose kernel is {}", own.display(), release.trim()))
        }
        _ => Ok(own),
    }
}

/// Whether [`boot`] would kexec what a plugin hands over; why not.
fn may_boot() -> Result<(), &'static str> {
    if crate::policy().typed_boot { Ok(()) } else { Err(crate::typed::REFUSED) }
}

/// Kexecs what a plugin handed over; returns why not.
fn boot(title: String, kernel: &str, initrd: &str, cmdline: &str, root: &str) -> String {
    if let Err(e) = may_boot() {
        return e.into();
    }
    if kernel == abi::RUNNING {
        return crate::boot::switch(&title, Path::new(initrd));
    }
    let given = match own_or(kernel) {
        Ok(g) => g,
        Err(e) => return e,
    };
    if !given.is_file() {
        return format!("{}: no such file", given.display());
    }
    if uki::info(&given).is_ok() {
        return boot_uki(title, &given, initrd, cmdline, root);
    }
    if kernel.is_empty() {
        return format!("{}: no UKI", given.display());
    }
    let files = if initrd.is_empty() {
        crate::typed::no_initrd().map(|none| (given.clone(), none))
    } else if initrd.contains('\n') {
        initrds(initrd.lines()).map(|i| (given.clone(), i))
    } else {
        Ok((given.clone(), PathBuf::from(initrd)))
    };
    let (kernel, initrd) = match files {
        Ok(f) => f,
        Err(e) => return e,
    };
    let options = cmdline.split_whitespace().map(String::from).collect();
    let (dev, spec) = (root.into(), root.into());
    let (id, extra, trusted) = (String::new(), vec![], false);
    let stub = crate::stub::Stub::other();
    launch(Boot { dev, spec, id, title, kernel, initrd, options, extra, file: given, trusted, stub })
}

/// Kexecs the UKI `given` as psboot boots a disk's, but for counting it, with `initrd`'s files (one a line) after
/// its own initrd and what is beside it; `cmdline` in place of its own, which an empty one keeps.
fn boot_uki(title: String, given: &Path, initrd: &str, cmdline: &str, root: &str) -> String {
    let at = |e: std::io::Error| format!("{}: {e}", given.display());
    // What is split, read and measured is one copy.
    let image = match crate::measure::staged(given, "plugin.efi") {
        Ok(i) => i,
        Err(e) => return at(e),
    };
    let split = uki::info(&image).and_then(|i| Ok((i.cmdline, uki::split(&image, Path::new(scratch::PLUGIN))?)));
    let (own, (kernel, own_initrd)) = match split {
        Ok(s) => s,
        Err(e) => return at(e),
    };
    let (files, mut more): (Vec<&str>, _) = (initrd.lines().filter(|l| !l.is_empty()).collect(), vec![]);
    for (n, &f) in files.iter().enumerate() {
        if !Path::new(f).is_file() {
            return format!("{f}: no such file");
        }
        match crate::measure::staged(Path::new(f), &format!("plugin-initrd-{n}")) {
            Ok(m) => more.push(m),
            Err(e) => return format!("{f}: {e}"),
        }
    }
    if !files.is_empty() {
        log!("with {}", files.join(", "));
    }
    let words = if cmdline.trim().is_empty() { own } else { cmdline.into() };
    let mut stub = crate::stub::Stub::plugin(given.into(), image, more);
    let (initrd, options) = stub.files(own_initrd, words.split_whitespace().map(String::from).collect());
    let (dev, spec, id, extra, trusted) = (root.into(), root.into(), String::new(), vec![], false);
    launch(Boot { dev, spec, id, title, kernel, initrd, options, extra, file: given.into(), trusted, stub })
}
