//! A layer's tar into the image, top layer first: an entry is kept only when no upper layer has its path or
//! whited it out, so nothing is unpacked twice.
use crate::squashfs::{self, Kind, Meta, NAME_MAX, Out, Writer};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Where bytes come from: 0 at the end.
pub trait Read {
    fn read(&mut self, b: &mut [u8]) -> Result<usize, String>;
}

fn exact(r: &mut dyn Read, mut b: &mut [u8]) -> Result<bool, String> {
    let mut first = true;
    while !b.is_empty() {
        let n = r.read(b)?;
        if n == 0 {
            return if first { Ok(false) } else { Err("the layer ends inside an entry".into()) };
        }
        first = false;
        b = &mut b[n..];
    }
    Ok(true)
}

/// What upper layers whited out.
#[derive(Default)]
pub struct Gone {
    paths: BTreeSet<String>,
    opaque: BTreeSet<String>,
}

impl Gone {
    /// Whether `path` is a whiteout, which this then holds.
    fn whiteout(&mut self, path: &str) -> bool {
        let (dir, base) = path.rsplit_once('/').unwrap_or(("", path));
        if base == ".wh..wh..opq" {
            self.opaque.insert(dir.to_string());
        } else if let Some(b) = base.strip_prefix(".wh.") {
            self.paths.insert(if dir.is_empty() { b.to_string() } else { format!("{dir}/{b}") });
        }
        base.starts_with(".wh.")
    }

    /// Whether `p`, or a directory it is in, was whited out.
    fn hides(&self, p: &str) -> bool {
        let under_opaque_root = !p.is_empty() && self.opaque.contains("");
        under_opaque_root
            || p.match_indices('/').map(|(i, _)| i).chain([p.len()]).any(|i| {
                let a = &p[..i];
                self.paths.contains(a) || (i < p.len() && self.opaque.contains(a))
            })
    }
}

/// A header's number: octal, or base-256; an empty field is 0.
fn number(b: &[u8]) -> Result<u64, String> {
    if b.first().is_some_and(|&c| c & 0x80 != 0) {
        return Ok(b[1..].iter().fold((b[0] & 0x7f) as u64, |v, &c| (v << 8) | c as u64));
    }
    let pad = |c: &u8| matches!(c, 0 | b' ');
    let start = b.iter().position(|c| !pad(c)).unwrap_or(b.len());
    let s = b[start..].split(|&c| c == 0).next().unwrap_or_default().trim_ascii_end();
    if s.is_empty() {
        return Ok(0);
    }
    let n = core::str::from_utf8(s).ok().and_then(|s| u64::from_str_radix(s, 8).ok());
    n.ok_or_else(|| "a tar header with a number that is not one".into())
}

/// A name or a link target up to its first NUL: a layer whose names are not UTF-8 is refused, as the image's tree
/// keeps names as text.
fn text(b: &[u8]) -> Result<String, String> {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    utf8(&b[..end])
}

fn utf8(b: &[u8]) -> Result<String, String> {
    String::from_utf8(b.to_vec()).map_err(|_| {
        let shown: String = String::from_utf8_lossy(b).chars().take(64).collect();
        format!("{shown}: a name that is not UTF-8 in a layer")
    })
}

/// What squashfs and Linux take: an xattr's name and value, a symlink's target, and all of one file's xattrs.
const XATTR_NAME_MAX: usize = 255;
const XATTR_VALUE_MAX: usize = 64 << 10;
const LINK_MAX: usize = 4095;
const XATTRS_MAX: usize = 256 << 10;

/// The deepest path taken: each level is a node, and a step down the stack as the image is written.
const DEPTH_MAX: usize = 256;

/// A member's path from the image's root, `/` and `./` in front dropped; `..` could reach out of it, so it and `.`
/// are refused anywhere else.
fn norm(p: &str) -> Result<String, String> {
    let parts: Vec<&str> = p.split('/').filter(|c| !c.is_empty()).skip_while(|&c| c == ".").collect();
    if parts.iter().any(|&c| c == "." || c == "..") {
        return Err(format!("{p}: . or .. in a layer's path"));
    }
    if parts.len() > DEPTH_MAX || parts.iter().any(|c| c.len() > NAME_MAX) {
        let start: String = p.chars().take(64).collect();
        return Err(format!("{start}…: a path too deep or a name too long in a layer"));
    }
    Ok(parts.join("/"))
}

/// The first record of a pax header, `<its length> <key>=<value>\n`: key, value, and what follows it.
fn record(b: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let sp = b.iter().position(|&c| c == b' ')?;
    let n = core::str::from_utf8(&b[..sp]).ok()?.parse::<usize>().ok()?;
    let rec = b.get(sp + 1..n)?.strip_suffix(b"\n")?;
    let eq = rec.iter().position(|&c| c == b'=').filter(|&eq| eq > 0)?;
    Some((&rec[..eq], &rec[eq + 1..], &b[n..]))
}

/// What a pax header says.
#[derive(Default)]
struct Pax {
    path: Option<String>,
    link: Option<String>,
    size: Option<u64>,
    uid: Option<u32>,
    gid: Option<u32>,
    mtime: Option<u32>,
    xattrs: Vec<(String, Vec<u8>)>,
    /// GNU.sparse. keys: a sparse file, whose data is not its bytes.
    sparse: bool,
}

