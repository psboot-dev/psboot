//! The image store (`psboot/images/`, psboot_images::store) on a mounted file system: its layouts and which is an
//! image's; a layout's blobs checked before use; and an image with the runtime that installs it, and a platform's
//! artifact, each by its reference, stored for an install without the network.
use crate::blob::BlobReader;
use crate::registry::{self, MANIFEST_MAX};
use crate::{CANCEL, Reference, log, tick};
use psboot_images::oci::{self, Check, Image, ImagePlatform, Manifest, Platform, REF_NAME};
use psboot_images::store::{
    self as layout, DIR, FileSystem, INDEX_JSON, KERNEL, LAYOUT_VERSION, OCI_LAYOUT, Plan, RUNTIME, made_for,
};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const CHUNK: usize = 1 << 20;
const REPORT: Duration = Duration::from_secs(30);
/// An index.json that names nothing.
const NO_MANIFESTS: &str = r#"{"schemaVersion":2,"manifests":[]}"#;

/// A layout as read: its directory's name and its index.json.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub name: String,
    pub index: String,
}

impl Held {
    /// Whether it holds the manifest `digest`.
    pub fn holds(&self, digest: &str) -> bool {
        layout::holds(&self.index, digest) == Ok(true)
    }

    /// Whether it holds `digest` for `p`: an index's only with its manifest for `p` ([`layout::holds_for`]).
    fn holds_for(&self, digest: &str, p: &Platform) -> bool {
        layout::holds_for(&self.index, digest, p) == Ok(true)
    }

    /// Its images for `p` by reference, each with its manifest's digest ([`layout::images`]).
    fn images(&self, p: &Platform) -> Vec<(String, String)> {
        layout::images(&self.name, &self.index, p)
    }

    /// The digest of the manifest it holds as `image` for `p`: the one stored by that reference, or the one `image`
    /// names itself.
    fn stored_as(&self, image: &str, p: &Platform) -> Option<String> {
        let r = Reference::parse(image).ok()?;
        let name = r.to_string();
        let named = self.images(p).into_iter().find(|(i, _)| *i == name).map(|(_, d)| d);
        named.or_else(|| r.digest.filter(|d| self.holds_for(d, p)))
    }

    /// The one manifest it holds; None with several, or none.
    fn only(&self) -> Option<String> {
        let m = layout::manifests(&self.index).ok()?;
        (m.len() == 1).then(|| m.into_iter().next().map(|m| m.digest)).flatten()
    }
}

/// Of `layouts`, in their order, the first that is `image`'s for `p` ([`Held::stored_as`]), with the digest.
pub fn image_of<'a>(layouts: &'a [Held], image: &str, p: &Platform) -> Option<(&'a Held, String)> {
    layouts.iter().find_map(|l| Some((l, l.stored_as(image, p)?)))
}

/// Whether `layouts` have `image` at `digest` already: the first that holds it as that, (name, false); else the first
/// that holds nothing else and names no image (as `skopeo copy` to `oci:<dir>` leaves it), to be named by the
/// reference, (name, true).
fn held<'a>(layouts: &'a [Held], image: &str, digest: &str, p: &Platform) -> Option<(&'a str, bool)> {
    let stored = |l: &&Held| l.stored_as(image, p).as_deref() == Some(digest);
    let bare = |l: &&Held| {
        let named = layout::images(&l.name, &l.index, p);
        l.only().as_deref() == Some(digest) && named.is_empty() && !made(&l.name)
    };
    let found = layouts.iter().find(stored).map(|l| (l, false));
    found.or_else(|| layouts.iter().find(bare).map(|l| (l, true))).map(|(l, add)| (l.name.as_str(), add))
}

/// The earlier copies of `image` for `p`: the layouts that hold it with another digest than `digest`, and nothing
/// else.
fn earlier<'a>(layouts: &'a [Held], image: &str, digest: &str, p: &Platform) -> Vec<&'a str> {
    let other = |l: &&Held| l.only().is_some() && l.images(p).iter().any(|(i, d)| i == image && d != digest);
    layouts.iter().filter(other).map(|l| l.name.as_str()).collect()
}

fn made(name: &str) -> bool {
    made_for(RUNTIME, name) || made_for(KERNEL, name)
}

/// The runtime layouts [`store`] made that are not `runtime`'s (a digest).
fn unused_runtimes<'a>(layouts: &'a [Held], runtime: &str) -> Vec<&'a str> {
    let unused = |l: &&Held| {
        made_for(RUNTIME, &l.name)
            && layout::manifests(&l.index).is_ok_and(|m| !m.is_empty() && !m.iter().any(|m| m.digest == runtime))
    };
    layouts.iter().filter(unused).map(|l| l.name.as_str()).collect()
}

/// Whether `l` is a layout [`store_artifact`] made for the artifact `image`: its index.json names it by that reference,
/// or holds the digest `image` names.
fn names_artifact(l: &Held, image: &str) -> bool {
    let digest = image.split_once('@').map(|(_, d)| d);
    made_for(KERNEL, &l.name)
        && layout::manifests(&l.index)
            .is_ok_and(|m| m.iter().any(|m| m.note(REF_NAME) == Some(image) || Some(m.digest.as_str()) == digest))
}

/// Of `layouts`, in their order, the first that is the artifact `image`'s ([`store_artifact`]).
fn artifact_of<'a>(layouts: &'a [Held], image: &str) -> Option<&'a Held> {
    layouts.iter().find(|l| names_artifact(l, image))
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

/// A store: the top of the file system it is on, and its layouts by name.
pub struct Store {
    pub top: PathBuf,
    pub layouts: Vec<Held>,
}

impl Store {
    /// The store at the top of a mounted file system; None when psboot/images holds no layout.
    pub fn open(top: &Path) -> Option<Store> {
        let layouts = layouts(&top.join(DIR));
        (!layouts.is_empty()).then(|| Store { top: top.to_path_buf(), layouts })
    }

    fn dir(&self, l: &Held) -> PathBuf {
        self.top.join(DIR).join(&l.name)
    }

    /// The first layout that holds the manifest `digest` for this machine ([`Held::holds_for`]).
    pub fn holding(&self, digest: &str) -> Option<PathBuf> {
        self.layouts.iter().find(|l| l.holds_for(digest, &Platform::NATIVE)).map(|l| self.dir(l))
    }

    /// The first layout that is `image`'s for this machine ([`image_of`]): its directory and the digest.
    pub fn image(&self, image: &str) -> Option<(PathBuf, String)> {
        image_of(&self.layouts, image, &Platform::NATIVE).map(|(l, d)| (self.dir(l), d))
    }

