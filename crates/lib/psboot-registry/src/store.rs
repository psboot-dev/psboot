//! The image store (`psboot/images/`, psboot_images::store) on a mounted file system: its layouts, each with the
//! catalog its image was stored by, and which is an image's; a layout's blobs checked before use; and an image and
//! the catalog's runtime, and a kernel bundle by its reference, stored by their digests for an install without the
//! network. A catalog is read for one platform's list (psboot_images::catalog::list), which every function here is
//! given.
use crate::blob::BlobReader;
use crate::registry::{self, BODY_MAX, MANIFEST_MAX};
use crate::{CANCEL, Reference, log, tick};
use psboot_images::catalog::{self, Catalog, List, Offer};
use psboot_images::oci::{self, Check, Image, Manifest, Platform, REF_NAME};
use psboot_images::store::{self as layout, CATALOG, DIR, FileSystem, INDEX_JSON, LAYOUT_VERSION, OCI_LAYOUT, Plan};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const CHUNK: usize = 1 << 20;
const REPORT: Duration = Duration::from_secs(30);
/// An index.json that names nothing.
const NO_MANIFESTS: &str = r#"{"schemaVersion":2,"manifests":[]}"#;

/// What a layout is an image's as: the manifest digest, and the runtime the catalog beside it names.
#[derive(Clone, Debug, PartialEq)]
pub struct Stored {
    pub digest: String,
    pub runtime: Option<String>,
}

/// A layout as read: its directory's name, its index.json and the catalog.json beside it, if any (a runtime's has
/// none, nor has one skopeo wrote).
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub name: String,
    pub index: String,
    pub catalog: Option<Vec<u8>>,
}

impl Held {
    /// Whether it holds the manifest `digest`.
    pub fn holds(&self, digest: &str) -> bool {
        layout::holds(&self.index, digest) == Ok(true)
    }

    /// Whether it holds `digest` for `p`: an index's only with its manifest for `p` ([`layout::holds_for`]).
    pub fn holds_for(&self, digest: &str, p: &Platform) -> bool {
        layout::holds_for(&self.index, digest, p) == Ok(true)
    }

    /// Its catalog's list for `platform`; None without a catalog.
    fn list(&self, platform: &str) -> Result<Option<List>, String> {
        let list = self.catalog.as_deref().map(|c| catalog::list(c, platform)).transpose();
        list.map_err(|e| format!("{DIR}/{}/{CATALOG}: {e}", self.name))
    }

    /// Whether it is `image`'s, and as what. It is when `image` names a
    /// digest itself that it holds, or when its catalog gives `image` (by its reference or an alias) a digest it
    /// holds. A catalog that cannot be read makes it no image's.
    pub fn stored_as(&self, platform: &str, image: &str) -> Result<Option<Stored>, String> {
        let list = self.list(platform)?;
        let digest = match image.split_once('@') {
            Some((_, d)) => Some(d.to_string()),
            None => list.as_ref().and_then(|l| l.find(image)).and_then(|o| o.digest),
        };
        Ok(digest.filter(|d| self.holds(d)).map(|digest| Stored { digest, runtime: list.and_then(|l| l.runtime) }))
    }

    /// The digest its catalog gives the reference `image` (not an alias), when it holds that.
    fn stored_ref(&self, platform: &str, image: &str) -> Option<String> {
        let list = self.list(platform).ok()??;
        let d = list.offered().into_iter().find(|o| o.image == image)?.digest?;
        self.holds(&d).then_some(d)
    }
}

/// Of `layouts`, in their order, the first that is `image`'s ([`Held::stored_as`]), and as what; and why each catalog
/// that cannot be read was passed over.
pub fn image_of<'a>(layouts: &'a [Held], platform: &str, image: &str) -> (Option<(&'a Held, Stored)>, Vec<String>) {
    let mut bad = vec![];
    for l in layouts {
        match l.stored_as(platform, image) {
            Ok(Some(s)) => return (Some((l, s)), bad),
            Ok(None) => {}
            Err(e) => bad.push(e),
        }
    }
    (None, bad)
}

/// Whether `layouts` have the image `image` at `digest` already: the first layout that holds it and whose catalog
/// gives it to `image`, (name, false); else the first that holds it without a catalog (as skopeo copies one), which
/// gets the catalog, (name, true).
pub fn held<'a>(layouts: &'a [Held], platform: &str, image: &str, digest: &str) -> Option<(&'a str, bool)> {
    let stored = |l: &&Held| l.stored_as(platform, image).ok().flatten().is_some_and(|s| s.digest == digest);
    let bare = |l: &&Held| l.catalog.is_none() && l.holds(digest);
    let found = layouts.iter().find(stored).map(|l| (l, false));
    found.or_else(|| layouts.iter().find(bare).map(|l| (l, true))).map(|(l, add)| (l.name.as_str(), add))
}

/// The earlier copies of the image `image` at `digest`: layouts whose own catalog names that reference with another
/// digest, which they hold.
pub fn earlier<'a>(layouts: &'a [Held], platform: &str, image: &str, digest: &str) -> Vec<&'a str> {
    let other = |l: &&Held| l.stored_ref(platform, image).is_some_and(|d| d != digest);
    layouts.iter().filter(other).map(|l| l.name.as_str()).collect()
}

/// Whether a directory is one [`store`] made for a runtime: runtime-<12 hex digits>.
fn runtime_dir(name: &str) -> bool {
    name.strip_prefix("runtime-")
        .is_some_and(|h| h.len() == 12 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// The runtime layouts [`store`] made that no list of any layout's catalog names as its runtime any more, whatever
/// the platform. None go while a catalog cannot be read: it may name one.
pub fn unused_runtimes<'a>(layouts: &'a [Held], _platform: &str) -> Result<Vec<&'a str>, String> {
    let mut named = vec![];
    for (l, c) in layouts.iter().filter_map(|l| Some((l, l.catalog.as_deref()?))) {
        let c = Catalog::parse(c).map_err(|e| format!("{DIR}/{}/{CATALOG}: {e}", l.name))?;
        named.extend(c.platforms.values().filter_map(|list| list.runtime_digest().map(String::from)));
    }
    let unused = |l: &&Held| {
        runtime_dir(&l.name)
            && layout::manifests(&l.index).is_ok_and(|m| !m.is_empty() && m.iter().all(|m| !named.contains(&m.digest)))
    };
    Ok(layouts.iter().filter(unused).map(|l| l.name.as_str()).collect())
}

/// Whether a directory is one [`store_bundle`] made: kernel-<12 hex digits>.
fn bundle_dir(name: &str) -> bool {
    name.strip_prefix("kernel-")
        .is_some_and(|h| h.len() == 12 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Whether `l` is a layout [`store_bundle`] made for the artifact `image`: its index.json names it by that reference,
/// or holds the digest `image` names.
fn bundles(l: &Held, image: &str) -> bool {
    let digest = image.split_once('@').map(|(_, d)| d);
    bundle_dir(&l.name)
        && layout::manifests(&l.index)
            .is_ok_and(|m| m.iter().any(|m| m.ref_name.as_deref() == Some(image) || Some(m.digest.as_str()) == digest))
}

/// Of `layouts`, in their order, the first that is the kernel bundle `image`'s ([`store_bundle`]).
pub fn bundle_of<'a>(layouts: &'a [Held], image: &str) -> Option<&'a Held> {
    layouts.iter().find(|l| bundles(l, image))
}

