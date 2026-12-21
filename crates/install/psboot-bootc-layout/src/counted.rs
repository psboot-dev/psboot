//! The names a counted entry's file gets, as systemd-bless-boot gives them: without the counter once its boot is
//! good, with no tries left once it is bad; for the count module and psbootctl's `bless`.
use psboot_formats::bls::counter;
use std::path::{Path, PathBuf};

/// The name a counted entry's file gets once its boot is good: without the counter.
pub fn good(file: &Path) -> Option<PathBuf> {
    let (plain, tries) = counter(file.file_name()?.to_str()?);
    tries.map(|_| file.with_file_name(plain))
}

/// The name it gets when it is bad: no tries left, the ones done kept.
pub fn bad(file: &Path) -> Option<PathBuf> {
    let (plain, (_, done)) = match counter(file.file_name()?.to_str()?) {
        (p, Some(t)) => (p, t),
        _ => return None,
    };
    let (base, ext) = plain.rsplit_once('.')?;
    let to = if done > 0 { format!("{base}+0-{done}.{ext}") } else { format!("{base}+0.{ext}") };
    Some(file.with_file_name(to))
}