    /// Any installer runtime for this machine: its directory and its digest, its index's where it has one.
    pub fn runtime(&self) -> Option<(PathBuf, String)> {
        let digest = |l: &Held| Some(layout::manifests(&l.index).ok()?.into_iter().next()?.digest);
        let mut ours = self.layouts.iter().filter(|l| layout::runtime_for(&l.name, &l.index, &Platform::NATIVE));
        ours.find_map(|l| Some((self.dir(l), digest(l)?)))
    }

    /// The layout of the artifact `image` ([`artifact_of`]): its directory and the manifest digest it holds.
    pub fn artifact(&self, image: &str) -> Option<(PathBuf, String)> {
        let l = artifact_of(&self.layouts, image)?;
        let m = layout::manifests(&l.index).ok()?.into_iter().find(|m| m.media_type == oci::MANIFEST)?;
        Some((self.dir(l), m.digest))
    }
}

/// Each directory of `images` with an oci-layout of version 1 and an index.json, by name.
pub fn layouts(images: &Path) -> Vec<Held> {
    let mut v: Vec<Held> = fs::read_dir(images)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let d = e.path();
            layout::layout(&small_text(&d.join(OCI_LAYOUT)).ok()?).ok()?;
            let index = small_text(&d.join(INDEX_JSON)).ok()?;
            Some(Held { name: e.file_name().into_string().ok()?, index })
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// The directories of `images` named `prefix`-<12 hex digits> with blobs and no index.json: what a store or a removal
/// cut short left, which no layout names.
fn cut_short(images: &Path, prefix: &str) -> Vec<PathBuf> {
    let hex = |n: &str| n.len() == 12 && n.bytes().all(|b| b.is_ascii_hexdigit());
    let named = |d: &PathBuf| {
        let name = d.file_name().and_then(|n| n.to_str());
        name.and_then(|n| n.strip_prefix(prefix)?.strip_prefix('-')).is_some_and(hex)
    };
    let all = fs::read_dir(images).into_iter().flatten().flatten().map(|e| e.path());
    let mut v: Vec<PathBuf> =
        all.filter(|d| named(d) && d.join("blobs").is_dir() && !d.join(INDEX_JSON).exists()).collect();
    v.sort();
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
    let (b, digest) = match registry::for_platform(&b, p).map_err(|e| format!("{}: {digest}: {e}", dir.display()))? {
        None => (b, digest.to_string()),
        Some(e) => {
            let path = dir.join(oci::blob_path(&e.digest)?);
            if !path.exists() {
                return Err(format!(
                    "{}: no linux/{p} manifest of {digest}: stored on a machine of another architecture",
                    dir.display()
                ));
            }
            let m = read_blob(dir, &e.digest)?;
            if let Some(size) = e.size.filter(|&s| s != m.len() as u64) {
                return Err(format!("{}: {} bytes, the index says {size}", path.display(), m.len()));
            }
            (m, e.digest)
        }
    };
    let path = dir.join(oci::blob_path(&digest)?);
    let plan = Plan::new(&b, &digest).map_err(|e| format!("{}: {e}", path.display()))?;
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
    let image = parsed(dir, &read_manifest(dir, digest, &Platform::NATIVE)?.0)?;
    let mut files = vec![];
    for l in &image.layers {
        let Some(title) = l.note(oci::TITLE).filter(|t| names.contains(t)) else { continue };
        let (d, size) = (l.digest.as_str(), l.size.unwrap_or_default());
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
    let image = parsed(dir, &read_manifest(dir, digest, &Platform::NATIVE)?.0)?;
    Ok(image.layers.into_iter().map(|l| (l.note(oci::TITLE).unwrap_or_default().into(), l.digest)).collect())
}

/// What the registry sent: the manifest, and the index it was reached through.
struct Fetched {
    manifest: Vec<u8>,
    index: Option<Vec<u8>>,
}

impl Fetched {
    /// What `image` names now, for `p`.
    fn new(image: &str, p: &Platform) -> Result<Fetched, String> {
        let (index, manifest) = registry::manifest_of(image, p)?;
        Ok(Fetched { manifest, index })
    }

    fn digest(&self) -> String {
        oci::digest(&self.manifest)
    }

    /// The machine it is for, by the index, or by the config of an image without one, which is downloaded; refused
    /// when that is not `p`.
    fn platform(&self, image: &str, p: &Platform) -> Result<Option<ImagePlatform>, String> {
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        if let Some(Manifest::Index(m)) = self.index.as_deref().and_then(|i| Manifest::parse(&text(i))) {
            let d = self.digest();
            return Ok(m.into_iter().find(|m| m.digest == d).and_then(|m| m.platform));
        }
        let Some(Manifest::Image(Image { config: Some(c), .. })) = Manifest::parse(&text(&self.manifest)) else {
            return Ok(None);
        };
        let (digest, size) = c.checked()?;
        if size > MANIFEST_MAX {
            return Err(format!("{digest}: {} MiB is too big for an image's config", size >> 20));
        }
        let mut b = vec![];
        let blob = registry::blob(image, digest, size)?;
        let mut r = BlobReader::new(&blob);
        r.read_to_end(&mut b).map_err(|e| format!("{digest}: {e}"))?;
        r.verify()?;
        match ImagePlatform::of_config(&text(&b)) {
            Some(i) if !p.fits(&i) => Err(format!("the image is for linux/{i}, this machine is linux/{p}")),
            i => Ok(i),
        }
    }
}

/// What goes into the store: `what` it is and its reference, its layout's directory, what the registry sent, its
/// plan, and the blobs (by their place in the plan) that an earlier copy gives, from where.
struct Job {
    what: &'static str,
    image: String,
    dir: PathBuf,
    got: Fetched,
    plan: Plan,
    moves: Vec<(usize, PathBuf)>,
}

/// What is written before it is `path`.
fn unfinished(path: &Path) -> PathBuf {
    path.with_extension("part")
}

/// `bytes` to `path` by way of a file beside it, synced.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = unfinished(path);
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
    let tmp = unfinished(path);
    let name = tmp.display().to_string();
    let mut f = File::create(&tmp).map_err(|e| format!("{name}: {e}"))?;
    io::copy(&mut r, &mut f).map_err(|e| r.failed.clone().unwrap_or_else(|| format!("{name}: {e}")))?;
    r.verify()?;
    f.sync_all().and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("{name}: {e}"))?;
    *done += size;
    Ok(())
}