/// The manifests an index.json names by a reference other than `image`.
fn others(index: &str, image: &str) -> Vec<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_str(index).unwrap_or_default();
    let other = |m: &&serde_json::Value| m["annotations"][REF_NAME].as_str().is_some_and(|n| n != image);
    v["manifests"].as_array().into_iter().flatten().filter(other).cloned().collect()
}

/// The index.json `index` with the manifests `more` after its own.
fn with(index: &str, more: Vec<serde_json::Value>) -> String {
    let mut v: serde_json::Value = serde_json::from_str(index).unwrap_or_default();
    match v["manifests"].as_array_mut() {
        Some(m) if !more.is_empty() => m.extend(more),
        _ => return index.into(),
    }
    v.to_string()
}

/// A store: the top of the file system it is on, its layouts by name, and the platform whose images are looked for.
pub struct Store {
    pub top: PathBuf,
    pub layouts: Vec<Held>,
    pub platform: String,
}

impl Store {
    /// The store at the top of a mounted file system, for `platform`'s images; None when psboot/images holds no
    /// layout.
    pub fn open(top: &Path, platform: &str) -> Option<Store> {
        let layouts = layouts(&top.join(DIR));
        (!layouts.is_empty()).then(|| Store { top: top.to_path_buf(), layouts, platform: platform.into() })
    }

    fn dir(&self, l: &Held) -> PathBuf {
        self.top.join(DIR).join(&l.name)
    }

    /// The first layout that holds the manifest `digest` for this machine ([`Held::holds_for`]).
    pub fn holding(&self, digest: &str) -> Option<PathBuf> {
        self.layouts.iter().find(|l| l.holds_for(digest, &Platform::NATIVE)).map(|l| self.dir(l))
    }

    /// The first layout that is `image`'s ([`image_of`]): its directory and as what; and why each catalog that
    /// cannot be read was passed over.
    pub fn image(&self, image: &str) -> (Option<(PathBuf, Stored)>, Vec<String>) {
        let (found, bad) = image_of(&self.layouts, &self.platform, image);
        (found.map(|(l, s)| (self.dir(l), s)), bad)
    }

    /// The layout of the kernel bundle `image` ([`bundle_of`]): its directory and the manifest digest it holds.
    pub fn bundle(&self, image: &str) -> Option<(PathBuf, String)> {
        let l = bundle_of(&self.layouts, image)?;
        let m = layout::manifests(&l.index).ok()?.into_iter().find(|m| m.media_type == oci::MANIFEST)?;
        Some((self.dir(l), m.digest))
    }
}

