//! `live-store`: an image of the tests' registry (PSBOOT_REGISTRY) stored as psboot-install's `store --live` stores
//! one, into a directory that then becomes a drive's FAT file system.
use psboot_images::store::FileSystem;
use std::path::Path;

/// What each squashfs file keeps for its tables when it is split small: a test image's take some KiB.
const RESERVE: u64 = 1 << 20;

/// `image` (`<registry>/<name>:<tag>`) into the store at `top`, with live files; split into squashfs files of at most
/// `split` bytes, when given. `runtime` is the digest of the image's index: the image itself for the installer's
/// runtime, which the store keeps a second time, the index's manifest for this machine with it.
pub fn store(top: &str, image: &str, runtime: &str, split: Option<&str>) -> crate::Result {
    let (repo, _) = image.rsplit_once(':').ok_or_else(|| format!("{image}: no tag"))?;
    let (fs, runtime) = (FileSystem::Fat, format!("{repo}@{runtime}"));
    let (layout, digest) = psboot_registry::store::store(Path::new(top), fs, None, image, &runtime)?;
    match split {
        None => psboot_install::make_live(&layout, image, &digest, fs, None),
        Some(s) => {
            let most: u64 = s.parse().map_err(|_| format!("{s}: not a number of bytes"))?;
            psboot_install::make_live_split(&layout, image, &digest, None, (most, RESERVE))
        }
    }
}
