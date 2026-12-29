//! Entries over the network: a list at a URL with its files and pins, PXELINUX's configuration, a URL typed in the menu.
use super::trust::{file_url, pinned, sha256_hex};
use super::up::ready;
use super::{ASKED, DIR, FETCHING, Fetched, HTTP, LIST_MAX, PXE, Pins, TFTP, TYPED};
use crate::{log, scratch};
use psboot_bootcfg::syslinux;
use psboot_core::cpio;
use psboot_net::{self as net, http, tftp};
use std::path::{Path, PathBuf};

/// A file the server names and where it goes: below `dir`, whatever the name.
pub(super) fn local<'a>(dir: &Path, f: &'a str) -> Result<(&'a str, PathBuf), String> {
    let f = f.trim_start_matches('/');
    let to = cpio::under(dir, f).ok_or_else(|| format!("{f}: not a path below the list"))?;
    Ok((f, to))
}

/// The entry files a list names, into `dir`; the files it pins.
fn listed(url: &str, list: &str, dir: &Path) -> Result<Pins, String> {
    let (files, pins) = parse(list, dir)?;
    for f in files {
        let (f, to) = local(dir, f)?;
        fetch(&file_url(url, f, pins.contains_key(&below(dir, &to)))?, &to)?;
        pinned(&pins, dir, f, &to)?;
    }
    Ok(pins)
}

/// What `fill` fetches into `new`, which then takes the place of `dir`; nothing of a fetch that failed stays.
pub(super) fn fresh<T>(new: &Path, dir: &Path, fill: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    let _ = std::fs::remove_dir_all(new);
    let got = std::fs::create_dir_all(new).map_err(|e| e.to_string()).and_then(|()| fill(new));
    if got.is_ok() {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::rename(new, dir).map_err(|e| e.to_string())?;
    } else {
        let _ = std::fs::remove_dir_all(new);
    }
    got
}

/// A list's entry files and pins, for files below `dir`.
pub(super) fn parse<'a>(list: &'a str, dir: &Path) -> Result<(Vec<&'a str>, Pins), String> {
    let mut pins = Pins::new();
    let mut files = vec![];
    for l in list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let Some(pin) = l.strip_prefix("sha256 ") else {
            files.push(l);
            continue;
        };
        let bad = || format!("{l}: not sha256 <file> <64 hex digits>");
        let [f, hex] = pin.split_whitespace().collect::<Vec<_>>()[..] else { return Err(bad()) };
        let (_, to) = local(dir, f)?;
        pins.insert(below(dir, &to), sha256_hex(hex).ok_or_else(bad)?);
    }
    Ok((files, pins))
}

pub(super) fn below(dir: &Path, to: &Path) -> PathBuf {
    to.strip_prefix(dir).unwrap_or(to).into()
}

/// The file name a unified kernel image at `url` gets.
pub(super) fn uki_name(url: &str) -> String {
    let last = url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().unwrap_or_default();
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let name: String = last.trim_end_matches(".efi").chars().filter(|c| ok(*c)).collect();
    format!("{}.efi", if name.trim_matches('.').is_empty() { "typed" } else { &name })
}

/// What is at a URL typed in the menu, into TYPED in place of what was there: a unified kernel image is its one
/// entry (true), else it is a list of entries as psboot.url= names one (with its pins).
pub(super) fn typed(url: &str) -> Result<(bool, Pins), String> {
    fresh(Path::new(scratch::NET_TYPING), Path::new(TYPED), |new| {
        let to = new.join("EFI/Linux").join(uki_name(url));
        fetch(url, &to)?;
        let whole = psboot_core::uki::info(&to).is_ok();
        let mut pins = Pins::new();
        if !whole {
            let neither = || format!("{url}: neither a unified kernel image nor a list of entries");
            let short = std::fs::metadata(&to).is_ok_and(|m| m.len() <= LIST_MAX as u64);
            let list = short.then(|| std::fs::read_to_string(&to).ok()).flatten();
            let _ = std::fs::remove_dir_all(new);
            pins = listed(url, &list.ok_or_else(neither)?, new)?;
            if !crate::bls::Mounted(new).found() {
                return Err(format!("{url}: no entries in its list"));
            }
        }
        Ok((whole, pins))
    })
}

/// Brings the network up and fetches the entries into DIR.
pub(super) fn entries(url: Option<String>) -> Fetched {
    let (i, lease) = net::lease().or_else(|| net::up(ASKED)).ok_or_else(|| match net::status() {
        s if s.is_empty() => "no network".into(),
        s => format!("no address ({s})"),
    })?;
    // Beside what follows, which does not wait for it.
    #[cfg(feature = "install")]
    std::thread::spawn(crate::install::set_clock);
    fresh(Path::new(FETCHING), Path::new(DIR), |dir| {
        let Some(url) = url.or(lease.bootfile.clone().filter(|b| b.contains("://"))) else {
            return pxe(&i, &lease, dir);
        };
        let pins = listed(&url, &text(&url)?, dir)?;
        Ok((url.clone(), url, pins))
    })
}