/// Each directory of `images` with an oci-layout of version 1 and an index.json, by name, with its catalog.json.
pub fn layouts(images: &Path) -> Vec<Held> {
    let mut v: Vec<Held> = fs::read_dir(images)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let d = e.path();
            layout::layout(&small_text(&d.join(OCI_LAYOUT)).ok()?).ok()?;
            let index = small_text(&d.join(INDEX_JSON)).ok()?;
            let catalog = small(&d.join(CATALOG), BODY_MAX).ok();
            Some(Held { name: e.file_name().into_string().ok()?, index, catalog })
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// A file of the store, refused over `limit` bytes: anyone can prepare the drive.
fn small(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut b = vec![];
    File::open(path)?.take(limit + 1).read_to_end(&mut b)?;
    match b.len() as u64 > limit {
        true => Err(io::Error::other(format!("more than {} MiB", limit >> 20))),
        false => Ok(b),
    }
}

/// An oci-layout or index.json: text of at most MANIFEST_MAX bytes.
fn small_text(path: &Path) -> io::Result<String> {
    String::from_utf8(small(path, MANIFEST_MAX)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// The blob `digest` in the layout `dir`, a manifest or an index: read and checked against its digest.
fn read_blob(dir: &Path, digest: &str) -> Result<Vec<u8>, String> {
    let path = dir.join(oci::blob_path(digest)?);
    let mut b = vec![];
    File::open(&path)
        .and_then(|f| f.take(MANIFEST_MAX).read_to_end(&mut b))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match oci::digest(&b) {
        d if d == digest => Ok(b),
        d => Err(format!("{}: the data's digest is {d}", path.display())),
    }
}

/// The manifest `digest` in the layout `dir`, read and checked against its digest; when `digest` names an index
/// there, the index's manifest for `p`, which must be there too.
fn read_manifest(dir: &Path, digest: &str, p: &Platform) -> Result<(Vec<u8>, Plan), String> {
    let b = read_blob(dir, digest)?;
    let v: Option<serde_json::Value> = serde_json::from_slice(&b).ok();
    let (b, digest) = match v.filter(|v| v["manifests"].is_array() && v["layers"].is_null()) {
        None => (b, digest.to_string()),
        Some(v) => {
            let e = registry::select(&v, p).map_err(|e| format!("{}: {digest}: {e}", dir.display()))?;
            let d = e["digest"].as_str().unwrap_or_default();
            let path = dir.join(oci::blob_path(d)?);
            if !path.exists() {
                return Err(format!(
                    "{}: no linux/{p} manifest of {digest}: stored on a machine of another architecture",
                    dir.display()
                ));
            }
            let m = read_blob(dir, d)?;
            if let Some(size) = e["size"].as_u64().filter(|&s| s != m.len() as u64) {
                return Err(format!("{}: {} bytes, the index says {size}", path.display(), m.len()));
            }
            (m, d.to_string())
        }
    };
    let path = dir.join(oci::blob_path(&digest)?);
    let plan = Plan::new(&b, &digest, None).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((b, plan))
}

fn parsed(dir: &Path, manifest: &[u8]) -> Result<Image, String> {
    match Manifest::parse(core::str::from_utf8(manifest).unwrap_or_default()) {
        Some(Manifest::Image(i)) => Ok(i),
        _ => Err(format!("{}: the manifest is not an image's", dir.display())),
    }
}

/// Feeds what `r` reads to `check` and to `w`, logging how far it is every REPORT.
fn copy_checked(what: &str, r: &mut impl Read, w: &mut impl Write, mut check: Check, size: u64) -> Result<(), String> {
    let mut buf = vec![0; CHUNK];
    let (mut done, mut at) = (0u64, Instant::now());
    loop {
        if CANCEL.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let n = r.read(&mut buf).map_err(|e| format!("{what}: {e}"))?;
        if n == 0 {
            break;
        }
        check.update(&buf[..n])?;
        w.write_all(&buf[..n]).map_err(|e| format!("{what}: {e}"))?;
        done += n as u64;
        if at.elapsed() >= REPORT {
            at = Instant::now();
            tick();
            log(&format!("{what}: {} of {} MiB", done >> 20, size >> 20));
        }
    }
    check.finish()
}

/// A layout `dir` that holds the manifest `digest`, every blob it names read and checked against its digest and
/// size: the manifest. When `digest` names an index, the index is checked, then its manifest for this machine
/// (oci::Platform::NATIVE) as one. A bad copy is refused with the blob's path.
pub fn check(dir: &Path, digest: &str) -> Result<Image, String> {
    check_for(dir, digest, &Platform::NATIVE)
}

fn check_for(dir: &Path, digest: &str, p: &Platform) -> Result<Image, String> {
    let at = |f: &str| dir.join(f);
    let text = |f: &str| small_text(&at(f)).map_err(|e| format!("{}: {e}", at(f).display()));
    layout::layout(&text(OCI_LAYOUT)?).map_err(|e| format!("{}: {e}", at(OCI_LAYOUT).display()))?;
    if !layout::holds(&text(INDEX_JSON)?, digest).map_err(|e| format!("{}: {e}", at(INDEX_JSON).display()))? {
        return Err(format!("{}: no {digest}", at(INDEX_JSON).display()));
    }
    let (manifest, plan) = read_manifest(dir, digest, p)?;
    let total: u64 = plan.blobs.iter().map(|b| b.size).sum();
    log(&format!("checking {} ({} MiB) against its digests", dir.display(), total >> 20));
    for b in plan.blobs.iter().filter(|b| b.digest != plan.digest) {
        let path = dir.join(&b.path);
        let name = path.display().to_string();
        let mut f = File::open(&path).map_err(|e| format!("{name}: {e}"))?;
        let check = Check::new(&b.digest, Some(b.size))?;
        copy_checked(&name, &mut f, &mut io::sink(), check, b.size).map_err(|e| format!("{name}: {e}"))?;
    }
    parsed(dir, &manifest)
}

/// The first layer's file of a layout [`check`] passed.
pub fn first_layer(dir: &Path, image: &Image) -> Result<PathBuf, String> {
    let l = image.layers.first().ok_or_else(|| format!("{}: no layers", dir.display()))?;
    Ok(dir.join(oci::blob_path(&l.digest)?))
}

/// The bytes a layout's image downloads as: its layers and config.
pub fn size(image: &Image) -> u64 {
    image.config.iter().chain(&image.layers).filter_map(|d| d.size).sum()
}

/// The manifest `digest` of the layout `dir`, checked against its digest; its blobs are not read (a layout just
/// stored, or one [`check`] passed).
pub fn read_image(dir: &Path, digest: &str) -> Result<Image, String> {
    parsed(dir, &read_manifest(dir, digest, &Platform::NATIVE)?.0)
}

/// The files with these names (their layers' titles) of the artifact the layout `dir` holds as `digest`, each read
/// whole and checked against its digest: what [`crate::files`] reads from the registry.
pub fn files(dir: &Path, digest: &str, names: &[&str]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let (manifest, _) = read_manifest(dir, digest, &Platform::NATIVE)?;
    let v: serde_json::Value = serde_json::from_slice(&manifest).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut files = vec![];
    for l in v["layers"].as_array().into_iter().flatten() {
        let title = l["annotations"]["org.opencontainers.image.title"].as_str();
        let Some(title) = title.filter(|t| names.contains(t)) else { continue };
        let (d, size) = (l["digest"].as_str().unwrap_or_default(), l["size"].as_u64().unwrap_or_default());
        if size > registry::BOOT_FILE_MAX {
            return Err(format!("{title}: {} MiB is too big for a boot file", size >> 20));
        }
        let path = dir.join(oci::blob_path(d)?);
        let name = path.display().to_string();
        let mut data = Vec::with_capacity(size as usize);
        let mut f = File::open(&path).map_err(|e| format!("{name}: {e}"))?;
        copy_checked(&name, &mut f, &mut data, Check::new(d, Some(size))?, size).map_err(|e| format!("{name}: {e}"))?;
        files.push((title.to_string(), data));
    }
    Ok(files)
}

/// The files of the artifact the layout `dir` holds as `digest`, as [`crate::titles`] gives them.
pub fn titles(dir: &Path, digest: &str) -> Result<Vec<(String, String)>, String> {
    let (manifest, _) = read_manifest(dir, digest, &Platform::NATIVE)?;
    let v: serde_json::Value = serde_json::from_slice(&manifest).map_err(|e| format!("{}: {e}", dir.display()))?;
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let title = |l: &serde_json::Value| text(&l["annotations"]["org.opencontainers.image.title"]);
    Ok(v["layers"].as_array().into_iter().flatten().map(|l| (title(l), text(&l["digest"]))).collect())
}

/// What the registry sent for a [`Wanted`]: the manifest, and the index it was reached through (a runtime's).
struct Fetched {
    manifest: Vec<u8>,
    index: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Image,
    Runtime,
    Bundle,
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            What::Image => "image",
            What::Runtime => "runtime",
            What::Bundle => "kernel bundle",
        })
    }
}

impl What {
    /// What the registry sends for `digest`. An image's index is refused (Plan::new): the method reads its layout,
    /// which must hold one manifest. A runtime's is followed to the manifest for `p`, which goes beside it and those
    /// a layout of it has already.
    fn fetch(self, image: &str, digest: &str, p: &Platform) -> Result<Fetched, String> {
        match self {
            What::Image | What::Bundle => {
                Ok(Fetched { manifest: registry::manifest_bytes(image, digest)?, index: None })
            }
            What::Runtime => {
                let (index, manifest) = registry::manifest_through(image, digest, p)?;
                Ok(Fetched { manifest, index })
            }
        }
    }
}

/// What goes into the store: an image by its digest, in a directory of its own, with the catalog for an image and
/// the reference index.json names it by for a kernel bundle.
struct Wanted<'a> {
    what: What,
    image: String,
    digest: String,
    dir: String,
    catalog: Option<&'a [u8]>,
    name: Option<String>,
}

/// A [`Wanted`] as it is written: what the registry sent, its plan, and the blobs (by their place in the plan) that
/// an earlier copy gives, from where.
struct Job<'a> {
    w: Wanted<'a>,
    got: Fetched,
    plan: Plan,
    moves: Vec<(usize, PathBuf)>,
}

/// `bytes` to `path` by way of a file beside it, synced.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("part");
    let r = File::create(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all()))
        .and_then(|_| fs::rename(&tmp, path));
    r.map_err(|e| format!("{}: {e}", path.display()))
}

/// A blob there already passes its check: a run cut short goes on from it.
fn there(path: &Path, digest: &str, size: u64) -> bool {
    fs::metadata(path).is_ok_and(|m| m.len() == size)
        && File::open(path).is_ok_and(|mut f| {
            Check::new(digest, Some(size)).is_ok_and(|c| copy_checked("", &mut f, &mut io::sink(), c, size).is_ok())
        })
}