/// Whether the layout `dir` holds `digest` for `p`, every blob whole ([`check_for`]). One that does not is said, to be
/// stored again. Cancelled, it is not known.
fn whole(dir: &Path, digest: &str, p: &Platform) -> Result<bool, String> {
    match check_for(dir, digest, p) {
        Ok(_) => Ok(true),
        Err(e) if CANCEL.load(Ordering::Relaxed) => Err(e),
        Err(e) => {
            log(&format!("{e}: a bad copy, stored again"));
            Ok(false)
        }
    }
}

/// The job `j` for a layout there already, whose index.json `index` stays: its bad blobs go, to be downloaded again.
fn again(mut j: Job, index: &str) -> Result<Job, String> {
    j.plan.index_json = index.into();
    for b in &j.plan.blobs {
        let path = j.dir.join(&b.path);
        if path.exists() && !there(&path, &b.digest, b.size) {
            if CANCEL.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(j)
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

/// The blobs of a job's layout that are neither there already nor given by an earlier copy, downloaded. The
/// progress as part of `done` of `total` bytes.
fn fill(j: &Job, (done, total): (&mut u64, u64)) -> Result<(), String> {
    let blobs = j.dir.join("blobs/sha256");
    fs::create_dir_all(&blobs).map_err(|e| format!("{}: {e}", blobs.display()))?;
    for (i, b) in j.plan.blobs.iter().enumerate() {
        if in_memory(&j.plan, &b.digest) || j.moves.iter().any(|(m, _)| *m == i) {
            continue;
        }
        let path = j.dir.join(&b.path);
        if there(&path, &b.digest, b.size) {
            log(&format!("{}: there already", b.digest));
        } else {
            log(&format!("{}: {} MiB", b.digest, b.size.div_ceil(1 << 20)));
            download(&j.image, &b.digest, b.size, &path, (&mut *done, total))?;
        }
    }
    Ok(())
}

/// A job's layout, [`fill`]ed, made whole: the blobs of earlier copies moved in, the manifest (and the index it is
/// reached through), then oci-layout and index.json, so that one cut short holds nothing.
fn finish(j: &Job) -> Result<(), String> {
    let dir = &j.dir;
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

/// `image` as it is now, for this machine, and the installer runtime `runtime` (named by its digest) into the store at
/// `top`, a file system `fs` with `free` bytes free. A layout that holds the image already is left as it is (one
/// without a name gets the reference), but for its bad files, which are downloaded again; earlier copies of it give
/// their files once all else is downloaded, then go, with all that is in their directories (their live files); so do
/// other runtimes. When the registry does not answer, an image stored already is left as it is. Returns the image's
/// layout and its manifest's digest.
pub fn store(
    top: &Path,
    fs: FileSystem,
    free: Option<u64>,
    image: &str,
    runtime: &str,
) -> Result<(PathBuf, String), String> {
    store_for(top, fs, free, image, runtime, &Platform::NATIVE)
}

/// As [`store`], for the machine `p`.
fn store_for(
    top: &Path,
    fs: FileSystem,
    free: Option<u64>,
    image: &str,
    runtime: &str,
    p: &Platform,
) -> Result<(PathBuf, String), String> {
    let r = Reference::parse(image)?;
    let image = r.to_string();
    let wanted = Reference::parse(runtime)?.digest;
    let wanted = wanted.ok_or_else(|| format!("the installer runtime {runtime} is not named by its digest"))?;
    let images = top.join(DIR);
    let have = layouts(&images);
    let got = match (Fetched::new(&image, p), image_of(&have, &image, p)) {
        (Err(e), Some((l, digest))) => {
            log(&format!("{e}; {image} is in {DIR}/{} already; left as it is", l.name));
            return Ok((images.join(&l.name), digest));
        }
        (got, _) => got?,
    };
    let digest = got.digest();
    let last = r.repository.rsplit('/').next().unwrap_or_default();
    let name = layout::layout_name(last, r.tag.as_deref().unwrap_or("digest"));
    let earlier: Vec<PathBuf> = earlier(&have, &image, &digest, p).into_iter().map(|d| images.join(d)).collect();
    let from = [&earlier[..], &cut_short(&images, &name)].concat();
    let at = |e| format!("{image}: {e}");
    let mut jobs = vec![];
    let layout = match held(&have, &image, &digest, p) {
        Some((dir, false)) => {
            let (name, dir) = (dir, images.join(dir));
            if whole(&dir, &digest, p)? {
                log(&format!("image {image}: in {DIR}/{name} already; left as it is"));
            } else {
                let plan = Plan::new(&got.manifest, &digest).map_err(at)?;
                let index = have.iter().find(|l| l.name == name).map_or("", |l| l.index.as_str());
                jobs.push(again(job("image", &image, dir.clone(), (got, plan), &from, fs)?, index)?);
            }
            dir
        }
        Some((dir, true)) => {
            let platform = got.platform(&image, p).map_err(at)?;
            let plan = Plan::new(&got.manifest, &digest).map_err(at)?.named(&image, platform.as_ref());
            write_file(&images.join(dir).join(INDEX_JSON), plan.index_json.as_bytes())?;
            log(&format!("image {image}: in {DIR}/{dir} already, without its name, which it now has"));
            let dir = images.join(dir);
            if !whole(&dir, &digest, p)? {
                let index = plan.index_json.clone();
                jobs.push(again(job("image", &image, dir.clone(), (got, plan), &from, fs)?, &index)?);
            }
            dir
        }
        None => {
            log(&format!("image {image}: {digest} from {}", r.registry));
            let platform = got.platform(&image, p).map_err(at)?;
            let plan = Plan::new(&got.manifest, &digest).map_err(at)?.named(&image, platform.as_ref());
            let dir = images.join(format!("{name}-{}", &digest[7..19]));
            jobs.push(job("image", &image, dir.clone(), (got, plan), &from, fs)?);
            dir
        }
    };
    match have.iter().find(|l| l.holds_for(&wanted, p)) {
        Some(l) if whole(&images.join(&l.name), &wanted, p)? => {
            log(&format!("runtime {runtime}: in {DIR}/{} already; left as it is", l.name))
        }
        Some(l) => {
            let j = runtime_job(runtime, &wanted, &images, &have, fs, p)?;
            jobs.push(again(Job { dir: images.join(&l.name), ..j }, &l.index)?);
        }
        None => jobs.push(runtime_job(runtime, &wanted, &images, &have, fs, p)?),
    }
    let cut = [name.as_str(), RUNTIME];
    let total = room(top, &images, (&jobs, &cut), fs, free)?;
    let mut done = 0;
    for j in &jobs {
        log(&format!("{} {}: into {}", j.what, j.image, j.dir.display()));
        fill(j, (&mut done, total)).map_err(|e| format!("{}: {e}", j.image))?;
    }
    for j in &jobs {
        finish(j).map_err(|e| format!("{}: {e}", j.image))?;
    }
    clean(&images, &earlier, &image, &wanted);
    remove_cut_short(&images, &cut, &jobs);
    Ok((layout, digest))
}

/// The runtime `runtime`, whose digest is `digest`, for `p`: named by an index, beside the manifests for other
/// machines a layout of it has already.
fn runtime_job(
    runtime: &str,
    digest: &str,
    images: &Path,
    have: &[Held],
    fs: FileSystem,
    p: &Platform,
) -> Result<Job, String> {
    log(&format!("runtime {runtime}"));
    let got = Fetched::new(runtime, p)?;
    let name = format!("{RUNTIME}-{}", &digest[7..19]);
    let d = got.digest();
    let mut plan = Plan::new(&got.manifest, &d);
    if let Some(index) = &got.index {
        log(&format!("runtime {runtime}: an index; its linux/{p} manifest {d}"));
        let there = have.iter().find(|l| l.name == name).and_then(|l| layout::manifests(&l.index).ok());
        plan = plan.and_then(|m| m.through(index, digest, &there.unwrap_or_default()));
    }
    let plan = plan.map_err(|e| format!("{runtime}: {e}"))?;
    job("runtime", runtime, images.join(name), (got, plan), &cut_short(images, RUNTIME), fs)
}

/// The artifact `image` (this machine's manifest of what it names now) into the store at `top`, a
/// file system `fs` with `free` bytes free, as kernel-<12 hex digits of its digest>, index.json naming it by `image`.
/// A layout of it that holds that digest, or any when the registry does not answer, is left as it is, but for its bad
/// files, which are downloaded again; one stored by
/// another reference is named by both. Earlier copies of it give their files, then go; one that another reference names
/// too stays, for that one alone. Other
/// layouts stay. Returns its layout, and whether it was stored now.
pub fn store_artifact(top: &Path, fs: FileSystem, free: Option<u64>, image: &str) -> Result<(PathBuf, bool), String> {
    let images = top.join(DIR);
    let have = layouts(&images);
    let got = match (Fetched::new(image, &Platform::NATIVE), artifact_of(&have, image)) {
        (Err(e), Some(l)) => {
            log(&format!("{e}; artifact {image}: in {DIR}/{} already; left as it is", l.name));
            return Ok((images.join(&l.name), false));
        }
        (got, _) => got?,
    };
    let digest = got.digest();
    if let Some(l) = have.iter().find(|l| names_artifact(l, image) && l.holds(&digest)) {
        let dir = images.join(&l.name);
        if whole(&dir, &digest, &Platform::NATIVE)? {
            log(&format!("artifact {image}: in {DIR}/{} already; left as it is", l.name));
            return Ok((dir, false));
        }
        let plan = Plan::new(&got.manifest, &digest).map_err(|e| format!("{image}: {e}"))?;
        let j = again(job("artifact", image, dir, (got, plan), &[], fs)?, &l.index)?;
        let total = room(top, &images, (std::slice::from_ref(&j), &[KERNEL]), fs, free)?;
        fill(&j, (&mut 0, total)).and_then(|()| finish(&j)).map_err(|e| format!("{image}: {e}"))?;
        return Ok((j.dir, true));
    }
    let name = format!("{KERNEL}-{}", &digest[7..19]);
    let earlier = have.iter().filter(|l| names_artifact(l, image) && l.name != name);
    let (from, shared): (Vec<_>, Vec<_>) =
        earlier.map(|l| (images.join(&l.name), others(&l.index, image))).partition(|(_, names)| names.is_empty());
    let from: Vec<PathBuf> = from.into_iter().map(|(d, _)| d).collect();
    let here = have.iter().find(|l| l.name == name && l.holds(&digest)).map(|l| others(&l.index, image));
    let mut plan = Plan::new(&got.manifest, &digest).map_err(|e| format!("{image}: {e}"))?.named(image, None);
    plan.index_json = with(&plan.index_json, here.unwrap_or_default());
    let gives = [&from[..], &cut_short(&images, KERNEL)].concat();
    let j = job("artifact", image, images.join(name), (got, plan), &gives, fs)?;
    let total = room(top, &images, (std::slice::from_ref(&j), &[KERNEL]), fs, free)?;
    log(&format!("{} {image}: into {}", j.what, j.dir.display()));
    fill(&j, (&mut 0, total)).and_then(|()| finish(&j)).map_err(|e| format!("{image}: {e}"))?;
    remove_cut_short(&images, &[KERNEL], std::slice::from_ref(&j));
    for d in &from {
        match remove(d) {
            Ok(()) => log(&format!("{}: the earlier copy of the artifact {image}, removed", d.display())),
            Err(e) => log(&format!("the earlier copy of the artifact {image} stays: {e}")),
        }
    }
    for (d, names) in shared {
        match write_file(&d.join(INDEX_JSON), with(NO_MANIFESTS, names).as_bytes()) {
            Ok(()) => log(&format!("{}: no longer {image}'s; it stays for its other references", d.display())),
            Err(e) => log(&format!("the earlier copy of the artifact {image} keeps its name: {e}")),
        }
    }
    Ok((j.dir, true))
}

/// `image`, sent and planned, into the layout `dir` on the file system `fs`, with what the earlier copies in `from`
/// give of it.
fn job(
    what: &'static str,
    image: &str,
    dir: PathBuf,
    (got, plan): (Fetched, Plan),
    from: &[PathBuf],
    fs: FileSystem,
) -> Result<Job, String> {
    plan.fits(fs).map_err(|e| format!("{image}: {e}; an exFAT or ext4 file system holds it"))?;
    let moves = moves(&dir, &plan, from);
    Ok(Job { what, image: image.into(), dir, got, plan, moves })
}

/// The bytes `jobs` download: the blobs neither in their layout already (a run cut short) nor given by an earlier
/// copy, and the small files. Refused when the file system at `top` has less `free`, after [`remove_cut_short`] of the
/// prefixes `cut`.
fn room(
    top: &Path,
    images: &Path,
    (jobs, cut): (&[Job], &[&str]),
    fs: FileSystem,
    free: Option<u64>,
) -> Result<u64, String> {
    let freed = remove_cut_short(images, cut, jobs);
    let free = free.map(|f| f.saturating_add(freed));
    let new = |j: &Job, i: usize, b: &layout::Blob| {
        let at = j.dir.join(&b.path);
        !fs::metadata(at).is_ok_and(|m| m.len() == b.size) && !j.moves.iter().any(|(m, _)| *m == i)
    };
    let total: u64 = jobs
        .iter()
        .map(|j| {
            let small = (LAYOUT_VERSION.len() + j.plan.index_json.len()) as u64;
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

/// The earlier copies `from` of `image` removed, and the runtimes but `runtime` ([`unused_runtimes`]).
fn clean(images: &Path, from: &[PathBuf], image: &str, runtime: &str) {
    for dir in from {
        match remove(dir) {
            Ok(()) => log(&format!("{}: the earlier copy of {image}, removed", dir.display())),
            Err(e) => log(&format!("the earlier copy of {image} stays: {e}")),
        }
    }
    let now = layouts(images);
    for d in unused_runtimes(&now, runtime) {
        match remove(&images.join(d)) {
            Ok(()) => log(&format!("{DIR}/{d}: an earlier installer runtime, removed")),
            Err(e) => log(&format!("the earlier installer runtime {DIR}/{d} stays: {e}")),
        }
    }
}

/// What is [`cut_short`] of these prefixes in `images`, removed, but for the layouts `jobs` go on with, which lose
/// their unfinished blobs alone, and the files they move. Returns the bytes that frees.
fn remove_cut_short(images: &Path, prefixes: &[&str], jobs: &[Job]) -> u64 {
    let moved = |p: &Path| jobs.iter().flat_map(|j| &j.moves).any(|(_, src)| src == p);
    let mut freed = 0;
    for d in prefixes.iter().flat_map(|p| cut_short(images, p)).filter(|d| jobs.iter().all(|j| j.dir != *d)) {
        match remove_but(&d, &moved, &mut freed) {
            Ok(()) if d.exists() => {}
            Ok(()) => log(&format!("{}: a download cut short, removed", d.display())),
            Err(e) => log(&format!("the download cut short {} stays: {e}", d.display())),
        }
    }
    for part in jobs.iter().flat_map(|j| j.plan.blobs.iter().map(|b| unfinished(&j.dir.join(&b.path)))) {
        let len = fs::symlink_metadata(&part).map_or(0, |m| m.len());
        freed += fs::remove_file(&part).map_or(0, |()| len);
    }
    freed
}

/// `path` removed with all in it but the files `kept`, and the directories those are in; the bytes added to `freed`.
fn remove_but(path: &Path, kept: &dyn Fn(&Path) -> bool, freed: &mut u64) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if m.is_dir() {
        for e in fs::read_dir(path)? {
            remove_but(&e?.path(), kept, freed)?;
        }
        return match fs::remove_dir(path) {
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
            r => r,
        };
    }
    if !kept(path) {
        fs::remove_file(path)?;
        *freed += m.len();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(c: char) -> String {
        format!("sha256:{}", c.to_string().repeat(64))
    }

    const O: &str = "ghcr.io/o/";
    const MINE: Platform = Platform { arch: "amd64", variant: None };

    fn held(name: &str, digest: &str) -> Held {
        let index = format!(
            r#"{{"schemaVersion":2,"manifests":[{{"mediaType":"{}","digest":"{digest}","size":1}}]}}"#,
            oci::MANIFEST
        );
        Held { name: name.into(), index }
    }

    /// One stored by the reference `image`, for `arch`.
    fn stored(name: &str, digest: &str, image: &str, arch: &str) -> Held {
        let mut h = held(name, digest);
        let named = format!(
            r#""size":1,"platform":{{"architecture":"{arch}","os":"linux"}},"annotations":{{"org.opencontainers.image.ref.name":"{image}"}}"#
        );
        h.index = h.index.replace(r#""size":1"#, &named);
        h
    }

    fn found(layouts: &[Held], image: &str) -> Option<(String, String)> {
        image_of(layouts, image, &MINE).map(|(l, d)| (l.name.clone(), d))
    }

    #[test]
    fn which_layout_is_an_images() {
        let bazzite = format!("{O}bazzite:stable");
        let is = |n: &str, c| Some((n.to_string(), d(c)));
        let old = stored("bazzite-old", &d('1'), &bazzite, "amd64");
        let new = stored("bazzite-new", &d('2'), &bazzite, "amd64");
        let mac = stored("bazzite-mac", &d('3'), &bazzite, "arm64");
        let bluefin = stored("bluefin", &d('b'), &format!("{O}bluefin:lts"), "amd64");
        let rt = held("runtime-eeeeeeeeeeee", &d('e'));
        let all = [mac.clone(), new.clone(), old.clone(), bluefin.clone(), rt.clone()];
        assert_eq!(found(&all, &bazzite), is("bazzite-new", '2'));
        assert_eq!(found(&all[2..], &bazzite), is("bazzite-old", '1'));
        assert_eq!(found(&all, &format!("{O}bluefin:lts")), is("bluefin", 'b'));
        assert_eq!(found(&all, &format!("{O}bazzite")), None);
        // By a digest: the layout that holds it, whatever its name.
        assert_eq!(found(&all, &format!("{O}bazzite@{}", d('1'))), is("bazzite-old", '1'));
        assert_eq!(found(&[held("mine", &d('4'))], &format!("{O}any@{}", d('4'))), is("mine", '4'));
        // Another machine's only.
        assert_eq!(found(&[mac], &bazzite), None);
    }

    #[test]
    fn held_and_earlier_copies() {
        let bazzite = format!("{O}bazzite:stable");
        let old = stored("bazzite-old", &d('1'), &bazzite, "amd64");
        let older = stored("bazzite-older", &d('0'), &bazzite, "amd64");
        let new = stored("bazzite-new", &d('2'), &bazzite, "amd64");
        let mac = stored("bazzite-mac", &d('3'), &bazzite, "arm64");
        let skopeo = held("mine", &d('2'));
        let bluefin = stored("bluefin", &d('2'), &format!("{O}bluefin:lts"), "amd64");
        let two = [skopeo.clone(), new.clone()];
        assert_eq!(super::held(&two, &bazzite, &d('2'), &MINE), Some(("bazzite-new", false)));
        let two = [bluefin.clone(), skopeo.clone(), old.clone()];
        assert_eq!(super::held(&two, &bazzite, &d('2'), &MINE), Some(("mine", true)));
        // One stored as another image, or an artifact's, is not renamed.
        let others = [bluefin.clone(), held("kernel-222222222222", &d('2'))];
        assert_eq!(super::held(&others, &bazzite, &d('2'), &MINE), None);
        let all = [new, old, older, mac, skopeo, bluefin];
        assert_eq!(earlier(&all, &bazzite, &d('2'), &MINE), ["bazzite-old", "bazzite-older"]);
        assert_eq!(earlier(&all, &bazzite, &d('1'), &MINE), ["bazzite-new", "bazzite-older"]);
        assert!(earlier(&all, &format!("{O}bazzite:latest"), &d('2'), &MINE).is_empty());
        // One that holds more than the image is kept.
        let mut more = all[0].clone();
        more.index = more.index.replace("]}", &format!(r#",{{"mediaType":"x","digest":"{}","size":1}}]}}"#, d('9')));
        assert!(earlier(&[more], &bazzite, &d('1'), &MINE).is_empty());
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
    fn runtimes_not_used() {
        let e = "runtime-eeeeeeeeeeee";
        let layouts = [
            held("bazzite", &d('1')),
            held("my-runtime", &d('f')),
            held(e, &d('e')),
            held("runtime-f", &d('f')),
            held("runtime-ffffffffffff", &d('f')),
        ];
        assert_eq!(unused_runtimes(&layouts, &d('9')), [e, "runtime-ffffffffffff"]);
        assert_eq!(unused_runtimes(&layouts, &d('f')), [e]);
        // The first of this machine's.
        let store = |layouts: &[Held]| Store { top: "/t".into(), layouts: layouts.to_vec() };
        let at = |n: &str, c| Some((Path::new("/t").join(DIR).join(n), d(c)));
        assert_eq!(store(&layouts).runtime(), at(e, 'e'));
        assert_eq!(store(&layouts[3..]).runtime(), at("runtime-ffffffffffff", 'f'));
        assert_eq!(store(&layouts[..3]).runtime(), at(e, 'e'));
        assert_eq!(store(&layouts[..2]).runtime(), None);
    }

    /// A stand-in's store at a fresh directory.
    fn fresh(name: &str) -> PathBuf {
        let top = std::env::temp_dir().join(format!("psboot-registry-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        fs::create_dir_all(&top).unwrap();
        top
    }

    /// A download that fails leaves the earlier copy as it was, its files all there; the next one takes them.
    #[test]
    fn an_earlier_copy_outlives_a_failed_download() {
        use crate::standin;
        let mut files = standin::Files::new();
        let (_, rt) = standin::artifact(&mut files, "o/rt", b"runtime");
        let (one_m, one) = standin::artifact(&mut files, "o/img", b"image one");
        let (two_m, two) = standin::artifact(&mut files, "o/img", b"image two");
        let tag = "o/img/manifests/stable".to_string();
        let top = fresh("earlier");
        let store = || store(&top, FileSystem::Ext4, None, "reg.test/o/img:stable", &format!("reg.test/o/rt@{rt}"));
        files.insert(tag.clone(), one_m);
        standin::serve(files.clone());
        let (old, digest) = store().unwrap();
        assert_eq!(digest, one);
        let all = |dir: &Path| fs::read_dir(dir.join("blobs/sha256")).unwrap().count();
        let old_blobs = all(&old);

        let m = parsed(&old, &two_m).unwrap();
        let layer = format!("o/img/blobs/{}", m.layers[0].digest);
        files.insert(tag, two_m);
        let mut bad = files.clone();
        bad.insert(layer.clone(), b"image TWO".to_vec());
        standin::serve(bad);
        assert!(store().unwrap_err().contains("digest"));
        assert!(check(&old, &one).is_ok() && all(&old) == old_blobs);
        let new = top.join(DIR).join(format!("img-stable-{}", &two[7..19]));
        assert!(new.exists() && !new.join(INDEX_JSON).exists());

        standin::serve(files);
        assert_eq!(store().unwrap(), (new.clone(), two.clone()));
        assert!(!old.exists() && check(&new, &two).is_ok());
        assert_eq!(Store::open(&top).unwrap().image("reg.test/o/img:stable"), Some((new, two)));
        let e = super::store(&top, FileSystem::Ext4, None, "reg.test/o/img:stable", "reg.test/o/rt:latest");
        assert!(e.unwrap_err().contains("not named by its digest"));
        fs::remove_dir_all(&top).unwrap();
    }

    /// A download cut short whose tag names another image since: what it has of the new one is taken, and it goes.
    #[test]
    fn a_download_cut_short_goes_when_its_tag_moves() {
        use crate::standin;
        let mut files = standin::Files::new();
        let (_, rt) = standin::artifact(&mut files, "o/rt", b"runtime");
        let (one_m, one) = standin::artifact(&mut files, "o/img", b"image one");
        let (two_m, two) = standin::artifact(&mut files, "o/img", b"image two");
        let top = fresh("cut");
        let store = || store(&top, FileSystem::Ext4, None, "reg.test/o/img:stable", &format!("reg.test/o/rt@{rt}"));
        let layer = parsed(&top, &one_m).unwrap().layers[0].digest.clone();
        let mut bad = files.clone();
        bad.insert("o/img/manifests/stable".into(), one_m);
        bad.insert(format!("o/img/blobs/{layer}"), b"image ONE".to_vec());
        standin::serve(bad);
        assert!(store().unwrap_err().contains("digest"));
        let cut = top.join(DIR).join(format!("img-stable-{}", &one[7..19]));
        assert!(cut.join("blobs").exists() && !cut.join(INDEX_JSON).exists());
        // What there is of a blob is room for it.
        let part = unfinished(&cut.join(oci::blob_path(&layer).unwrap()));
        assert!(part.exists());
        fs::write(&part, vec![0; 1 << 20]).unwrap();
        let runtime = format!("reg.test/o/rt@{rt}");
        let again = super::store(&top, FileSystem::Ext4, Some(0), "reg.test/o/img:stable", &runtime);
        assert!(again.unwrap_err().contains("digest"));
        let kernel = top.join(DIR).join("kernel-0123456789ab/blobs");
        fs::create_dir_all(&kernel).unwrap();

        files.insert("o/img/manifests/stable".into(), two_m);
        standin::serve(files);
        // What the new one does not take goes first, also where that is still too little room, and is room for it.
        let (gives, big) = (cut.join(oci::blob_path(&oci::digest(b"{}")).unwrap()), cut.join("blobs/sha256/big"));
        assert!(gives.exists());
        let image = "reg.test/o/img:stable";
        fs::write(&big, vec![0; 100]).unwrap();
        let e = super::store(&top, FileSystem::Ext4, Some(0), image, &runtime).unwrap_err();
        assert!(e.contains("0 MiB free") && gives.exists() && !big.exists(), "{e}");
        fs::write(&big, vec![0; 1 << 20]).unwrap();
        let (new, digest) = super::store(&top, FileSystem::Ext4, Some(0), image, &runtime).unwrap();
        assert!(digest == two && check(&new, &two).is_ok());
        assert!(!cut.exists() && kernel.exists(), "another kind's is not this store's to remove");
        fs::remove_dir_all(&top).unwrap();
    }

    /// Stored again over a bad copy: its bad files are downloaded, and those alone; its other names stay.
    #[test]
    fn a_bad_copy_is_stored_again() {
        use crate::standin;
        let mut files = standin::Files::new();
        let (_, rt) = standin::artifact(&mut files, "o/rt", b"runtime");
        let (m, digest) = standin::artifact(&mut files, "o/img", b"image");
        files.insert("o/img/manifests/stable".into(), m.clone());
        files.insert("o/img/manifests/other".into(), m);
        standin::serve(files.clone());
        let top = fresh("again");
        let rt_named = format!("reg.test/o/rt@{rt}");
        let store = || store(&top, FileSystem::Ext4, None, "reg.test/o/img:stable", &rt_named);
        let artifact = |tag: &str| store_artifact(&top, FileSystem::Ext4, None, &format!("reg.test/o/img:{tag}"));
        let (image, _) = store().unwrap();
        let runtime = Store::open(&top).unwrap().holding(&rt).unwrap();
        let (kernel, _) = artifact("stable").unwrap();
        assert_eq!(artifact("other"), Ok((kernel.clone(), true)));
        let index = fs::read_to_string(kernel.join(INDEX_JSON)).unwrap();
        let blob = |dir: &Path, data: &[u8]| dir.join(oci::blob_path(&oci::digest(data)).unwrap());

        // The good files are not asked for.
        files.remove(&format!("o/img/blobs/{}", oci::digest(b"{}")));
        files.remove(&format!("o/rt/blobs/{}", oci::digest(b"{}")));
        standin::serve(files);
        fs::write(blob(&image, b"image"), b"imagE").unwrap();
        fs::write(blob(&runtime, b"runtime"), b"run").unwrap();
        fs::remove_file(blob(&kernel, b"image")).unwrap();
        assert_eq!(store(), Ok((image.clone(), digest.clone())));
        assert!(check(&image, &digest).is_ok() && check(&runtime, &rt).is_ok());
        assert_eq!(artifact("stable"), Ok((kernel.clone(), true)));
        assert!(check(&kernel, &digest).is_ok());
        assert_eq!(fs::read_to_string(kernel.join(INDEX_JSON)).unwrap(), index);
        assert_eq!(artifact("stable"), Ok((kernel, false)));
        fs::remove_dir_all(&top).unwrap();
    }

    /// An image named by an index is stored as this machine's manifest, which index.json says the platform of; the
    /// other machine's goes beside it. One without an index is refused before its layers when its config is another's.
    #[test]
    fn an_image_through_its_index() {
        use crate::standin;
        let arm64 = Platform { arch: "arm64", variant: None };
        let mut files = standin::Files::new();
        let (_, rt) = standin::artifact(&mut files, "o/rt", b"runtime");
        let (a, ad) = standin::artifact(&mut files, "o/img", b"amd64 image");
        let (b, bd) = standin::artifact(&mut files, "o/img", b"arm64 image");
        standin::index(&mut files, "o/img", "1", &[("amd64", &a, &ad), ("arm64", &b, &bd)]);
        let config = br#"{"architecture":"amd64","os":"linux"}"#;
        let (blob, plain) = (oci::digest(config), String::from_utf8(a).unwrap());
        let plain = plain.replace(&oci::digest(b"{}"), &blob).replace(r#""size":2}"#, r#""size":37}"#);
        files.insert(format!("o/img/blobs/{blob}"), config.to_vec());
        files.insert("o/img/manifests/plain".into(), plain.into_bytes());
        standin::serve(files);
        let top = fresh("image-index");
        let rt = format!("reg.test/o/rt@{rt}");
        let store = |image: &str, p: &Platform| store_for(&top, FileSystem::Ext4, None, image, &rt, p);
        let (one, got) = store("reg.test/o/img:1", &MINE).unwrap();
        assert_eq!(got, ad);
        let (two, got) = store("reg.test/o/img:1", &arm64).unwrap();
        assert!(got == bd && one != two && one.exists());
        let have = layouts(&top.join(DIR));
        let of = |p: &Platform| image_of(&have, "reg.test/o/img:1", p).map(|(_, d)| d);
        assert_eq!((of(&MINE), of(&arm64)), (Some(ad), Some(bd)));
        assert_eq!(layout::manifests(&fs::read_to_string(one.join(INDEX_JSON)).unwrap()).unwrap().len(), 1);

        let e = store("reg.test/o/img:plain", &arm64).unwrap_err();
        assert_eq!(e, "reg.test/o/img:plain: the image is for linux/amd64, this machine is linux/arm64");
        store("reg.test/o/img:plain", &MINE).unwrap();
        fs::remove_dir_all(&top).unwrap();
    }

    /// The runtime named by its index's digest, as an installer pins it: stored for one architecture, found and
    /// checked offline by the index's digest on a machine of that one only; stored again on the other, held for both.
    /// One named by its manifest's digest is stored and found as before. A tampered index or manifest is refused.
    #[test]
    fn a_runtime_through_its_index() {
        use crate::standin;
        let (amd64, arm64) = (MINE, Platform { arch: "arm64", variant: None });
        let mut files = standin::Files::new();
        let (a, ad) = standin::artifact(&mut files, "o/rt", b"amd64 runtime");
        let (b, bd) = standin::artifact(&mut files, "o/rt", b"arm64 runtime");
        let index = standin::index(&mut files, "o/rt", "latest", &[("amd64", &a, &ad), ("arm64", &b, &bd)]);
        let (image, _) = standin::artifact(&mut files, "o/img", b"image");
        files.insert("o/img/manifests/stable".into(), image);
        standin::serve(files);
        let top = fresh("index");
        let at = |top: &Path, rt: &str, p: &Platform| {
            store_for(top, FileSystem::Ext4, None, "reg.test/o/img:stable", &format!("reg.test/o/rt@{rt}"), p)
        };
        let store = |rt: &str, p: &Platform| at(&top, rt, p).unwrap();
        let rt = top.join(DIR).join(format!("runtime-{}", &index[7..19]));
        let layer = |dir: &Path, p: &Platform| {
            fs::read(first_layer(dir, &check_for(dir, &index, p)?)?).map_err(|e| e.to_string())
        };

        store(&index, &amd64);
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
        let s = Store::open(&top).unwrap();
        assert_eq!(s.holding(&index).is_some(), oci::ARCH == "amd64");
        assert_eq!(s.runtime(), (oci::ARCH == "amd64").then(|| (rt.clone(), index.clone())));

        // Stored again on an arm64 machine: the same layout, now for both.
        store(&index, &arm64);
        assert!(held(&rt).holds_for(&index, &amd64) && held(&rt).holds_for(&index, &arm64));
        assert_eq!(layer(&rt, &arm64).unwrap(), b"arm64 runtime");
        assert_eq!(layer(&rt, &amd64).unwrap(), b"amd64 runtime");
        assert_eq!(layout::manifests(&held(&rt).index).unwrap().len(), 3);
        assert!(Store::open(&top).unwrap().holding(&index).is_some());
        // Again: there already.
        store(&index, &arm64);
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

        // Named by one of the manifests: that layout holds it already. In a store without it, it is stored as
        // before, for any machine.
        store(&ad, &arm64);
        assert!(rt.exists() && layouts(&top.join(DIR)).len() == 2);
        let top2 = top.join("2");
        fs::create_dir_all(&top2).unwrap();
        at(&top2, &ad, &arm64).unwrap();
        let old = top2.join(DIR).join(format!("runtime-{}", &ad[7..19]));
        let index_json = fs::read_to_string(old.join(INDEX_JSON)).unwrap();
        assert!(layout::holds_for(&index_json, &ad, &arm64) == Ok(true) && !index_json.contains("platform"));
        let m = check_for(&old, &ad, &arm64).unwrap();
        assert_eq!(fs::read(first_layer(&old, &m).unwrap()).unwrap(), b"amd64 runtime");
        fs::remove_dir_all(&top).unwrap();
    }

    /// An artifact by its tag: a layout of its own named by its digest, which gives the files and digests the
    /// registry gives; left as it is while the tag names it; a newer one takes what it shares from it, which goes,
    /// and the other layouts stay.
    #[test]
    fn an_artifact() {
        use crate::standin;
        const B: &str = "reg.test/o/platform:latest";
        let old: [(&str, &[u8]); 4] =
            [("vmlinuz", b"k1"), ("modules.img", b"modules"), ("native", b"CONFIG_X"), ("x", b"x")];
        let mut served = standin::Files::new();
        let d1 = standin::titled(&mut served, "o/platform", "latest", &old);
        standin::serve(served.clone());
        let top = std::env::temp_dir().join(format!("psboot-registry-artifact-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let images = top.join(DIR);
        fs::create_dir_all(images.join("runtime-eeeeeeeeeeee")).unwrap();
        fs::write(images.join("runtime-eeeeeeeeeeee/oci-layout"), LAYOUT_VERSION).unwrap();
        fs::write(images.join("runtime-eeeeeeeeeeee/index.json"), held("", &d('e')).index).unwrap();

        let (dir, new) = store_artifact(&top, FileSystem::Fat, None, B).unwrap();
        assert_eq!((dir.clone(), new), (images.join(format!("kernel-{}", &d1[7..19])), true));
        let s = Store::open(&top).unwrap();
        assert_eq!(s.artifact(B), Some((dir.clone(), d1.clone())));
        assert_eq!(s.artifact(&format!("reg.test/o/platform@{d1}")), Some((dir.clone(), d1.clone())));
        assert_eq!(s.artifact("reg.test/o/other:latest"), None);
        assert!(s.image(B).is_none() && s.holding(&d1).is_some());
        check(&dir, &d1).unwrap();
        let names = ["vmlinuz", "modules.img", "native"];
        assert_eq!(files(&dir, &d1, &names).unwrap(), crate::files(B, &names).unwrap());
        assert_eq!(titles(&dir, &d1).unwrap(), crate::titles(B).unwrap());
        assert_eq!(store_artifact(&top, FileSystem::Fat, None, B).unwrap(), (dir.clone(), false));

        // A newer one under the tag: its own layout, the kernel moved from the earlier one, which goes.
        let newer: [(&str, &[u8]); 3] = [("vmlinuz", b"k1"), ("modules.img", b"modules 2"), ("native", b"CONFIG_X")];
        let d2 = standin::titled(&mut served, "o/platform", "latest", &newer);
        standin::serve(served.clone());
        let (dir2, _) = store_artifact(&top, FileSystem::Fat, None, B).unwrap();
        assert!(dir2 != dir && !dir.exists());
        let names: Vec<String> = layouts(&images).into_iter().map(|l| l.name).collect();
        assert_eq!(names, [format!("kernel-{}", &d2[7..19]), "runtime-eeeeeeeeeeee".into()]);
        assert_eq!(files(&dir2, &d2, &["modules.img"]).unwrap(), [("modules.img".to_string(), b"modules 2".to_vec())]);

        // By a second reference: named by both, nothing stored twice, and each leaves it for the other.
        const S: &str = "reg.test/o/platform:stable";
        assert_eq!(standin::titled(&mut served, "o/platform", "stable", &newer), d2);
        standin::serve(served.clone());
        assert_eq!(store_artifact(&top, FileSystem::Fat, None, S).unwrap(), (dir2.clone(), true));
        let artifact = |image: &str| Store::open(&top).unwrap().artifact(image);
        for image in [B, S] {
            assert_eq!(artifact(image), Some((dir2.clone(), d2.clone())), "{image}");
            assert_eq!(store_artifact(&top, FileSystem::Fat, None, image).unwrap(), (dir2.clone(), false));
        }
        let d3 = standin::titled(&mut served, "o/platform", "latest", &old);
        standin::serve(served);
        let (dir3, _) = store_artifact(&top, FileSystem::Fat, None, B).unwrap();
        assert_eq!((artifact(B), artifact(S)), (Some((dir3, d3)), Some((dir2.clone(), d2.clone()))));
        check(&dir2, &d2).unwrap();

        // A blob that is not what its digest says is refused.
        let kernel = dir2.join(oci::blob_path(&oci::digest(b"k1")).unwrap());
        fs::write(&kernel, b"k2").unwrap();
        assert!(files(&dir2, &d2, &["vmlinuz"]).unwrap_err().contains(&kernel.display().to_string()));
        fs::remove_dir_all(&top).unwrap();
    }
}