impl Pax {
    fn parse(&mut self, mut b: &[u8]) -> Result<(), String> {
        while !b.is_empty() {
            let (k, v, rest) = record(b).ok_or("a damaged pax header in a layer")?;
            b = rest;
            let k = utf8(k)?;
            let bad = || format!("a pax header whose {k} is not a number in a layer");
            let num = || core::str::from_utf8(v).ok().and_then(|n| n.parse::<u64>().ok()).ok_or_else(bad);
            let id = || num().and_then(|n| u32::try_from(n).map_err(|_| bad()));
            match &*k {
                // The header's own field holds.
                "path" | "linkpath" | "size" | "uid" | "gid" | "mtime" if v.is_empty() => {}
                "path" => self.path = Some(utf8(v)?),
                "linkpath" => self.link = Some(utf8(v)?),
                "size" => self.size = Some(num()?),
                "uid" => self.uid = Some(id()?),
                "gid" => self.gid = Some(id()?),
                "mtime" => {
                    // Seconds, with a fraction or before 1970; squashfs has 32 bits from there.
                    let whole = v.split(|&c| c == b'.').next().unwrap_or_default();
                    let n = core::str::from_utf8(whole).ok().and_then(|n| n.parse::<i64>().ok()).ok_or_else(bad)?;
                    self.mtime = Some(n.clamp(0, u32::MAX as i64) as u32);
                }
                k if k.starts_with("GNU.sparse.") => self.sparse = true,
                k => {
                    if let Some(name) = k.strip_prefix("SCHILY.xattr.") {
                        if name.len() > XATTR_NAME_MAX || v.len() > XATTR_VALUE_MAX {
                            let shown: String = name.chars().take(64).collect();
                            return Err(format!("{shown}: an xattr name or value longer than Linux takes in a layer"));
                        }
                        let total: usize = self.xattrs.iter().map(|(k, v)| k.len() + v.len()).sum();
                        if total + name.len() + v.len() > XATTRS_MAX {
                            return Err(format!(
                                "more than {} KiB of xattrs for one entry in a layer",
                                XATTRS_MAX >> 10
                            ));
                        }
                        self.xattrs.push((name.to_string(), v.to_vec()));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Files kept aside as they go into the image too: the kernel, and the modules the live system starts with.
pub trait Keep {
    fn wants(&mut self, path: &str) -> bool;
    /// An error when `size` more bytes are more than it keeps.
    fn fits(&mut self, size: u64) -> Result<(), String>;
    fn got(&mut self, path: &str, data: Vec<u8>);
    /// An error when memory runs out; asked as the image grows.
    fn room(&mut self) -> Result<(), String>;
}

/// How much of a layer goes by between two [`Keep::room`]s.
const ROOM_EVERY: u64 = 16 << 20;

#[derive(Default)]
struct Seen(u64);

impl Seen {
    fn more(&mut self, n: u64, keep: &mut dyn Keep) -> Result<(), String> {
        let before = self.0 / ROOM_EVERY;
        self.0 += n;
        if self.0 / ROOM_EVERY == before { Ok(()) } else { keep.room() }
    }
}

/// A tar entry: its header, its data still to read.
struct Entry {
    path: String,
    kind: u8,
    link: String,
    size: u64,
    m: Meta,
    /// A device's number.
    dev: u32,
}

impl Entry {
    fn file(&self) -> bool {
        matches!(self.kind, b'0' | 0 | b'7')
    }

    /// The memory its header takes, about.
    fn weight(&self) -> u64 {
        let xattrs: usize = self.m.xattrs.iter().map(|(k, v)| k.len() + v.len()).sum();
        (512 + self.path.len() + self.link.len() + xattrs) as u64
    }
}

/// Whether a tar header's checksum is the sum of its bytes, its own 8 as spaces: unsigned, or signed as some old
/// tars have it.
fn summed(h: &[u8; 512]) -> bool {
    let (mut unsigned, mut signed) = (0u64, 0i64);
    for (i, &c) in h.iter().enumerate() {
        let c = if (148..156).contains(&i) { b' ' } else { c };
        unsigned += c as u64;
        signed += c as i8 as i64;
    }
    number(&h[148..156]).is_ok_and(|want| want == unsigned || want as i64 == signed)
}

/// A tar's entries, pax and GNU long names folded in.
#[derive(Default)]
struct Entries {
    pax: Pax,
    long: Option<String>,
    long_link: Option<String>,
}

impl Entries {
    fn next(&mut self, r: &mut dyn Read) -> Result<Option<Entry>, String> {
        let mut h = [0u8; 512];
        loop {
            if !exact(r, &mut h)? {
                return Ok(None);
            }
            // Two blocks of zeros end the archive, whatever follows them.
            if h.iter().all(|&c| c == 0) {
                if !exact(r, &mut h)? || h.iter().all(|&c| c == 0) {
                    return Ok(None);
                }
                return Err("a lone block of zeros between a layer's entries".into());
            }
            if !summed(&h) {
                return Err("a tar header whose checksum is wrong".into());
            }
            let size = number(&h[124..136])?;
            let kind = h[156];
            if matches!(kind, b'x' | b'g' | b'L' | b'K') {
                if size > 1 << 20 {
                    return Err("a tar header too big".into());
                }
                let mut d = vec![0u8; size.next_multiple_of(512) as usize];
                if !exact(r, &mut d)? {
                    return Err("the layer ends inside an entry".into());
                }
                let d = &d[..size as usize];
                match kind {
                    b'x' => self.pax.parse(d)?,
                    b'L' => self.long = Some(text(d)?),
                    b'K' => self.long_link = Some(text(d)?),
                    _ => {}
                }
                continue;
            }
            let pax = &mut self.pax;
            let posix = &h[257..263] == b"ustar\0";
            let name = match self.long.take().or(pax.path.take()) {
                Some(n) => n,
                None => {
                    let n = text(&h[..100])?;
                    let prefix = if posix { text(&h[345..500])? } else { String::new() };
                    if prefix.is_empty() { n } else { format!("{prefix}/{n}") }
                }
            };
            let link = match self.long_link.take().or(pax.link.take()) {
                Some(l) => l,
                None => text(&h[157..257])?,
            };
            if core::mem::take(&mut pax.sparse) || kind == b'S' {
                return Err(format!("{name}: a sparse file in a layer, which psboot does not unpack"));
            }
            // As old tars have a directory.
            let kind = if kind == 0 && name.ends_with('/') { b'5' } else { kind };
            if link.len() > LINK_MAX {
                return Err(format!("{name}: a link target longer than Linux takes in a layer"));
            }
            let m = Meta {
                mode: number(&h[100..108])? as u32,
                uid: pax.uid.take().unwrap_or(number(&h[108..116])? as u32),
                gid: pax.gid.take().unwrap_or(number(&h[116..124])? as u32),
                mtime: pax.mtime.take().unwrap_or(number(&h[136..148])? as u32),
                xattrs: core::mem::take(&mut pax.xattrs),
            };
            let size = pax.size.take().unwrap_or(size);
            // Links, devices, directories and FIFOs are their header; any other type, known or not, has data.
            let size = if matches!(kind, b'1'..=b'6') { 0 } else { size };
            let dev = match kind {
                b'3' | b'4' => squashfs::dev(number(&h[329..337])? as u32, number(&h[337..345])? as u32),
                _ => 0,
            };
            return Ok(Some(Entry { path: norm(&name)?, kind, link, size, m, dev }));
        }
    }
}

/// The rest of an entry's data, and its padding to the next 512 bytes, to `to`.
fn data(
    r: &mut dyn Read,
    n: u64,
    buf: &mut [u8],
    to: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    copy(r, n, buf, to)?;
    let pad = (n.wrapping_neg() % 512) as usize;
    if pad > 0 && !exact(r, &mut buf[..pad])? {
        return Err("the layer ends inside an entry".into());
    }
    Ok(())
}

/// [`data`] of `e`, counted in `seen`: to `to`, and when `keep` has room for `copies` of it, one of them.
fn kept(
    (r, buf): (&mut dyn Read, &mut [u8]),
    e: &Entry,
    (seen, keep): (&mut Seen, &mut dyn Keep),
    copies: usize,
    to: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<Option<Vec<u8>>, String> {
    let mut copy = None;
    if copies > 0 {
        keep.fits(e.size.saturating_mul(copies as u64))?;
        copy = Some(Vec::new());
    }
    data(r, e.size, buf, &mut |b| {
        if let Some(k) = &mut copy {
            k.extend_from_slice(b);
        }
        seen.more(b.len() as u64, keep)?;
        to(b)
    })?;
    Ok(copy)
}

/// Files and their hard links.
type Links = BTreeMap<String, Vec<String>>;

fn link(l: &mut Links, file: &str, path: &str) {
    l.entry(file.into()).or_default().push(path.into());
}

/// The links of what `e` is.
fn of<'a>(l: &'a Links, e: &Entry) -> &'a [String] {
    l.get(&e.path).map_or(&[], |l| l)
}

/// What [`links`] reads a layer again for: hard links whose target the layer did not keep (an upper layer has or
/// hid its path), and hard links kept aside, their data gone by with their file.
#[derive(Default)]
pub struct Later {
    links: Links,
    keep: Links,
}

impl Later {
    pub fn is_empty(&self) -> bool {
        self.links.is_empty() && self.keep.is_empty()
    }
}

/// One layer from `r` into `w`, under what `gone` holds; then adds its own whiteouts to `gone`. Returns what
/// [`links`] reads the layer again for.
pub fn unpack<O: Out>(
    r: &mut dyn Read,
    w: &mut Writer<O>,
    gone: &mut Gone,
    keep: &mut dyn Keep,
) -> Result<Later, String> {
    let mut own = Gone::default();
    let mut mine = BTreeSet::new();
    let mut entries = Entries::default();
    let mut buf = vec![0u8; 64 << 10];
    // The paths this layer has that are not its own in the image, each with the path of its file: itself, or for a
    // hard link its target.
    let mut aside = BTreeMap::new();
    // The hard links that are the layer's own in the image, each with its file's path: a link may name another.
    let mut files = BTreeMap::new();
    let mut later = Later::default();
    let mut seen = Seen::default();
    while let Some(e) = entries.next(r)? {
        seen.more(e.weight(), keep)?;
        let node = put(w, gone, &mut own, &mut mine, &e)?;
        match node {
            Some(Put::Node) if e.file() => {
                let copies = usize::from(keep.wants(&e.path));
                if let Some(k) = kept((r, &mut buf), &e, (&mut seen, keep), copies, &mut |b| w.data(b))? {
                    keep.got(&e.path, k);
                }
                continue;
            }
            node if e.kind == b'1' => {
                let ours = |w: &Writer<O>, p: &str| w.find(p).filter(|n| mine.contains(n));
                let to = norm(&e.link)?;
                let to = if ours(w, &to).is_some() { Some(to) } else { aside.get(&to).cloned() };
                let Some(to) = to else {
                    // Nothing is missing when the link is hidden itself, or a whiteout.
                    if node.is_none() {
                        continue;
                    }
                    return Err(format!(
                        "{}: a hard link to {}, which its layer does not have before it",
                        e.path, e.link
                    ));
                };
                if node.is_none() {
                    aside.insert(e.path, to);
                    continue;
                }
                let file = files.get(&to).unwrap_or(&to).clone();
                if keep.wants(&e.path) {
                    link(&mut later.keep, &file, &e.path);
                }
                if let Some(n) = ours(w, &to) {
                    if let Some((dir, base)) = split(w, &e.path) {
                        w.link(dir, base, n)?;
                        files.insert(e.path, file);
                    }
                } else {
                    link(&mut later.links, &to, &e.path);
                    aside.insert(e.path, to);
                }
                continue;
            }
            None if e.kind != b'5' => {
                aside.insert(e.path.clone(), e.path);
            }
            _ => {}
        }
        data(r, e.size, &mut buf, &mut |_| Ok(()))?;
    }
    gone.paths.extend(own.paths);
    gone.opaque.extend(own.opaque);
    Ok(later)
}

/// One layer from `r` to `keep` alone, nothing written: the files it wants that no upper layer whited out, then the
/// layer's own whiteouts added to `gone`. A path an upper layer has is the keep's to leave out: it sees each layer's
/// files before the next one down. Returns the hard links it wants (a layer made from an ostree commit has every
/// file as one), which [`keep_links`] reads the layer again for.
pub fn keep_only(r: &mut dyn Read, gone: &mut Gone, keep: &mut dyn Keep) -> Result<Later, String> {
    let mut own = Gone::default();
    let mut later = Later::default();
    // Each hard link's path with its file's: a link may name another.
    let mut files = BTreeMap::new();
    let mut entries = Entries::default();
    let mut buf = vec![0u8; 64 << 10];
    let mut seen = Seen::default();
    while let Some(e) = entries.next(r)? {
        seen.more(e.weight(), keep)?;
        let wanted = !own.whiteout(&e.path) && !gone.hides(&e.path);
        if e.kind == b'1' {
            let to = norm(&e.link)?;
            let to = files.get(&to).cloned().unwrap_or(to);
            if wanted && keep.wants(&e.path) {
                link(&mut later.keep, &to, &e.path);
            }
            files.insert(e.path.clone(), to);
        }
        let copies = usize::from(e.file() && wanted && keep.wants(&e.path));
        if let Some(k) = kept((r, &mut buf), &e, (&mut seen, keep), copies, &mut |_| Ok(()))? {
            keep.got(&e.path, k);
        }
    }
    gone.paths.extend(own.paths);
    gone.opaque.extend(own.opaque);
    Ok(later)
}

/// The files of `later` from the layer `r` again, to `keep` under their links' paths.
pub fn keep_links(r: &mut dyn Read, later: &Later, keep: &mut dyn Keep) -> Result<(), String> {
    let mut entries = Entries::default();
    let mut buf = vec![0u8; 64 << 10];
    let mut seen = Seen::default();
    while let Some(e) = entries.next(r)? {
        seen.more(e.weight(), keep)?;
        let wanted = if e.file() { of(&later.keep, &e) } else { &[] };
        if let Some(k) = kept((r, &mut buf), &e, (&mut seen, keep), wanted.len(), &mut |_| Ok(()))? {
            wanted.iter().for_each(|p| keep.got(p, k.clone()));
        }
    }
    Ok(())
}

/// The files of `later` from the layer `r` again: into the image under their links' paths, and to `keep`.
pub fn links<O: Out>(r: &mut dyn Read, w: &mut Writer<O>, later: &Later, keep: &mut dyn Keep) -> Result<(), String> {
    let mut entries = Entries::default();
    let mut buf = vec![0u8; 64 << 10];
    let mut seen = Seen::default();
    while let Some(e) = entries.next(r)? {
        seen.more(e.weight(), keep)?;
        let paths = if matches!(e.kind, b'1' | b'5') { &[][..] } else { of(&later.links, &e) };
        let wanted = if e.file() { of(&later.keep, &e) } else { &[] };
        let mut first = None;
        for p in paths {
            // A later entry of this layer has the path.
            if w.find(p).is_some() {
                continue;
            }
            let Some((d, base)) = split(w, p) else { continue };
            match first {
                Some(n) => w.link(d, base, n)?,
                None => match kind(&e) {
                    Some(k) => first = Some(w.add(d, base, k, &e.m)?),
                    None => break,
                },
            }
        }
        // The data after the links: it goes to the file last added.
        let mut to = |b: &[u8]| if first.is_some() { w.data(b) } else { Ok(()) };
        if let Some(k) = kept((r, &mut buf), &e, (&mut seen, keep), wanted.len(), &mut to)? {
            wanted.iter().for_each(|p| keep.got(p, k.clone()));
        }
    }
    Ok(())
}

fn copy(
    r: &mut dyn Read,
    mut n: u64,
    buf: &mut [u8],
    to: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    while n > 0 {
        let m = buf.len().min(n as usize);
        let k = r.read(&mut buf[..m])?;
        if k == 0 {
            return Err("the layer ends inside a file".into());
        }
        to(&buf[..k])?;
        n -= k as u64;
    }
    Ok(())
}

enum Put {
    Node,
    /// A hard link, for the caller to make.
    Link,
}

/// The directory `path` is in, made as needed, and its name.
fn split<'a, O: Out>(w: &mut Writer<O>, path: &'a str) -> Option<(usize, &'a str)> {
    let (dir, base) = path.rsplit_once('/').unwrap_or(("", path));
    Some((w.dir(dir)?, base))
}

/// What `e` is in the image: None for a hard link and a type this does not know.
fn kind(e: &Entry) -> Option<Kind> {
    Some(match e.kind {
        b'0' | 0 | b'7' => Kind::File { start: 0, size: e.size, blocks: vec![] },
        b'2' => Kind::Symlink(e.link.clone()),
        b'3' => Kind::Char(e.dev),
        b'4' => Kind::Block(e.dev),
        b'5' => Kind::Dir(Default::default()),
        b'6' => Kind::Fifo,
        _ => return None,
    })
}

/// Puts the entry in the image if nothing above has it, in place of what this layer's earlier entries (`mine`) put
/// at its path: None when it is left out.
fn put<O: Out>(
    w: &mut Writer<O>,
    gone: &Gone,
    own: &mut Gone,
    mine: &mut BTreeSet<usize>,
    e: &Entry,
) -> Result<Option<Put>, String> {
    let path = e.path.as_str();
    let (dir, base) = path.rsplit_once('/').unwrap_or(("", path));
    if own.whiteout(path) || gone.hides(path) {
        return Ok(None);
    }
    if let Some(n) = w.find(path) {
        let replaced = mine.contains(&n);
        // A directory over a directory gives it its metadata and keeps what is in it.
        if e.kind == b'5' && w.is_dir(n) && (replaced || w.implied(n)) {
            w.describe(n, &e.m)?;
            return Ok(None);
        }
        if !replaced {
            return Ok(None);
        }
        w.unlink(path);
    }
    if e.kind == b'1' {
        return Ok(Some(Put::Link));
    }
    let Some(parent) = w.dir(dir) else { return Ok(None) };
    let Some(k) = kind(e) else { return Ok(None) };
    mine.insert(w.add(parent, base, k, &e.m)?);
    Ok(Some(Put::Node))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob::{Blob, Io, Tar};
    use std::process::Command;

    #[derive(Default)]
    struct Kept(Vec<String>);

    impl Keep for Kept {
        fn wants(&mut self, p: &str) -> bool {
            p.ends_with("vmlinuz")
        }
        fn fits(&mut self, size: u64) -> Result<(), String> {
            if size > 64 { Err("too big to keep".into()) } else { Ok(()) }
        }
        fn got(&mut self, p: &str, data: Vec<u8>) {
            self.0.push(format!("{p}={}", String::from_utf8_lossy(&data)));
        }
        fn room(&mut self) -> Result<(), String> {
            Err("out of memory".into())
        }
    }

    #[test]
    fn paths() {
        assert_eq!(norm("./usr/lib/").unwrap(), "usr/lib");
        assert_eq!(norm("/etc//f").unwrap(), "etc/f");
        assert_eq!(norm("./").unwrap(), "");
        assert_eq!(norm(".").unwrap(), "");
        for bad in ["../etc/shadow", "a/../../b", "/..", "a/./b", "a/.."] {
            assert!(norm(bad).is_err(), "{bad}");
        }
        assert!(norm(&"d/".repeat(DEPTH_MAX)).is_ok() && norm(&"d/".repeat(DEPTH_MAX + 1)).is_err());
        assert!(norm(&"n".repeat(NAME_MAX)).is_ok() && norm(&"n".repeat(NAME_MAX + 1)).is_err());
    }

    /// A tar of one file, `size` bytes of `fill`.
    fn tar_of(name: &str, size: usize, fill: u8) -> Vec<u8> {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..107].copy_from_slice(b"0000644");
        h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
        h[156] = b'0';
        let mut t = h.to_vec();
        t.resize(512 + size.next_multiple_of(512), fill);
        sealed(t)
    }

    /// `t` with its first header's checksum made again.
    fn sealed(mut t: Vec<u8>) -> Vec<u8> {
        t[148..156].fill(b' ');
        let sum: u32 = t[..512].iter().map(|&c| c as u32).sum();
        t[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        t
    }

    impl Read for &[u8] {
        fn read(&mut self, b: &mut [u8]) -> Result<usize, String> {
            let n = b.len().min(self.len());
            b[..n].copy_from_slice(&self[..n]);
            *self = &self[n..];
            Ok(n)
        }
    }

    /// A type this does not know is left out with its data, as POSIX has a reader do.
    #[test]
    fn unknown_types() {
        let mut tar = tar_of("unknown", 512, 0);
        tar[156] = b'Q';
        let mut tar = sealed(tar);
        tar.truncate(512);
        // Its data, which looks like a header.
        tar.extend(tar_of("ghost", 0, 0));
        tar.extend(tar_of("after", 3, b'y'));
        let mut w = Writer::new(vec![], 0);
        unpack(&mut &tar[..], &mut w, &mut Gone::default(), &mut Kept::default()).unwrap();
        assert!(w.find("unknown").is_none() && w.find("ghost").is_none() && w.find("after").is_some());
    }

    /// A pax header of `records` (key, value).
    fn pax(records: &[(&str, &[u8])]) -> Vec<u8> {
        let mut d = vec![];
        for (k, v) in records {
            let rec = |n: usize| [format!("{n} {k}=").as_bytes(), v, b"\n"].concat();
            // The length counts its own digits.
            let mut n = rec(0).len();
            while rec(n).len() != n {
                n = rec(n).len();
            }
            d.extend(rec(n));
        }
        let mut t = entry("PaxHeaders/x", b'x', b"0000644", d.len(), 0);
        t[512..512 + d.len()].copy_from_slice(&d);
        t
    }

    /// GNU's sparse files, as a type and as pax keys: refused, naming the entry.
    #[test]
    fn sparse_files() {
        let next = |t: Vec<u8>| Entries::default().next(&mut &t[..]).map(|e| e.map(|e| e.path));
        assert_eq!(
            next(entry("s", b'S', b"0000644", 0, 0)),
            Err("s: a sparse file in a layer, which psboot does not unpack".into())
        );
        let t =
            [pax(&[("GNU.sparse.major", b"1"), ("GNU.sparse.name", b"s")]), tar_of("GNUSparseFile.0/s", 0, 0)].concat();
        assert_eq!(next(t), Err("GNUSparseFile.0/s: a sparse file in a layer, which psboot does not unpack".into()));
    }

    /// What squashfs and Linux take, held to: names in UTF-8, xattr names and values, link targets, all of one
    /// entry's xattrs, also from pax headers in a row.
    #[test]
    fn sizes_linux_takes() {
        let next =
            |t: Vec<u8>| Entries::default().next(&mut &t[..]).map(|e| e.map(|e| (e.path, e.link, e.m.xattrs.len())));
        let x = |name: &str, len: usize| pax(&[(&format!("SCHILY.xattr.{name}"), &vec![b'v'; len])]);
        assert_eq!(
            next([x(&"n".repeat(255), 65536), tar_of("f", 0, 0)].concat()),
            Ok(Some(("f".into(), "".into(), 1)))
        );
        assert!(
            next([x(&"n".repeat(256), 1), tar_of("f", 0, 0)].concat())
                .unwrap_err()
                .contains("an xattr name or value longer")
        );
        assert!(
            next([x("user.a", 65537), tar_of("f", 0, 0)].concat())
                .unwrap_err()
                .contains("an xattr name or value longer")
        );
        let many: Vec<u8> = (0..5).flat_map(|i| x(&format!("user.{i}"), 60000)).chain(tar_of("f", 0, 0)).collect();
        assert_eq!(next(many), Err("more than 256 KiB of xattrs for one entry in a layer".into()));
        let link = |to: &[u8]| [pax(&[("linkpath", to)]), entry("l", b'2', b"0000777", 0, 0)].concat();
        assert_eq!(next(link(&[b'a'; 4095])).map(|e| e.map(|e| e.1.len())), Ok(Some(4095)));
        assert_eq!(next(link(&[b'a'; 4096])), Err("l: a link target longer than Linux takes in a layer".into()));
        assert_eq!(next(link(b"\xff")), Err("\u{fffd}: a name that is not UTF-8 in a layer".into()));
        assert_eq!(next(tar_of("\u{e9}", 0, 0)).map(|e| e.map(|e| e.0)), Ok(Some("\u{e9}".into())));
        let mut t = tar_of("f", 0, 0);
        t[1] = 0xe9;
        assert_eq!(next(sealed(t)), Err("f\u{fffd}: a name that is not UTF-8 in a layer".into()));
    }

    /// A header whose checksum is not its bytes' sum is an error; the signed sum of old tars is one.
    #[test]
    fn checksums() {
        let next = |t: &[u8]| Entries::default().next(&mut &t[..]).map(|e| e.map(|e| e.path));
        let mut t = tar_of("f", 0, 0);
        assert_eq!(next(&t), Ok(Some("f".into())));
        t[1] = b'g';
        assert_eq!(next(&t), Err("a tar header whose checksum is wrong".into()));
        t[..2].copy_from_slice(&[b'f', 0xe9]);
        t[148..156].fill(b' ');
        let signed: i64 = t[..512].iter().map(|&c| c as i8 as i64).sum();
        t[148..156].copy_from_slice(format!("{signed:06o}\0 ").as_bytes());
        assert_eq!(next(&t), Err("f\u{fffd}: a name that is not UTF-8 in a layer".into()));
    }

    /// A hard link to a symlink of its layer that an upper layer replaced or hid: the lower symlink under the link's
    /// path, as overlayfs shows it, and never the upper layer's node. One before its target is refused.
    #[test]
    fn hard_links_to_a_symlink() {
        let named = |name: &str, kind: u8, to: &str| {
            let mut t = entry(name, kind, b"0000777", 0, 0);
            t[157..157 + to.len()].copy_from_slice(to.as_bytes());
            sealed(t)
        };
        let sym = named("s", b'2', "target");
        let link = named("h", b'1', "s");
        let symlink = |w: &Writer<Vec<u8>>, p: &str| match w.find(p).map(|n| w.kind(n)) {
            Some(Kind::Symlink(t)) => Some(t.clone()),
            _ => None,
        };
        for up in [tar_of("s", 1, b'u'), tar_of(".wh.s", 0, 0)] {
            let (mut w, mut gone, mut kept) = (Writer::new(vec![], 0), Gone::default(), Kept::default());
            unpack(&mut &up[..], &mut w, &mut gone, &mut kept).unwrap();
            let low = [sym.clone(), link.clone()].concat();
            let later = unpack(&mut &low[..], &mut w, &mut gone, &mut kept).unwrap();
            links(&mut &low[..], &mut w, &later, &mut kept).unwrap();
            assert_ne!(w.find("h"), w.find("s"));
            assert_eq!(symlink(&w, "h").as_deref(), Some("target"));
            let turned = [link.clone(), sym.clone()].concat();
            assert_eq!(
                unpack(&mut &turned[..], &mut Writer::new(vec![], 0), &mut Gone::default(), &mut kept).err(),
                Some("h: a hard link to s, which its layer does not have before it".into())
            );
        }
    }

    /// A hard link to a hard link is to its file, wherever upper layers have or hide either.
    #[test]
    fn links_to_links() {
        let named = |name: &str, to: u8| {
            let mut t = entry(name, b'1', b"0000644", 0, 0);
            t[157] = to;
            sealed(t)
        };
        let low = [tar_of("a", 3, b'l'), named("b", b'a'), named("c", b'b')].concat();
        for up in ["a", "b", ".wh.a", ".wh.b", "other"] {
            let (mut w, mut gone, mut kept) = (Writer::new(vec![], 0), Gone::default(), Kept::default());
            unpack(&mut &tar_of(up, 1, b'u')[..], &mut w, &mut gone, &mut kept).unwrap();
            let upper = w.find(up);
            let later = unpack(&mut &low[..], &mut w, &mut gone, &mut kept).unwrap();
            links(&mut &low[..], &mut w, &later, &mut kept).unwrap();
            let c = w.find("c");
            assert!(c.is_some() && c != upper, "{up}");
            for p in ["a", "b"] {
                let n = w.find(p);
                assert!(n == c || (p == up && n == upper) || (n.is_none() && up.ends_with(p)), "{up}: {p}");
            }
        }
    }

    /// Two blocks of zeros end a layer, and one alone is damage; an old tar's directory is a regular entry whose name
    /// ends in a slash.
    #[test]
    fn as_podman_reads_it() {
        let read = |parts: &[&[u8]]| {
            let mut w = Writer::new(vec![], 0);
            unpack(&mut &parts.concat()[..], &mut w, &mut Gone::default(), &mut Kept::default()).map(|_| w)
        };
        let (f, ghost, zeros) = (tar_of("f", 0, 0), tar_of("ghost", 0, 0), [0; 1024]);
        let w = read(&[&f, &zeros, &ghost]).unwrap();
        assert!(w.find("f").is_some() && w.find("ghost").is_none());
        assert!(read(&[&f, &zeros[..512]]).is_ok());
        assert_eq!(
            read(&[&f, &zeros[..512], &ghost]).err().unwrap(),
            "a lone block of zeros between a layer's entries"
        );
        let w = read(&[&entry("d/", 0, b"0000755", 0, 0), &tar_of("d/in", 0, 0)]).unwrap();
        assert!(w.find("d").is_some_and(|n| w.is_dir(n)) && w.find("d/in").is_some());
    }

    /// Numbers that are not numbers and pax records that are damaged, refused.
    #[test]
    fn damaged_headers() {
        let next = |t: Vec<u8>| Entries::default().next(&mut &t[..]).map(|e| e.unwrap());
        let field = |at: usize, v: &[u8]| {
            let mut t = tar_of("f", 0, 0);
            t[at..at + v.len()].copy_from_slice(v);
            next(sealed(t))
        };
        for at in [100, 108, 116, 124, 136] {
            assert_eq!(field(at, b"0000x44").err().unwrap(), "a tar header with a number that is not one", "{at}");
        }
        assert_eq!(field(108, b" 17 \0\0\0\0").unwrap().m.uid, 0o17);
        assert_eq!(field(108, b"\x80\0\0\0\0\x01\0\0").unwrap().m.uid, 65536);
        let with = |records: &[(&str, &[u8])]| next([pax(records), tar_of("f", 0, 0)].concat());
        for k in ["size", "uid", "gid", "mtime"] {
            let e = with(&[(k, b"1x")]).err().unwrap();
            assert_eq!(e, format!("a pax header whose {k} is not a number in a layer"));
        }
        assert!(with(&[("uid", b"4294967296")]).is_err());
        assert_eq!(with(&[("mtime", b"12.75")]).unwrap().m.mtime, 12);
        assert_eq!(with(&[("mtime", b"-1.5")]).unwrap().m.mtime, 0);
        assert_eq!(with(&[("path", b"")]).unwrap().path, "f");
        for bad in ["8 path=g\n", "99 path=g\n", "x path=g\n", "10 path=gg", "7 path\n", "6 =ab\n", "junk"] {
            let mut t = entry("x", b'x', b"0000644", bad.len(), 0);
            t[512..512 + bad.len()].copy_from_slice(bad.as_bytes());
            let e = next([t, tar_of("f", 0, 0)].concat()).err();
            assert_eq!(e.as_deref(), Some("a damaged pax header in a layer"), "{bad}");
        }
    }

    /// What is kept and the memory left are asked for before a layer has taken them.
    #[test]
    fn limits() {
        let unpack = |tar: Vec<u8>| {
            let mut w = Writer::new(vec![], 0);
            unpack(&mut &tar[..], &mut w, &mut Gone::default(), &mut Kept::default()).map(|_| ())
        };
        assert_eq!(unpack(tar_of("vmlinuz", 64, b'k')), Ok(()));
        assert_eq!(unpack(tar_of("vmlinuz", 65, b'k')), Err("too big to keep".into()));
        assert_eq!(unpack(tar_of("big", ROOM_EVERY as usize - 1024, 0)), Ok(()));
        assert_eq!(unpack(tar_of("big", ROOM_EVERY as usize - 512, 0)), Err("out of memory".into()));
        let many: Vec<u8> = (0..ROOM_EVERY / 512).flat_map(|i| tar_of(&format!("{i}"), 0, 0)).collect();
        assert_eq!(unpack(many.clone()), Err("out of memory".into()));
        for tar in [many, tar_of("big", ROOM_EVERY as usize, 0)] {
            let again = links(&mut &tar[..], &mut Writer::new(vec![], 0), &Later::default(), &mut Kept::default());
            assert_eq!(again, Err("out of memory".into()));
        }
    }

    /// A tar entry of type `kind` and mode `mode`, its data `size` bytes of `fill`.
    fn entry(name: &str, kind: u8, mode: &[u8; 7], size: usize, fill: u8) -> Vec<u8> {
        let mut t = tar_of(name, size, fill);
        t[156] = kind;
        t[100..107].copy_from_slice(mode);
        sealed(t)
    }

    /// The layers, top first, as a squashfs unpacked into `dir`.
    fn unpacked(dir: &std::path::Path, layers: &[Vec<u8>]) -> std::path::PathBuf {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let (mut w, mut gone) = (Writer::new(vec![], 0), Gone::default());
        for l in layers {
            let later = unpack(&mut &l[..], &mut w, &mut gone, &mut Kept::default()).unwrap();
            links(&mut &l[..], &mut w, &later, &mut Kept::default()).unwrap();
        }
        let (out, size) = w.finish(0).unwrap().remove(0);
        std::fs::write(dir.join("img"), &out[..size as usize]).unwrap();
        let x = dir.join("x");
        let r = Command::new("unsquashfs").args(["-no-xattrs", "-d"]).arg(&x).arg(dir.join("img")).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        x
    }

    /// An opaque whiteout at the root hides all of the layers below.
    #[test]
    fn opaque_root() {
        let dir = std::env::temp_dir().join(format!("psboot-opaque-{}", std::process::id()));
        let up = [tar_of("./.wh..wh..opq", 0, 0), tar_of("b", 1, b'b')].concat();
        let low = [tar_of("a", 1, b'a'), tar_of("d/x", 1, b'x'), tar_of("b", 1, b'o')].concat();
        let x = unpacked(&dir, &[up, low]);
        let mut names: Vec<_> = std::fs::read_dir(&x).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["b"]);
        assert_eq!(std::fs::read(x.join("b")).unwrap(), b"b");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A path a layer has twice is its later entry, as extracting the tar makes it; a directory over a directory
    /// keeps what is in it.
    #[test]
    fn later_entry_wins() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("psboot-twice-{}", std::process::id()));
        let mut link = entry("t", b'1', b"0000644", 0, 0);
        link[157] = b'f';
        let link = sealed(link);
        let layer = [
            tar_of("f", 3, b'1'),
            tar_of("f", 5, b'2'),
            tar_of("g", 1, b'g'),
            entry("g", b'5', b"0000700", 0, 0),
            tar_of("g/in", 1, b'i'),
            entry("d", b'5', b"0000755", 0, 0),
            tar_of("d/in", 1, b'd'),
            entry("d", b'5', b"0000700", 0, 0),
            tar_of("t", 1, b't'),
            link,
        ]
        .concat();
        let x = unpacked(&dir, &[tar_of("f", 2, b'u'), layer.clone()]);
        assert_eq!(std::fs::read(x.join("f")).unwrap(), b"uu", "an upper layer still wins");
        let x = unpacked(&dir, &[layer]);
        assert_eq!(std::fs::read(x.join("f")).unwrap(), b"22222");
        assert_eq!(std::fs::read(x.join("g/in")).unwrap(), b"i");
        assert_eq!(std::fs::read(x.join("d/in")).unwrap(), b"d");
        assert_eq!(std::fs::metadata(x.join("d")).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::read(x.join("t")).unwrap(), b"22222");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Files kept without an image: what an upper layer whited out (one by one, or its directory opaque) is not; a
    /// hard link is its file's bytes, also one to another link, as in a layer made from an ostree commit.
    #[test]
    fn kept_without_an_image() {
        let link = |path: &str, to: &str| {
            let mut h = entry(path, b'1', b"0000644", 0, 0);
            h[157..157 + to.len()].copy_from_slice(to.as_bytes());
            sealed(h)
        };
        let top = [tar_of("a/.wh.vmlinuz", 0, 0), tar_of("b/.wh..wh..opq", 0, 0), tar_of("c/vmlinuz", 2, b't')];
        let low = [
            tar_of("a/vmlinuz", 1, b'a'),
            tar_of("b/vmlinuz", 1, b'b'),
            tar_of("d/vmlinuz", 1, b'd'),
            tar_of("objects/1.file", 3, b'o'),
            link("e/vmlinuz", "objects/1.file"),
            link("a/vmlinuz", "objects/1.file"),
            link("f/other", "objects/1.file"),
            link("g/vmlinuz", "f/other"),
        ];
        let (mut gone, mut kept) = (Gone::default(), Kept::default());
        for layer in [top.concat(), low.concat()] {
            let later = keep_only(&mut &layer[..], &mut gone, &mut kept).unwrap();
            keep_links(&mut &layer[..], &later, &mut kept).unwrap();
        }
        assert_eq!(kept.0, ["c/vmlinuz=tt", "d/vmlinuz=d", "e/vmlinuz=ooo", "g/vmlinuz=ooo"]);
        // The same with an image, but for the paths the upper layer has or hides.
        let (mut w, mut gone, mut kept) = (Writer::new(vec![], 0), Gone::default(), Kept::default());
        for layer in [top.concat(), low.concat()] {
            let later = unpack(&mut &layer[..], &mut w, &mut gone, &mut kept).unwrap();
            links(&mut &layer[..], &mut w, &later, &mut kept).unwrap();
        }
        assert_eq!(kept.0, ["c/vmlinuz=tt", "d/vmlinuz=d", "e/vmlinuz=ooo", "g/vmlinuz=ooo"]);
        let big = tar_of("e/vmlinuz", 65, 0);
        assert_eq!(keep_only(&mut &big[..], &mut gone, &mut kept).err(), Some("too big to keep".into()));
    }

    /// A lower file with more than one other name, its first replaced above: the others are the file, one inode, and
    /// the next file is its own bytes; also when the file is longer than a block.
    fn links_to_a_replaced_file(size: usize) {
        let dir = std::env::temp_dir().join(format!("psboot-replaced-{size}-{}", std::process::id()));
        let named = |name: &str| {
            let mut t = entry(name, b'1', b"0000644", 0, 0);
            t[157] = b'a';
            sealed(t)
        };
        let low = [tar_of("a", size, b'l'), named("b"), named("c"), tar_of("z", 3, b'z')].concat();
        let x = unpacked(&dir, &[tar_of("a", 2, b'u'), low, tar_of("next", 4, b'n')]);
        let read = |p: &str| std::fs::read(x.join(p)).unwrap();
        assert_eq!((read("a"), read("z"), read("next")), (b"uu".into(), b"zzz".into(), b"nnnn".into()));
        for p in ["b", "c"] {
            let data = read(p);
            assert!(data.len() == size && data.iter().all(|&c| c == b'l'), "{p}: {} bytes", data.len());
            assert_eq!(std::os::unix::fs::MetadataExt::nlink(&std::fs::metadata(x.join(p)).unwrap()), 2);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn links_to_a_replaced_small_file() {
        links_to_a_replaced_file(1000);
    }

    #[test]
    fn links_to_a_replaced_large_file() {
        links_to_a_replaced_file(200_000);
    }

    fn sh(dir: &std::path::Path, script: &str) {
        let r = Command::new("sh").arg("-ec").arg(script).current_dir(dir).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    }

    /// Two layers: the upper one whites out, replaces and hides the lower one's files.
    #[test]
    fn layers_top_first() {
        let dir = std::env::temp_dir().join(format!("psboot-layers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        sh(
            &dir,
            "mkdir -p low/usr/lib/modules/6.9 low/etc/d low/opt/o low/var
            echo old > low/etc/f; echo gone > low/etc/g; echo d > low/etc/d/x; echo o > low/opt/o/a
            echo kernel > low/usr/lib/modules/6.9/vmlinuz; ln low/etc/f low/etc/hard; ln -s ../etc/f low/var/s
            chmod 700 low/var
            # The file before its link, and after it.
            tar --format=gnu -C low -cf - ./usr ./opt ./var ./etc/d ./etc/g ./etc/f ./etc/hard | gzip > low.tgz
            tar --format=gnu -C low -cf - ./usr ./opt ./var ./etc/d ./etc/g ./etc/hard ./etc/f | gzip > low2.tgz
            # Two gzip members, as pigz or cat a.gz b.gz make.
            gzip -dc low.tgz > low.tar; head -c 3000 low.tar | gzip > low3.tgz; tail -c +3001 low.tar | gzip >> low3.tgz
            mkdir -p up/etc up/opt/o up/usr
            echo new > up/etc/f; touch up/etc/.wh.g up/opt/o/.wh..wh..opq; echo b > up/opt/o/b
            tar --format=pax -C up -cf - etc opt usr | zstd -q > up.tzst",
        );
        for low in ["low.tgz", "low2.tgz", "low3.tgz"] {
            check(&dir, low);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// As an ostree layer has it: the file in the repository, the kernel's path a hard link to it; kept too when
    /// an upper layer has the repository's path.
    #[test]
    fn hard_links_kept() {
        let dir = std::env::temp_dir().join(format!("psboot-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        sh(
            &dir,
            "o=sysroot/ostree/repo/objects/aa; mkdir -p low/$o low/usr/lib/modules/6.9 low/usr/bin up/$o
            echo kernel > low/$o/k.file; ln low/$o/k.file low/usr/lib/modules/6.9/vmlinuz
            echo tool > low/$o/t.file; ln low/$o/t.file low/usr/bin/tool
            tar --format=pax -C low -cf low.tar ./sysroot ./usr
            echo other > up/$o/k.file; tar --format=pax -C up -cf up.tar ./sysroot",
        );
        for layers in [&["low.tar"][..], &["up.tar", "low.tar"]] {
            let mut w = Writer::new(vec![], 0);
            let (mut gone, mut kept) = (Gone::default(), Kept::default());
            for f in layers {
                let open = || Blob::new(Io(std::fs::File::open(dir.join(f)).unwrap()));
                let later = unpack(&mut Tar::new("tar", open()).unwrap(), &mut w, &mut gone, &mut kept).unwrap();
                assert_eq!(later.is_empty(), *f == "up.tar");
                links(&mut Tar::new("tar", open()).unwrap(), &mut w, &later, &mut kept).unwrap();
            }
            assert_eq!(kept.0, ["usr/lib/modules/6.9/vmlinuz=kernel\n"], "{layers:?}");
            let same = w.find("usr/lib/modules/6.9/vmlinuz") == w.find("sysroot/ostree/repo/objects/aa/k.file");
            assert_eq!(same, layers.len() == 1);
            assert_eq!(w.find("usr/bin/tool"), w.find("sysroot/ostree/repo/objects/aa/t.file"));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn check(dir: &std::path::Path, low: &str) {
        let mut w = Writer::new(vec![], 0);
        let mut gone = Gone::default();
        let mut kept = Kept::default();
        for (f, media) in [("up.tzst", "application/vnd.oci.image.layer.v1.tar+zstd"), (low, "tar+gzip")] {
            let open = || Blob::new(Io(std::fs::File::open(dir.join(f)).unwrap()));
            let mut tar = Tar::new(media, open()).unwrap();
            let later = unpack(&mut tar, &mut w, &mut gone, &mut kept).unwrap();
            links(&mut Tar::new(media, open()).unwrap(), &mut w, &later, &mut kept).unwrap();
        }
        assert_eq!(kept.0, ["usr/lib/modules/6.9/vmlinuz=kernel\n"]);
        let (out, size) = w.finish(0).unwrap().remove(0);
        std::fs::write(dir.join("img"), &out[..size as usize]).unwrap();
        let x = dir.join(format!("x-{low}"));
        let r = Command::new("unsquashfs").args(["-no-xattrs", "-d"]).arg(&x).arg(dir.join("img")).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        let read = |p: &str| std::fs::read_to_string(x.join(p)).ok();
        assert_eq!(read("etc/f").as_deref(), Some("new\n"));
        assert_eq!(read("etc/g"), None);
        assert_eq!(read("etc/d/x").as_deref(), Some("d\n"));
        assert_eq!(read("opt/o/a"), None, "opaque");
        assert_eq!(read("opt/o/b").as_deref(), Some("b\n"));
        // As overlayfs has it: the lower layer's link to a path the upper one replaced is the lower file still.
        assert_eq!(read("etc/hard").as_deref(), Some("old\n"), "{low}");
        assert_eq!(std::fs::read_link(x.join("var/s")).unwrap().to_str(), Some("../etc/f"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(x.join("var")).unwrap().permissions().mode() & 0o777, 0o700);
    }
}