/// The blob of `image`'s repository to `path`, through its check, by way of a file beside it; its progress shown
/// as part of `done` of `total` bytes, to which it adds its own.
fn download(image: &str, digest: &str, size: u64, path: &Path, (done, total): (&mut u64, u64)) -> Result<(), String> {
    let blob = registry::blob(image, digest, size)?;
    let mut r = BlobReader::new(&blob);
    (r.before, r.show) = (*done, Some(total));
    let tmp = path.with_extension("part");
    let name = tmp.display().to_string();
    let mut f = File::create(&tmp).map_err(|e| format!("{name}: {e}"))?;
    let check = Check::new(digest, Some(size))?;
    copy_checked(digest, &mut r, &mut f, check, size).map_err(|e| r.failed.clone().unwrap_or(e))?;
    r.verify()?;
    f.sync_all().and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("{name}: {e}"))?;
    *done += size;
    Ok(())
}

/// Whether the manifest's blob, or the index's it is reached through: written from memory, not downloaded.
fn in_memory(plan: &Plan, digest: &str) -> bool {
    digest == plan.digest || plan.index.as_deref() == Some(digest)
}

/// The blobs of `plan` that the layout `dir` lacks and an earlier copy in `from` has, checked there: by their place
/// in the plan, with the file they are moved from.
fn moves(dir: &Path, plan: &Plan, from: &[PathBuf]) -> Vec<(usize, PathBuf)> {
    let mut v = vec![];
    for (i, b) in plan.blobs.iter().enumerate().filter(|(_, b)| !in_memory(plan, &b.digest)) {
        if dir.join(&b.path).exists() {
            continue;
        }
        let file = from.iter().map(|d| d.join(&b.path)).find(|p| fs::metadata(p).is_ok_and(|m| m.is_file()));
        if let Some(src) = file.filter(|p| there(p, &b.digest, b.size)) {
            v.push((i, src));
        }
    }
    v
}

/// The blobs of a job's layout `dir` that are neither there already nor given by an earlier copy, downloaded. The
/// progress as part of `done` of `total` bytes.
fn fill(j: &Job, dir: &Path, (done, total): (&mut u64, u64)) -> Result<(), String> {
    let blobs = dir.join("blobs/sha256");
    fs::create_dir_all(&blobs).map_err(|e| format!("{}: {e}", blobs.display()))?;
    for (i, b) in j.plan.blobs.iter().enumerate() {
        if in_memory(&j.plan, &b.digest) || j.moves.iter().any(|(m, _)| *m == i) {
            continue;
        }
        let path = dir.join(&b.path);
        if there(&path, &b.digest, b.size) {
            log(&format!("{}: there already", b.digest));
        } else {
            log(&format!("{}: {} MiB", b.digest, b.size.div_ceil(1 << 20)));
            download(&j.w.image, &b.digest, b.size, &path, (&mut *done, total))?;
        }
    }
    Ok(())
}

/// A job's layout `dir`, [`fill`]ed, made whole: the blobs of earlier copies moved in, the manifest (and the index
/// it is reached through), then the catalog, oci-layout and index.json, so that one cut short holds nothing.
fn finish(j: &Job, dir: &Path) -> Result<(), String> {
    let index = dir.join(INDEX_JSON);
    match fs::remove_file(&index) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(format!("{}: {e}", index.display())),
        _ => {}
    }
    let mut bytes = 0;
    for (i, src) in &j.moves {
        let b = &j.plan.blobs[*i];
        let path = dir.join(&b.path);
        fs::rename(src, &path).map_err(|e| format!("{} to {}: {e}", src.display(), path.display()))?;
        bytes += b.size;
    }
    if !j.moves.is_empty() {
        let files = if j.moves.len() == 1 { "1 file".into() } else { format!("{} files", j.moves.len()) };
        log(&format!("{files} ({} MiB) moved from the earlier copy, not downloaded again", bytes >> 20));
    }
    for b in &j.plan.blobs {
        let path = dir.join(&b.path);
        if b.digest == j.plan.digest {
            write_file(&path, &j.got.manifest)?;
        } else if let (Some(i), true) = (&j.got.index, j.plan.index.as_deref() == Some(b.digest.as_str())) {
            write_file(&path, i)?;
        }
    }
    if let Some(c) = j.w.catalog {
        write_file(&dir.join(CATALOG), c)?;
    }
    write_file(&dir.join(OCI_LAYOUT), LAYOUT_VERSION.as_bytes())?;
    write_file(&index, j.plan.index_json.as_bytes())
}

/// A layout taken out of the store: index.json first, so that one cut short holds nothing.
fn remove(dir: &Path) -> Result<(), String> {
    let r = match fs::remove_file(dir.join(INDEX_JSON)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => fs::remove_dir_all(dir),
    };
    r.map_err(|e| format!("{}: {e}", dir.display()))
}

/// The offer `image` names: its reference or an alias of it, or the first image of that name.
pub fn offer(list: &List, image: &str) -> Option<Offer> {
    list.find(image).or_else(|| list.offered().into_iter().find(|o| o.name == image))
}

/// `image` (a reference, an alias of one or a name the catalog's list for `platform` has) by the digest `catalog` gives it,
/// with `catalog` beside it, and the runtime the list names by its digest, into the store at `top`, a file system
/// `fs` with `free` bytes free. A layout that holds the image as that catalog's already is left as it is (one
/// without a catalog gets it); earlier copies of the image give their files once all else is downloaded, then go,
/// with all that is in their directories (their live files); so do the runtimes no stored image's catalog names any
/// more. Returns the image's layout.
pub fn store(
    top: &Path,
    platform: &str,
    fs: FileSystem,
    free: Option<u64>,
    catalog: &[u8],
    image: &str,
) -> Result<PathBuf, String> {
    store_for(top, platform, fs, free, catalog, image, &Platform::NATIVE)
}

