//! The themes' files, in /usr/share/psboot.
use psboot_rt::SHARE;
use std::borrow::Cow;
use std::fs::{self, FileType};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// What a path is, a link itself.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    File,
    Dir,
    Link,
    Other,
}

fn of(t: FileType) -> Kind {
    match () {
        () if t.is_symlink() => Kind::Link,
        () if t.is_dir() => Kind::Dir,
        () if t.is_file() => Kind::File,
        () => Kind::Other,
    }
}

/// The directory of the themes', the icons' or the like.
pub(crate) fn share(what: &str) -> PathBuf {
    Path::new("/").join(SHARE).join(what)
}

pub(crate) fn kind(p: &Path) -> io::Result<Kind> {
    fs::symlink_metadata(p).map(|m| of(m.file_type()))
}

/// Through links.
pub(crate) fn is_file(p: &Path) -> bool {
    p.is_file()
}

/// What is in `dir` and not hidden, by name; nothing where there is no such directory.
pub(crate) fn list(dir: &Path) -> Vec<(String, Kind)> {
    let entry = |e: fs::DirEntry| Some((e.file_name().into_string().ok()?, of(e.file_type().ok()?)));
    let mut all: Vec<_> = psboot_rt::listed(dir).into_iter().flatten().filter_map(entry).collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

/// A regular file of at most `cap` bytes, not reached through a link.
pub(crate) fn read(p: &Path, cap: u64) -> io::Result<Vec<u8>> {
    psboot_rt::read_file(p, cap)
}

/// The first `max` bytes of such a file of any size, and its size.
pub(crate) fn head(p: &Path, max: u64) -> io::Result<(Vec<u8>, u64)> {
    let f = psboot_rt::open_own(p)?;
    let len = f.metadata()?.len();
    let mut b = vec![];
    f.take(max).read_to_end(&mut b)?;
    Ok((b, len))
}

/// `p` with its links followed, when that is below `top`.
pub(crate) fn real(p: &Path, top: &Path) -> Option<PathBuf> {
    let to = p.canonicalize().ok()?;
    to.starts_with(top.canonicalize().ok()?).then_some(to)
}

/// A theme's name of a file as a path here.
pub(crate) fn native(name: &str) -> Cow<'_, str> {
    name.into()
}

pub(crate) fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.into())
}
