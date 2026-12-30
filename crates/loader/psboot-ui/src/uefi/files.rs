//! The themes' files, in \psboot on the partition the program was started from: through the firmware's own protocol, as
//! std's paths need one to read them that not every firmware has. There are no links.
use super::protocol;
use std::borrow::Cow;
use std::io;
use std::mem::offset_of;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use uefi_raw::protocol::file_system::{FileAttribute, FileInfo, FileMode, FileProtocolV1, SimpleFileSystemProtocol};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::{Char16, Status};

#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub(crate) enum Kind {
    File,
    Dir,
    Link,
    Other,
}

struct File(*mut FileProtocolV1);

impl Drop for File {
    fn drop(&mut self) {
        let _ = unsafe { ((*self.0).close)(self.0) };
    }
}

/// An EFI_FILE_INFO: its name is 255 characters at most.
type Info = [u64; (offset_of!(FileInfo, file_name) + 512).div_ceil(8)];
const NO_INFO: Info = [0; size_of::<Info>() / 8];

fn ok(s: Status) -> io::Result<()> {
    match s {
        Status::SUCCESS => Ok(()),
        Status::NOT_FOUND => Err(io::ErrorKind::NotFound.into()),
        s => Err(io::Error::other(format!("{s:?}"))),
    }
}

/// The path as the firmware takes it. A `..` leads nowhere.
fn path(p: &Path) -> io::Result<Vec<Char16>> {
    let p = p.to_str().ok_or(io::ErrorKind::InvalidInput)?.replace('/', "\\");
    if p.split('\\').any(|c| c == "..") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(p.encode_utf16().chain([0]).collect())
}

impl File {
    fn top() -> Option<File> {
        let image = std::os::uefi::env::image_handle().as_ptr();
        let li = protocol::<LoadedImageProtocol>(image, &LoadedImageProtocol::GUID)?;
        let fs = protocol::<SimpleFileSystemProtocol>(unsafe { (*li).device_handle }, &SimpleFileSystemProtocol::GUID)?;
        let mut f = null_mut();
        ok(unsafe { ((*fs).open_volume)(fs, &mut f) }).ok()?;
        Some(File(f))
    }

    fn open(p: &Path) -> io::Result<File> {
        let (top, p, mut f) = (File::top().ok_or(io::ErrorKind::NotFound)?, path(p)?, null_mut());
        ok(unsafe { ((*top.0).open)(top.0, &mut f, p.as_ptr(), FileMode::READ, FileAttribute::empty()) })?;
        Ok(File(f))
    }

    fn info(&self) -> io::Result<(u64, Kind)> {
        let (mut b, mut n): (Info, _) = (NO_INFO, size_of::<Info>());
        ok(unsafe { ((*self.0).get_info)(self.0, &FileInfo::ID, &mut n, b.as_mut_ptr().cast()) })?;
        Ok(told(&b))
    }

    /// Up to `b`'s size.
    fn read(&self, b: &mut [u8]) -> io::Result<usize> {
        let mut got = 0;
        while got < b.len() {
            // Some firmware fails at more, and at every read after.
            let mut n = (b.len() - got).min(1 << 20);
            ok(unsafe { ((*self.0).read)(self.0, &mut n, b[got..].as_mut_ptr().cast()) })?;
            if n == 0 {
                break;
            }
            got += n;
        }
        Ok(got)
    }
}

fn told(b: &Info) -> (u64, Kind) {
    let i = b.as_ptr().cast::<FileInfo>();
    let (len, attribute) = unsafe { ((*i).file_size, (*i).attribute) };
    (len, if attribute.contains(FileAttribute::DIRECTORY) { Kind::Dir } else { Kind::File })
}

pub(crate) fn share(what: &str) -> PathBuf {
    Path::new("\\psboot").join(what)
}

pub(crate) fn kind(p: &Path) -> io::Result<Kind> {
    Ok(File::open(p)?.info()?.1)
}

pub(crate) fn is_file(p: &Path) -> bool {
    kind(p).is_ok_and(|k| k == Kind::File)
}

pub(crate) fn list(dir: &Path) -> Vec<(String, Kind)> {
    let Ok(d) = File::open(dir) else { return vec![] };
    let mut all = vec![];
    if !d.info().is_ok_and(|i| i.1 == Kind::Dir) {
        return all;
    }
    loop {
        // One entry a read.
        let (mut b, mut n): (Info, _) = (NO_INFO, size_of::<Info>());
        if unsafe { ((*d.0).read)(d.0, &mut n, b.as_mut_ptr().cast()) } != Status::SUCCESS || n == 0 {
            break;
        }
        let name = unsafe { b.as_ptr().cast::<u8>().add(offset_of!(FileInfo, file_name)).cast::<u16>() };
        let name = (0..255).map(|i| unsafe { name.add(i).read() }).take_while(|&c| c != 0).collect::<Vec<_>>();
        if let Ok(name) = String::from_utf16(&name)
            && !name.starts_with('.')
        {
            all.push((name, told(&b).1));
        }
    }
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

pub(crate) fn read(p: &Path, cap: u64) -> io::Result<Vec<u8>> {
    match head(p, cap)? {
        (_, len) if len > cap => Err(io::Error::other(format!("more than {cap} bytes"))),
        (b, _) => Ok(b),
    }
}

pub(crate) fn head(p: &Path, max: u64) -> io::Result<(Vec<u8>, u64)> {
    let f = File::open(p)?;
    let (len, kind) = f.info()?;
    if kind != Kind::File {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut b = vec![0; len.min(max) as usize];
    let n = f.read(&mut b)?;
    b.truncate(n);
    Ok((b, len))
}

pub(crate) fn real(_: &Path, _: &Path) -> Option<PathBuf> {
    None
}

pub(crate) fn native(name: &str) -> Cow<'_, str> {
    if name.contains('/') { name.replace('/', "\\").into() } else { name.into() }
}

pub(crate) fn absolute(p: &Path) -> PathBuf {
    p.into()
}