/// As [`store`], the runtime for the machine `p` (an index's manifest for it).
fn store_for(
    top: &Path,
    platform: &str,
    fs: FileSystem,
    free: Option<u64>,
    catalog: &[u8],
    image: &str,
    p: &Platform,
) -> Result<PathBuf, String> {
    let list = catalog::list(catalog, platform)?;
    let o = offer(&list, image).ok_or_else(|| format!("the catalog does not name {image}"))?;
    let digest = o.digest.clone().ok_or_else(|| format!("{}: the catalog has no digest for it yet", o.image))?;
    let (Some(runtime), Some(runtime_digest)) = (&list.runtime, list.runtime_digest()) else {
        return Err(format!("the catalog names no runtime for its {platform} images"));
    };
    let images = top.join(DIR);
    let have = layouts(&images);
    let mut todo = vec![];
    let mut layout = None;
    match held(&have, platform, &o.image, &digest) {
        Some((dir, false)) => {
            log(&format!("image {}: in {DIR}/{dir} already; left as it is", o.image));
            layout = Some(images.join(dir));
        }
        Some((dir, true)) => {
            write_file(&images.join(dir).join(CATALOG), catalog)?;
            log(&format!("image {}: in {DIR}/{dir} already, without a catalog; the catalog put beside it", o.image));
            layout = Some(images.join(dir));
        }
        None => todo.push(Wanted {
            what: What::Image,
            dir: format!("{}-{}", layout::layout_name(&o.name, &o.tag), &digest[7..19]),
            image: o.image.clone(),
            digest: digest.clone(),
            catalog: Some(catalog),
            name: None,
        }),
    }
    match have.iter().find(|l| l.holds_for(runtime_digest, p)) {
        Some(l) => log(&format!("runtime {runtime}: in {DIR}/{} already; left as it is", l.name)),
        None => todo.push(Wanted {
            what: What::Runtime,
            dir: format!("runtime-{}", &runtime_digest[7..19]),
            image: runtime.clone(),
            digest: runtime_digest.into(),
            catalog: None,
            name: None,
        }),
    }
    let image_dir = todo.first().filter(|w| w.what == What::Image).map(|w| w.dir.clone());
    let layout = layout
        .or_else(|| image_dir.as_ref().map(|d| images.join(d)))
        .ok_or_else(|| format!("image {}: no layout to store it in", o.image))?;
    let from: Vec<PathBuf> = earlier(&have, platform, &o.image, &digest)
        .into_iter()
        .filter(|d| Some(*d) != image_dir.as_deref())
        .map(|d| images.join(d))
        .collect();
    let mut jobs = vec![];
    for w in todo {
        let from: &[PathBuf] = if w.what == What::Image { &from } else { &[] };
        jobs.push(job(w, &images, &have, from, fs, p)?);
    }
    let total = room(top, &images, &jobs, fs, free)?;
    let mut done = 0;
    for j in &jobs {
        let dir = images.join(&j.w.dir);
        log(&format!("{} {}: into {}", j.w.what, j.w.image, dir.display()));
        fill(j, &dir, (&mut done, total)).map_err(|e| format!("{}: {e}", j.w.image))?;
    }
    for j in &jobs {
        finish(j, &images.join(&j.w.dir)).map_err(|e| format!("{}: {e}", j.w.image))?;
    }
    clean(&images, platform, &from, &o.image);
    Ok(layout)
}

/// The kernel bundle `image` (an artifact, this machine's manifest of what it names now) into the store at `top`, a
/// file system `fs` with `free` bytes free, as kernel-<12 hex digits of its digest>, index.json naming it by `image`.
/// A layout of it that holds that digest is left as it is; one stored by another reference is named by both. Earlier
/// copies of it give their files, then go; one that another reference names too stays, for that one alone. Other
/// layouts stay. Returns its layout, and whether it was stored now.
pub fn store_bundle(top: &Path, fs: FileSystem, free: Option<u64>, image: &str) -> Result<(PathBuf, bool), String> {
    let (digest, _) = registry::manifest_now(image)?;
    let images = top.join(DIR);
    let have = layouts(&images);
    if let Some(l) = have.iter().find(|l| bundles(l, image) && l.holds(&digest)) {
        log(&format!("kernel bundle {image}: in {DIR}/{} already; left as it is", l.name));
        return Ok((images.join(&l.name), false));
    }
    let dir = format!("kernel-{}", &digest[7..19]);
    let earlier = have.iter().filter(|l| bundles(l, image) && l.name != dir);
    let (from, shared): (Vec<_>, Vec<_>) =
        earlier.map(|l| (images.join(&l.name), others(&l.index, image))).partition(|(_, names)| names.is_empty());
    let from: Vec<PathBuf> = from.into_iter().map(|(d, _)| d).collect();
    let here = have.iter().find(|l| l.name == dir && l.holds(&digest)).map(|l| others(&l.index, image));
    let w = Wanted { what: What::Bundle, image: image.into(), digest, dir, catalog: None, name: Some(image.into()) };
    let mut j = job(w, &images, &have, &from, fs, &Platform::NATIVE)?;
    j.plan.index_json = with(&j.plan.index_json, here.unwrap_or_default());
    let total = room(top, &images, std::slice::from_ref(&j), fs, free)?;
    let dir = images.join(&j.w.dir);
    log(&format!("{} {image}: into {}", j.w.what, dir.display()));
    fill(&j, &dir, (&mut 0, total)).and_then(|()| finish(&j, &dir)).map_err(|e| format!("{image}: {e}"))?;
    for d in &from {
        match remove(d) {
            Ok(()) => log(&format!("{}: the earlier copy of the kernel bundle {image}, removed", d.display())),
            Err(e) => log(&format!("the earlier copy of the kernel bundle {image} stays: {e}")),
        }
    }
    for (d, names) in shared {
        match write_file(&d.join(INDEX_JSON), with(NO_MANIFESTS, names).as_bytes()) {
            Ok(()) => log(&format!("{}: no longer {image}'s; it stays for its other references", d.display())),
            Err(e) => log(&format!("the earlier copy of the kernel bundle {image} keeps its name: {e}")),
        }
    }
    Ok((dir, true))
}

/// What the registry sends for `w`, its plan for the file system `fs`, and what of it the earlier copies in `from`
/// give.
fn job<'a>(
    w: Wanted<'a>,
    images: &Path,
    have: &[Held],
    from: &[PathBuf],
    fs: FileSystem,
    p: &Platform,
) -> Result<Job<'a>, String> {
    let r = Reference::parse(&w.image)?;
    log(&format!("{} {}: {} from {}", w.what, w.image, w.digest, r.registry));
    let got = w.what.fetch(&w.image, &w.digest, p)?;
    let plan = match &got.index {
        None => Plan::new(&got.manifest, &w.digest, w.name.as_deref()),
        Some(index) => {
            let d = oci::digest(&got.manifest);
            log(&format!("{} {}: an index; its linux/{p} manifest {d}", w.what, w.image));
            let there = have.iter().find(|l| l.name == w.dir).and_then(|l| layout::manifests(&l.index).ok());
            Plan::new(&got.manifest, &d, None).and_then(|m| m.through(index, &w.digest, &there.unwrap_or_default()))
        }
    };
    let plan = plan.map_err(|e| format!("{}: {e}", w.image))?;
    plan.fits(fs).map_err(|e| format!("{}: {e}; an exFAT or ext4 file system holds it", w.image))?;
    let moves = moves(&images.join(&w.dir), &plan, from);
    Ok(Job { w, got, plan, moves })
}

/// The bytes `jobs` download: the blobs neither in their layout already (a run cut short) nor given by an earlier
/// copy, and the small files. Refused when the file system at `top` has less `free`.
fn room(top: &Path, images: &Path, jobs: &[Job], fs: FileSystem, free: Option<u64>) -> Result<u64, String> {
    let new = |j: &Job, i: usize, b: &layout::Blob| {
        let at = images.join(&j.w.dir).join(&b.path);
        !fs::metadata(at).is_ok_and(|m| m.len() == b.size) && !j.moves.iter().any(|(m, _)| *m == i)
    };
    let total: u64 = jobs
        .iter()
        .map(|j| {
            let small = (LAYOUT_VERSION.len() + j.plan.index_json.len() + j.w.catalog.map_or(0, <[u8]>::len)) as u64;
            let blobs = j.plan.blobs.iter().enumerate().filter(|(i, b)| new(j, *i, b));
            blobs.map(|(_, b)| b.size).sum::<u64>() + small
        })
        .sum();
    log(&format!("to download into {}: {} MiB ({fs:?})", images.display(), total.div_ceil(1 << 20)));
    match free.filter(|&f| f < total) {
        Some(free) => {
            Err(format!("{} has {} MiB free, {} MiB are needed", top.display(), free >> 20, total.div_ceil(1 << 20)))
        }
        None => Ok(total),
    }
}

