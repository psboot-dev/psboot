//! What a plugin asks of psboot: screens, disks and mounts, downloads, and an entry to boot.
use super::FILES;
use super::files::ui_item;
use super::objects::{IN, call, name_of, silence};
use crate::boot::launch;
use crate::{Boot, log, scratch, title, ui};
use psboot_blk::probe::probe;
use psboot_blk::root::{Disks, Sysfs};
use psboot_core::{disk, home, uki};
#[cfg(feature = "net")]
use psboot_net::http;
use psboot_plugin::{self as abi, Answer, Disk, FromPlugin, Hook, Item, Kernel, Launch, ToPlugin};
use std::fs;
use std::path::{Path, PathBuf};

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
        FromPlugin::Panic(t) => {
            let name = name_of(k);
            silence(k);
            crate::fail(format!("the {name} plugin panicked: {t}"))
        }
        FromPlugin::Choose { head, items, default } => choose(&head, &items, default),
        FromPlugin::Ask { label, note, text, secret } => ask(&label, &note, &text, secret),
        FromPlugin::Busy { text, note } => busy(&text, &note),
        FromPlugin::Tell { label, note } => tell(&label, &note),
        FromPlugin::Disks => ToPlugin::Disks(disks()),
        FromPlugin::Drives => ToPlugin::Drives(drives()),
        FromPlugin::Mount(dev) => mount(&dev).map_or_else(ToPlugin::Error, ToPlugin::Text),
        FromPlugin::Uki(path) => {
            let file = path.map_or_else(own, |p| Ok(p.into()));
            match file.and_then(|p: PathBuf| uki::info(&p).map_err(|e| e.to_string())) {
                Ok(i) => ToPlugin::Text(i.cmdline),
                Err(e) => ToPlugin::Error(e),
            }
        }
        FromPlugin::Boot(l) => ToPlugin::Error(boot(l)),
        FromPlugin::Restart => ToPlugin::Error(crate::power(crate::Power::Restart)),
        FromPlugin::Offers(file) => ToPlugin::Items(offers(k, file).into_iter().collect()),
        FromPlugin::Open(file) => open(k, file),
        FromPlugin::MayBoot => may_boot().map_or_else(|e| ToPlugin::Error(e.into()), |()| ToPlugin::Ok),
    }
}

/// The plugin this thread runs as, and whether one of its items was picked.
fn asker(m: &FromPlugin) -> Option<(usize, bool)> {
    IN.with(|i| {
        let mut i = i.borrow_mut();
        let i = i.as_mut()?;
        if ends_busy(m) {
            i.busy = None;
        }
        Some((i.k, i.picked))
    })
}

/// Whether it shows something of its own, or leaves the menu, in place of the plugin's [`busy`].
fn ends_busy(m: &FromPlugin) -> bool {
    matches!(
        m,
        FromPlugin::Choose { .. }
            | FromPlugin::Ask { .. }
            | FromPlugin::Tell { .. }
            | FromPlugin::Boot(_)
            | FromPlugin::Restart
            | FromPlugin::Open(_)
            | FromPlugin::Panic(_)
    )
}

