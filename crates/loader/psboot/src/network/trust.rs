//! What is trusted of what came over the network: https, pins, Secure Boot.
use super::fetch::below;
use super::{HTTPS, Pins};
use psboot_net::http;
use std::path::Path;

/// Where the list at `base` has its file `f`. https vouches for a list and for what it names on https: a file
/// it names elsewhere it must pin.
pub(super) fn file_url(base: &str, f: &str, pinned: bool) -> Result<String, String> {
    let url = http::join(base, f);
    if base.starts_with(HTTPS) && !url.starts_with(HTTPS) && !pinned {
        return Err(format!("{url}: not https:// as its list is, and the list does not pin it"));
    }
    Ok(url)
}

pub(super) fn sha256_hex(h: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    if h.len() != 64 || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    for (o, i) in out.iter_mut().zip((0..64).step_by(2)) {
        *o = u8::from_str_radix(&h[i..i + 2], 16).ok()?;
    }
    Some(out)
}

/// Whether the file `f`, fetched to `to` below `dir`, is what `pins` say if they name it; one that is not goes.
pub(super) fn pinned(pins: &Pins, dir: &Path, f: &str, to: &Path) -> Result<(), String> {
    let Some(want) = pins.get(&below(dir, to)) else { return Ok(()) };
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let mut r = std::fs::File::open(to).map_err(|e| format!("{f}: {e}"))?;
    let mut b = vec![0u8; 1 << 16];
    loop {
        match std::io::Read::read(&mut r, &mut b).map_err(|e| format!("{f}: {e}"))? {
            0 => break,
            n => h.update(&b[..n]),
        }
    }
    if h.finalize()[..] != want[..] {
        let _ = std::fs::remove_file(to);
        return Err(format!("{f}: not what the list pins (sha256)"));
    }
    Ok(())
}

/// A URL's scheme and server.
pub(super) fn origin(url: &str) -> &str {
    let host = url.find("://").map_or(0, |i| i + 3);
    &url[..url[host..].find('/').map_or(url.len(), |i| host + i)]
}

/// Why an entry whose files come from `base` is not to be trusted. One is when the user named its server
/// (`named`: psboot.url=) and https vouches for that server, or when Secure Boot checks all of it: a unified
/// kernel image (`uki`), locked down (`locked`).
pub(super) fn doubt(base: &str, named: bool, uki: bool, locked: bool) -> Option<String> {
    let https = base.starts_with(HTTPS);
    if (uki && locked) || (named && https) {
        return None;
    }
    let from = origin(base);
    let mut why = match https {
        true => {
            format!("{from} is a server this network named, not psboot.url=:\nanyone on it can have named another.")
        }
        false => format!("Nothing checks what comes from {from}:\nanyone on this network can have put it there."),
    };
    if locked {
        why += "\nSecure Boot checks its kernel, not its initrd or arguments.";
    }
    Some(why)
}

/// [`doubt`] of an entry: `source` is where its root's files come from and whether the user named that (none: a
/// disk), `url` its uki-url. A uki-url is where what boots comes from, named by an entry that is the user's own
/// when its source is one to trust.
pub(super) fn entry_doubt(
    source: Option<(String, bool)>,
    url: Option<&str>,
    uki: bool,
    locked: bool,
) -> Option<String> {
    match (source, url) {
        (source, Some(url)) => {
            let named = source.is_none_or(|(base, named)| doubt(&base, named, false, false).is_none());
            doubt(url, named, true, locked)
        }
        (Some((base, named)), None) => doubt(&base, named, uki, locked),
        (None, None) => None,
    }
}

/// Whether the entry `id` in `dir` is a unified kernel image. Found by its id: the directory may have more files
/// than when its root was made.
pub(super) fn is_uki(dir: &Path, id: &str) -> bool {
    let r = crate::bls::Mounted(dir);
    r.entries().iter().find(|(c, e)| r.entry_id(c, e) == id).is_some_and(|(_, e)| e.linux.is_empty())
}