/// PXELINUX's configuration from the boot server, in the boot file's directory, as PXELINUX looks for it; its
/// entries into `dir`.
fn pxe(i: &str, l: &net::Lease, into: &Path) -> Fetched {
    let (Some(server), Some(boot)) = (&l.next, &l.bootfile) else {
        return Err("no psboot.url and no boot file".into());
    };
    let root = format!("tftp://{server}/");
    let dir = boot.trim_start_matches('/').rsplit_once('/').map_or(String::new(), |(d, _)| format!("{d}/"));
    let mac = net::mac(i).map_err(|e| e.to_string())?;
    let mut found = None;
    for n in syslinux::pxe_names(mac, l.ip.octets()) {
        let url = format!("{root}{dir}pxelinux.cfg/{n}");
        match tftp::text(&url) {
            Ok(t) => {
                found = Some((url, t));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Err(format!("{url}: {e}")),
            Err(_) => {}
        }
    }
    let (url, cfg) = found.ok_or_else(|| format!("{root}{dir}pxelinux.cfg/: none for this machine"))?;
    // Relative to the boot file's directory; `/` and `::` start at the server's root.
    let path = |p: &str| match p.strip_prefix("::").or(p.strip_prefix('/')) {
        Some(a) => format!("/{a}"),
        None => format!("/{dir}{p}"),
    };
    let mut n = 0;
    let mut include = |f: &str| tftp::text(&format!("{root}{}", &path(f)[1..])).ok();
    for e in syslinux::entries(&cfg, &mut include) {
        if e.kernel.contains("://") || e.initrd.iter().any(|i| i.contains("://")) {
            log!("network: {}: a URL, not a file on the server", e.label);
            continue;
        }
        let mut options = e.append.clone();
        if e.bootif {
            let m: Vec<String> = mac.iter().map(|b| format!("{b:02x}")).collect();
            options = format!("{options} BOOTIF=01-{}", m.join("-")).trim().to_string();
        }
        let mut conf = format!("title {}\nsort-key {PXE}{n:03}\nlinux {}\n", e.title, path(&e.kernel));
        conf.extend(e.initrd.iter().map(|i| format!("initrd {}\n", path(i))));
        conf.push_str(&format!("options {options}\n"));
        let file = |id: &str| local(into, &format!("loader/entries/{id}.conf")).map(|(_, to)| to);
        let id = pxe_id(&e.label, n, |id| file(id).is_ok_and(|f| f.exists()));
        let to = file(&id)?;
        std::fs::create_dir_all(to.parent().unwrap_or(into)).map_err(|e| e.to_string())?;
        std::fs::write(&to, conf).map_err(|e| e.to_string())?;
        n += 1;
    }
    if n == 0 {
        return Err(format!("{url}: no Linux entries"));
    }
    Ok((url, root, Pins::new()))
}

/// The id of PXELINUX's entry `label`, the `n`th: its label with what is not a letter, a digit or `.` as `-`, and
/// a number after it where that is `taken` by another.
pub(super) fn pxe_id(label: &str, n: usize, taken: impl Fn(&str) -> bool) -> String {
    let named: String = label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '-' }).collect();
    let first = format!("{PXE}{named}");
    let mut id = first.clone();
    for k in n.. {
        if !taken(&id) {
            break;
        }
        id = format!("{first}-{k}");
    }
    id
}

/// `url` into the file `to`, in memory, the network up for it first ([`get`]): by HTTP or TFTP, else by a plugin.
pub fn fetch(url: &str, to: &Path) -> Result<u64, String> {
    download(url, to, u64::MAX, &[])
}

/// `url` into the file `to`, in memory, `max` bytes at most, asked with `headers`: by HTTP or TFTP, else by a
/// plugin.
pub fn download(url: &str, to: &Path, max: u64, headers: &[String]) -> Result<u64, String> {
    get(url, to, max, headers).map_err(|e| format!("{url}: {e}"))
}

/// [`download`], a server's refusal an [`http::Status`] in the error.
pub fn get(url: &str, to: &Path, max: u64, headers: &[String]) -> std::io::Result<u64> {
    ready();
    let max = max.min(psboot_rt::room());
    if url.starts_with(HTTP) {
        return http::file(url, to, max, headers);
    }
    if url.starts_with(TFTP) {
        return tftp::file(url, to, max);
    }
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    #[cfg(feature = "plugins")]
    if let Some(r) = crate::plugins::get(url, to, max, headers) {
        return r;
    }
    Err(std::io::Error::other(match url.starts_with(super::HTTPS) {
        true => https_needs(&super::psb("https"), &left_out()),
        false => "no plugin takes it".into(),
    }))
}

/// The .psb files left out, and why.
fn left_out() -> Vec<(String, String)> {
    #[cfg(feature = "plugins")]
    return psboot_psb::left_out().into_iter().chain(crate::plugins::others()).collect();
    #[cfg(not(feature = "plugins"))]
    vec![]
}

/// Why https:// is not to be had without the plugin file `psb`: it is missing, or was `left` out.
pub(super) fn https_needs(psb: &str, left: &[(String, String)]) -> String {
    match left.iter().rfind(|(name, _)| name == psb) {
        Some((_, why)) => format!("https needs {psb}, which was left out: {why}"),
        None => format!("https needs {psb} in psboot/plugins"),
    }
}

/// A list of entries.
fn text(url: &str) -> Result<String, String> {
    if url.starts_with(HTTP) {
        return http::text(url).map_err(|e| format!("{url}: {e}"));
    }
    if url.starts_with(TFTP) {
        return tftp::text(url).map_err(|e| format!("{url}: {e}"));
    }
    let to = Path::new(scratch::NET_LIST);
    download(url, to, LIST_MAX as u64, &[])?;
    let t = std::fs::read(to).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(to);
    if t.len() > LIST_MAX {
        return Err(format!("{url}: too big"));
    }
    String::from_utf8(t).map_err(|_| format!("{url}: not text"))
}