fn on_screen(m: &FromPlugin) -> bool {
    matches!(
        m,
        FromPlugin::Choose { .. }
            | FromPlugin::Ask { .. }
            | FromPlugin::Busy { .. }
            | FromPlugin::Tell { .. }
            | FromPlugin::Boot(_)
            | FromPlugin::Restart
            | FromPlugin::Offers(_)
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

/// What the first of the plugins but `k` that does something with `file` calls it.
fn offers(k: usize, file: String) -> Option<Item> {
    let n = FILES.objects.lock().unwrap().len();
    (0..n).filter(|&o| o != k).find_map(|o| match call(o, false, Hook::Offers(file.clone())) {
        Answer::Items(i) => i.into_iter().next(),
        _ => None,
    })
}

/// `file` to the plugins but `k`, until one opens it; what that brought is what the item of `k` did.
fn open(k: usize, file: String) -> ToPlugin {
    let n = FILES.objects.lock().unwrap().len();
    let mut others = (0..n).filter(|&o| o != k).map(|o| call(o, true, Hook::Open(file.clone())));
    let Some(a) = others.find(|a| matches!(a, Answer::Done | Answer::Roots(_) | Answer::Rescan)) else {
        return ToPlugin::Error("no plugin opens it".into());
    };
    if a != Answer::Done {
        IN.with(|i| i.borrow_mut().iter_mut().for_each(|i| i.brought = Some(a.clone())));
    }
    ToPlugin::Ok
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
        Ok(n) => ToPlugin::Size(n),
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
    found.map(|(d, f)| Disk { dev: d.display().to_string(), label: f.label, fs: f.kind.into(), uuid: f.uuid }).collect()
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
        psboot: home::holds_own_dir(&d.name),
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
    let mut mounted = FILES.mounted.lock().unwrap();
    if let Some((at, _)) = mounted.iter().find(|(_, i)| image.is_some() && *i == image) {
        return Ok(at.clone());
    }
    let node = Path::new(dev);
    if image.is_none() && !Sysfs.devices().iter().any(|d| d == node) {
        return Err(format!("{dev}: no block device"));
    }
    // Open until mounted.
    let looped = image.as_ref().map(|i| disk::loop_device(i).map_err(|e| format!("{dev}: {e}"))).transpose()?;
    let dev = looped.as_ref().map_or(node, |(d, _)| d.as_path());
    let at = format!("{}/{}", scratch::PLUGIN_MOUNTS, dev.file_name().unwrap_or_default().to_string_lossy());
    if !mounted.iter().any(|(m, _)| *m == at) {
        if looped.is_none() && probe(dev).is_none() {
            return Err(format!("{}: no file system", dev.display()));
        }
        fs::create_dir_all(&at).map_err(|e| e.to_string())?;
        disk::peek_at(dev, &at, true).map_err(|e| e.to_string())?;
        mounted.push((at.clone(), image));
    }
    Ok(at)
}

/// Several initrds one after another, each from a 4-byte boundary, as GRUB puts them.
fn initrds(files: &[String]) -> Result<PathBuf, String> {
    use std::io::Write;
    let to = PathBuf::from(scratch::PLUGIN_INITRD);
    to.parent().map_or(Ok(()), fs::create_dir_all).map_err(|e| e.to_string())?;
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

/// The file the running psboot was started from ([`home::image`]), on its partition mounted read-only: a UKI of the
/// running kernel's release.
fn own() -> Result<PathBuf, String> {
    let none = "psboot does not know the file it was started from: no stub named it (StubImageIdentifier), as \
                psboot-stub does not over the network or on a disk without partitions";
    let (spec, file) = home::image().ok_or(none)?;
    let dev = disk::node(&spec).ok_or_else(|| format!("{spec}, which psboot was started from: not found"))?;
    let own = Path::new(&mount(&dev.display().to_string())?).join(&file);
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let uname = psboot_rt::open_file(&own, 0).and_then(|mut f| uki::section(&mut f, 0, ".uname", 4096));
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
fn boot(l: Launch) -> String {
    if let Err(e) = may_boot() {
        return e.into();
    }
    let given = match &l.kernel {
        Kernel::Running => {
            let [archive] = &l.initrd[..] else { return format!("{}: not one archive to start", l.title) };
            return crate::boot::switch(&l.title, Path::new(archive));
        }
        Kernel::Own => own(),
        Kernel::File(f) => Ok(f.into()),
    };
    let given: PathBuf = match given {
        Ok(g) => g,
        Err(e) => return e,
    };
    if let Some(f) = l.initrd.iter().map(Path::new).chain([given.as_path()]).find(|f| !f.is_file()) {
        return format!("{}: no such file", f.display());
    }
    if uki::info(&given).is_ok() {
        return boot_uki(l, &given);
    }
    if l.kernel == Kernel::Own {
        return format!("{}: no UKI", given.display());
    }
    let initrd = match &l.initrd[..] {
        [] => crate::typed::no_initrd(),
        [one] => Ok(one.into()),
        more => initrds(more),
    };
    let initrd = match initrd {
        Ok(i) => i,
        Err(e) => return e,
    };
    let (title, kernel, options) = (l.title, given.clone(), l.options.unwrap_or_default());
    let (dev, spec) = (l.root.clone().into(), l.root);
    let (id, extra, trusted) = (String::new(), vec![], false);
    let stub = crate::stub::Stub::other();
    launch(Boot { dev, spec, id, title, kernel, initrd, options, extra, file: given, trusted, stub })
}

/// Kexecs the UKI `given` as psboot boots a disk's, but for counting it, with `l`'s initrds after its own and what is
/// beside it; `l`'s options in place of its own.
fn boot_uki(l: Launch, given: &Path) -> String {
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
    let mut more = vec![];
    for (n, f) in l.initrd.iter().enumerate() {
        match crate::measure::staged(Path::new(f), &format!("plugin-initrd-{n}")) {
            Ok(m) => more.push(m),
            Err(e) => return format!("{f}: {e}"),
        }
    }
    if !l.initrd.is_empty() {
        log!("with {}", l.initrd.join(", "));
    }
    let options = l.options.unwrap_or_else(|| own.split_whitespace().map(String::from).collect());
    let mut stub = crate::stub::Stub::plugin(given.into(), image, more);
    let (initrd, options) = stub.files(own_initrd, options);
    let (title, dev, spec) = (l.title, l.root.clone().into(), l.root);
    let (id, extra, trusted) = (String::new(), vec![], false);
    launch(Boot { dev, spec, id, title, kernel, initrd, options, extra, file: given.into(), trusted, stub })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_screen_stays_through_a_search() {
        let file = || "/a".to_string();
        let search = [FromPlugin::Disks, FromPlugin::Drives, FromPlugin::Mount(file()), FromPlugin::Uki(Some(file()))];
        assert!(!search.iter().any(ends_busy));
        assert!(!ends_busy(&FromPlugin::MayBoot) && !ends_busy(&FromPlugin::Offers(file())));
        assert!(ends_busy(&FromPlugin::Tell { label: file(), note: String::new() }) && ends_busy(&FromPlugin::Restart));
    }
}