/// The earlier copies `from` of `image` removed, and the runtimes no stored image's catalog names.
fn clean(images: &Path, platform: &str, from: &[PathBuf], image: &str) {
    for dir in from {
        match remove(dir) {
            Ok(()) => log(&format!("{}: the earlier copy of {image}, removed", dir.display())),
            Err(e) => log(&format!("the earlier copy of {image} stays: {e}")),
        }
    }
    let now = layouts(images);
    match unused_runtimes(&now, platform) {
        Ok(unused) => {
            for d in unused {
                match remove(&images.join(d)) {
                    Ok(()) => log(&format!("{DIR}/{d}: a runtime no stored image's catalog names, removed")),
                    Err(e) => log(&format!("a runtime no stored image's catalog names stays: {e}")),
                }
            }
        }
        Err(e) => log(&format!("runtimes left as they are: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(c: char) -> String {
        format!("sha256:{}", c.to_string().repeat(64))
    }

    const O: &str = "ghcr.io/o/ps5-";
    const P: &str = "ps5";

    /// A catalog naming bazzite:stable (alias latest) at `image` and the runtime at `runtime`.
    fn catalog(image: &str, runtime: &str) -> Vec<u8> {
        format!(
            r#"{{"version":3,"platforms":{{"ps5":{{"method":"bootc","runtime":"ghcr.io/o/psboot-install-runtime@{runtime}",
              "images":[{{"name":"bazzite","image":"{O}bazzite:stable","tag":"stable","aliases":["latest"],"digest":"{image}"}},
                        {{"name":"bluefin","image":"{O}bluefin:lts","tag":"lts","digest":"{}"}}]}}}}}}"#,
            d('b')
        )
        .into_bytes()
    }

    fn held(name: &str, digest: &str, catalog: Option<Vec<u8>>) -> Held {
        let index = format!(
            r#"{{"schemaVersion":2,"manifests":[{{"mediaType":"{}","digest":"{digest}","size":1}}]}}"#,
            oci::MANIFEST
        );
        Held { name: name.into(), index, catalog }
    }

    #[test]
    fn which_layout_is_an_images() {
        let bazzite = format!("{O}bazzite:stable");
        // Stored on two days, each by its own catalog: each is found by its own.
        let old = held("bazzite-old", &d('1'), Some(catalog(&d('1'), &d('e'))));
        let new = held("bazzite-new", &d('2'), Some(catalog(&d('2'), &d('f'))));
        let bluefin = held("bluefin", &d('b'), Some(catalog(&d('1'), &d('e'))));
        let rt = held("runtime-eeeeeeeeeeee", &d('e'), None);
        let all = [new.clone(), old.clone(), bluefin.clone(), rt.clone()];
        let rt_of = |c| Some(format!("ghcr.io/o/psboot-install-runtime@{}", d(c)));
        let (got, bad) = image_of(&all, P, &bazzite);
        assert_eq!(got.map(|(l, s)| (l.name.as_str(), s.digest, s.runtime)), Some(("bazzite-new", d('2'), rt_of('f'))));
        assert!(bad.is_empty());
        assert_eq!(image_of(&all, P, &format!("{O}bazzite:latest")).0.unwrap().0.name, "bazzite-new");
        assert_eq!(image_of(&all, P, &format!("{O}bluefin:lts")).0.unwrap().0.name, "bluefin");
        // By a digest: the layout that holds it, even one without a catalog.
        let (got, _) = image_of(&all, P, &format!("{O}bazzite@{}", d('1')));
        assert_eq!(got.map(|(l, s)| (l.name.as_str(), s.runtime)), Some(("bazzite-old", rt_of('e'))));
        assert_eq!(
            image_of(&all, P, &format!("x@{}", d('e'))).0.map(|(l, s)| (l.name.as_str(), s.runtime)),
            Some((rt.name.as_str(), None))
        );
        // A catalog that gives the image a digest the layout does not hold; one naming another image.
        assert!(image_of(&[held("x", &d('3'), Some(catalog(&d('1'), &d('e'))))], P, &bazzite).0.is_none());
        assert!(image_of(&[bluefin.clone(), rt.clone()], P, &bazzite).0.is_none());
        // A catalog that cannot be read: passed over, said why.
        let broken = held("broken", &d('2'), Some(b"{".to_vec()));
        let v2 = held("v2", &d('2'), Some(br#"{"version":2}"#.to_vec()));
        let three = [broken, v2, old.clone()];
        let (got, bad) = image_of(&three, P, &bazzite);
        assert_eq!(got.unwrap().0.name, "bazzite-old");
        assert_eq!(
            bad,
            [
                "psboot/images/broken/catalog.json: the catalog is not JSON",
                "psboot/images/v2/catalog.json: catalog version 2, this reads version 3"
            ]
        );
    }

    #[test]
    fn held_and_earlier_copies() {
        let bazzite = format!("{O}bazzite:stable");
        let old = held("bazzite-old", &d('1'), Some(catalog(&d('1'), &d('e'))));
        let older = held("bazzite-older", &d('0'), Some(catalog(&d('0'), &d('e'))));
        let new = held("bazzite-new", &d('2'), Some(catalog(&d('2'), &d('f'))));
        let skopeo = held("mine", &d('2'), None);
        let bluefin = held("bluefin", &d('b'), Some(catalog(&d('1'), &d('e'))));
        assert_eq!(super::held(&[skopeo.clone(), new.clone()], P, &bazzite, &d('2')), Some(("bazzite-new", false)));
        assert_eq!(super::held(&[skopeo.clone(), old.clone()], P, &bazzite, &d('2')), Some(("mine", true)));
        assert_eq!(super::held(&[old.clone(), bluefin.clone()], P, &bazzite, &d('2')), None);
        // A layout whose catalog gives another image the digest is not the image's.
        assert_eq!(
            super::held(std::slice::from_ref(&bluefin), P, &format!("{O}bluefin:lts"), &d('b')),
            Some(("bluefin", false))
        );
        assert_eq!(super::held(std::slice::from_ref(&bluefin), P, &bazzite, &d('b')), None);
        let all = [new.clone(), old.clone(), older.clone(), skopeo.clone(), bluefin.clone()];
        assert_eq!(earlier(&all, P, &bazzite, &d('2')), ["bazzite-old", "bazzite-older"]);
        assert_eq!(earlier(&all, P, &bazzite, &d('1')), ["bazzite-new", "bazzite-older"]);
        // By its reference only, not an alias; another image's layout is never one.
        assert!(earlier(&all, P, &format!("{O}bazzite:latest"), &d('2')).is_empty());
        assert!(earlier(&all, P, &format!("{O}bluefin:lts"), &d('9')).iter().all(|n| *n == "bluefin"));
    }

    /// An earlier copy goes whole: its live files, made or cut short, with it.
    #[test]
    fn removed_with_its_live_files() {
        let dir = std::env::temp_dir().join(format!("psboot-registry-remove-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["blobs/sha256", "live", "live.part"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in [INDEX_JSON, "live/live.txt", "live/root.0.squashfs", "live.part/vmlinuz"] {
            fs::write(dir.join(f), "x").unwrap();
        }
        remove(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn runtimes_no_catalog_names() {
        let e = "runtime-eeeeeeeeeeee";
        let image = held("bazzite", &d('1'), Some(catalog(&d('1'), &d('e'))));
        let layouts = [
            image.clone(),
            held(e, &d('e'), None),
            held("runtime-ffffffffffff", &d('f'), None),
            held("my-runtime", &d('f'), None),
            held("runtime-f", &d('f'), None),
        ];
        assert_eq!(unused_runtimes(&layouts, P), Ok(vec!["runtime-ffffffffffff"]));
        assert_eq!(unused_runtimes(&layouts[1..], P), Ok(vec![e, "runtime-ffffffffffff"]));
        let broken = held("broken", &d('2'), Some(b"{".to_vec()));
        assert!(unused_runtimes(&[broken, held(e, &d('e'), None)], P).is_err());
        // Another platform's list names its own runtime: that one stays too, whichever platform asks.
        let asahi = String::from_utf8(catalog(&d('1'), &d('e'))).unwrap().replacen(
            r#""ps5":{"#,
            &format!(r#""asahi":{{"runtime":"r@{}","images":[]}},"ps5":{{"#, d('f')),
            1,
        );
        let two = [held("bazzite", &d('1'), Some(asahi.into_bytes())), layouts[1].clone(), layouts[2].clone()];
        assert_eq!(unused_runtimes(&two, P), Ok(vec![]));
        assert_eq!(unused_runtimes(&two, "asahi"), Ok(vec![]));
        assert_eq!(unused_runtimes(&layouts, "asahi"), Ok(vec!["runtime-ffffffffffff"]));
    }

    /// A download that fails leaves the earlier copy as it was, its files all there; the next one takes them.
    #[test]
    fn an_earlier_copy_outlives_a_failed_download() {
        use crate::standin;
        let mut files = standin::Files::new();
        let (_, rt) = standin::artifact(&mut files, "o/rt", b"runtime");
        let (_, one) = standin::artifact(&mut files, "o/img", b"image one");
        let (two_m, two) = standin::artifact(&mut files, "o/img", b"image two");
        let catalog = |image: &str| {
            format!(
                r#"{{"version":3,"platforms":{{"ps5":{{"method":"bootc","runtime":"reg.test/o/rt@{rt}",
                  "images":[{{"name":"bazzite","image":"reg.test/o/img:stable","tag":"stable","digest":"{image}"}}]}}}}}}"#
            )
            .into_bytes()
        };
        let top = std::env::temp_dir().join(format!("psboot-registry-earlier-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        fs::create_dir_all(&top).unwrap();
        let store = |image: &str| store(&top, P, FileSystem::Ext4, None, &catalog(image), "reg.test/o/img:stable");
        standin::serve(files.clone());
        let old = store(&one).unwrap();
        let all = |dir: &Path| fs::read_dir(dir.join("blobs/sha256")).unwrap().count();
        let old_blobs = all(&old);

        let m = parsed(&old, &two_m).unwrap();
        let layer = format!("o/img/blobs/{}", m.layers[0].digest);
        let mut bad = files.clone();
        bad.insert(layer.clone(), b"image TWO".to_vec());
        standin::serve(bad);
        assert!(store(&two).unwrap_err().contains("digest"));
        assert!(check(&old, &one).is_ok() && all(&old) == old_blobs);
        let new = top.join(DIR).join(format!("bazzite-stable-{}", &two[7..19]));
        assert!(new.exists() && !new.join(INDEX_JSON).exists());

        standin::serve(files);
        assert_eq!(store(&two).unwrap(), new);
        assert!(!old.exists() && check(&new, &two).is_ok());
        fs::remove_dir_all(&top).unwrap();
    }

    /// The runtime named by its index's digest, as the catalog names it: stored for one architecture, found and
    /// checked offline by the index's digest on a machine of that one only; stored again on the other, held for both.
    /// One named by its manifest's digest is stored and found as before. A tampered index or manifest is refused.
    #[test]
    fn a_runtime_through_its_index() {
        use crate::standin;
        let (amd64, arm64) = (Platform { arch: "amd64", variant: None }, Platform { arch: "arm64", variant: None });
        let mut files = standin::Files::new();
        let (a, ad) = standin::artifact(&mut files, "o/rt", b"amd64 runtime");
        let (b, bd) = standin::artifact(&mut files, "o/rt", b"arm64 runtime");
        let index = standin::index(&mut files, "o/rt", "latest", &[("amd64", &a, &ad), ("arm64", &b, &bd)]);
        let (_, image) = standin::artifact(&mut files, "o/img", b"image");
        standin::serve(files);
        let catalog = |rt: &str| {
            format!(
                r#"{{"version":3,"platforms":{{"ps5":{{"method":"bootc","runtime":"reg.test/o/rt@{rt}",
                  "images":[{{"name":"bazzite","image":"reg.test/o/img:stable","tag":"stable","digest":"{image}"}}]}}}}}}"#
            )
            .into_bytes()
        };
        let top = std::env::temp_dir().join(format!("psboot-registry-index-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        fs::create_dir_all(&top).unwrap();
        let store = |c: &[u8], p: &Platform| store_for(&top, P, FileSystem::Ext4, None, c, "reg.test/o/img:stable", p);
        let rt = top.join(DIR).join(format!("runtime-{}", &index[7..19]));
        let layer = |dir: &Path, p: &Platform| {
            fs::read(first_layer(dir, &check_for(dir, &index, p)?)?).map_err(|e| e.to_string())
        };

        store(&catalog(&index), &amd64).unwrap();
        let held =
            |dir: &Path| layouts(&top.join(DIR)).into_iter().find(|l| top.join(DIR).join(&l.name) == dir).unwrap();
        assert!(held(&rt).holds_for(&index, &amd64) && !held(&rt).holds_for(&index, &arm64));
        assert_eq!(layer(&rt, &amd64).unwrap(), b"amd64 runtime");
        assert_eq!(
            layer(&rt, &arm64).unwrap_err(),
            format!(
                "{}: no linux/arm64 manifest of {index}: stored on a machine of another architecture",
                rt.display()
            )
        );
        let s = Store::open(&top, P).unwrap();
        assert_eq!(s.holding(&index).is_some(), oci::ARCH == "amd64");
        assert_eq!(s.image("reg.test/o/img:stable").0.unwrap().1.runtime, Some(format!("reg.test/o/rt@{index}")));

        // Stored again on an arm64 machine: the same layout, now for both.
        store(&catalog(&index), &arm64).unwrap();
        assert!(held(&rt).holds_for(&index, &amd64) && held(&rt).holds_for(&index, &arm64));
        assert_eq!(layer(&rt, &arm64).unwrap(), b"arm64 runtime");
        assert_eq!(layer(&rt, &amd64).unwrap(), b"amd64 runtime");
        assert_eq!(layout::manifests(&held(&rt).index).unwrap().len(), 3);
        assert!(Store::open(&top, P).unwrap().holding(&index).is_some());
        // Again: there already.
        store(&catalog(&index), &arm64).unwrap();
        assert_eq!(layout::manifests(&held(&rt).index).unwrap().len(), 3);

        // A tampered index, then a tampered manifest, is refused.
        let blob = |d: &str| rt.join(oci::blob_path(d).unwrap());
        let i = fs::read(blob(&index)).unwrap();
        fs::write(blob(&index), String::from_utf8(i.clone()).unwrap().replace("arm64", "amd64")).unwrap();
        assert!(layer(&rt, &arm64).unwrap_err().contains("the data's digest is"));
        fs::write(blob(&index), &i).unwrap();
        fs::write(blob(&bd), String::from_utf8(b.clone()).unwrap().replace("zstd", "gzip")).unwrap();
        assert!(layer(&rt, &arm64).unwrap_err().contains("the data's digest is"));
        fs::write(blob(&bd), &b).unwrap();
        assert!(layer(&rt, &arm64).is_ok());

        // A catalog naming the runtime by one of the manifests: that layout holds it already. In a store without
        // it, it is stored as before, for any machine.
        store(&catalog(&ad), &arm64).unwrap();
        assert!(rt.exists() && layouts(&top.join(DIR)).len() == 2);
        let top2 = top.join("2");
        fs::create_dir_all(&top2).unwrap();
        store_for(&top2, P, FileSystem::Ext4, None, &catalog(&ad), "reg.test/o/img:stable", &arm64).unwrap();
        let old = top2.join(DIR).join(format!("runtime-{}", &ad[7..19]));
        let index_json = fs::read_to_string(old.join(INDEX_JSON)).unwrap();
        assert!(layout::holds_for(&index_json, &ad, &arm64) == Ok(true) && !index_json.contains("platform"));
        let m = check_for(&old, &ad, &arm64).unwrap();
        assert_eq!(fs::read(first_layer(&old, &m).unwrap()).unwrap(), b"amd64 runtime");
        fs::remove_dir_all(&top).unwrap();
    }

    /// A kernel bundle by its tag: a layout of its own named by its digest, which gives the files and digests the
    /// registry gives; left as it is while the tag names it; a newer one takes what it shares from it, which goes,
    /// and the other layouts stay.
    #[test]
    fn a_kernel_bundle() {
        use crate::standin;
        const B: &str = "reg.test/o/platform:latest";
        let old: [(&str, &[u8]); 4] =
            [("vmlinuz", b"k1"), ("bundle.img", b"modules"), ("native", b"CONFIG_X"), ("x", b"x")];
        let mut served = standin::Files::new();
        let d1 = standin::bundle(&mut served, "o/platform", "latest", &old);
        standin::serve(served.clone());
        let top = std::env::temp_dir().join(format!("psboot-registry-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let images = top.join(DIR);
        fs::create_dir_all(images.join("runtime-eeeeeeeeeeee")).unwrap();
        fs::write(images.join("runtime-eeeeeeeeeeee/oci-layout"), LAYOUT_VERSION).unwrap();
        fs::write(images.join("runtime-eeeeeeeeeeee/index.json"), held("", &d('e'), None).index).unwrap();

        let (dir, new) = store_bundle(&top, FileSystem::Fat, None, B).unwrap();
        assert_eq!((dir.clone(), new), (images.join(format!("kernel-{}", &d1[7..19])), true));
        let s = Store::open(&top, P).unwrap();
        assert_eq!(s.bundle(B), Some((dir.clone(), d1.clone())));
        assert_eq!(s.bundle(&format!("reg.test/o/platform@{d1}")), Some((dir.clone(), d1.clone())));
        assert_eq!(s.bundle("reg.test/o/other:latest"), None);
        assert!(s.image(B).0.is_none() && s.holding(&d1).is_some());
        check(&dir, &d1).unwrap();
        let names = ["vmlinuz", "bundle.img", "native"];
        assert_eq!(files(&dir, &d1, &names).unwrap(), crate::files(B, &names).unwrap());
        assert_eq!(titles(&dir, &d1).unwrap(), crate::titles(B).unwrap());
        assert_eq!(store_bundle(&top, FileSystem::Fat, None, B).unwrap(), (dir.clone(), false));

        // A newer bundle under the tag: its own layout, the kernel moved from the earlier one, which goes.
        let newer: [(&str, &[u8]); 3] = [("vmlinuz", b"k1"), ("bundle.img", b"modules 2"), ("native", b"CONFIG_X")];
        let d2 = standin::bundle(&mut served, "o/platform", "latest", &newer);
        standin::serve(served.clone());
        let (dir2, _) = store_bundle(&top, FileSystem::Fat, None, B).unwrap();
        assert!(dir2 != dir && !dir.exists());
        let names: Vec<String> = layouts(&images).into_iter().map(|l| l.name).collect();
        assert_eq!(names, [format!("kernel-{}", &d2[7..19]), "runtime-eeeeeeeeeeee".into()]);
        assert_eq!(files(&dir2, &d2, &["bundle.img"]).unwrap(), [("bundle.img".to_string(), b"modules 2".to_vec())]);

        // By a second reference: named by both, nothing stored twice, and each leaves it for the other.
        const S: &str = "reg.test/o/platform:stable";
        assert_eq!(standin::bundle(&mut served, "o/platform", "stable", &newer), d2);
        standin::serve(served.clone());
        assert_eq!(store_bundle(&top, FileSystem::Fat, None, S).unwrap(), (dir2.clone(), true));
        let bundle = |image: &str| Store::open(&top, P).unwrap().bundle(image);
        for image in [B, S] {
            assert_eq!(bundle(image), Some((dir2.clone(), d2.clone())), "{image}");
            assert_eq!(store_bundle(&top, FileSystem::Fat, None, image).unwrap(), (dir2.clone(), false));
        }
        let d3 = standin::bundle(&mut served, "o/platform", "latest", &old);
        standin::serve(served);
        let (dir3, _) = store_bundle(&top, FileSystem::Fat, None, B).unwrap();
        assert_eq!((bundle(B), bundle(S)), (Some((dir3, d3)), Some((dir2.clone(), d2.clone()))));
        check(&dir2, &d2).unwrap();

        // A blob that is not what its digest says is refused.
        let kernel = dir2.join(oci::blob_path(&oci::digest(b"k1")).unwrap());
        fs::write(&kernel, b"k2").unwrap();
        assert!(files(&dir2, &d2, &["vmlinuz"]).unwrap_err().contains(&kernel.display().to_string()));
        fs::remove_dir_all(&top).unwrap();
    }
}
