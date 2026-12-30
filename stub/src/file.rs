//! Files of a partition the firmware can read, closed when dropped.
use crate::addon::{self, All, ascii};
use crate::text::Path;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::ffi::c_void;
use core::ptr::null_mut;
use psboot_formats::io;
use psboot_formats::uki::Source;
use uefi_raw::protocol::file_system::{FileAttribute, FileInfo, FileMode, FileProtocolV1};
use uefi_raw::table::boot::BootServices;
use uefi_raw::{Handle, Status};

/// Where EFI_FILE_INFO's name starts.
pub const NAME: usize = core::mem::offset_of!(FileInfo, file_name);

pub struct File(*mut FileProtocolV1);

impl Drop for File {
    fn drop(&mut self) {
        let _ = unsafe { ((*self.0).close)(self.0) };
    }
}

/// `path` as the firmware takes it, a `/` a `\`; None for one that does not fit or has a `..`.
pub fn path(path: &str) -> Option<Path> {
    let mut p = Path::new();
    p.extend(path.encode_utf16().map(|c| if c == b'/' as u16 { b'\\' as u16 } else { c }));
    (p.whole() && !path.split(['/', '\\']).any(|part| part == "..")).then_some(p)
}

impl File {
    /// The root directory of the file system on `device`.
    pub unsafe fn root(bs: &BootServices, device: Handle) -> Option<File> {
        unsafe { addon::root_of(bs, device) }.map(File)
    }

    pub fn raw(&self) -> *mut FileProtocolV1 {
        self.0
    }

    fn open_as(&self, path: &Path, mode: FileMode) -> Result<File, Status> {
        let mut f = null_mut();
        match unsafe { ((*self.0).open)(self.0, &mut f, path.get().as_ptr(), mode, FileAttribute::empty()) } {
            Status::SUCCESS => Ok(File(f)),
            s => Err(s),
        }
    }

    /// The file or directory at `path` below this directory.
    pub fn open(&self, path: &Path) -> Option<File> {
        self.open_as(path, FileMode::READ).ok()
    }

    /// [`File::open`] of a path as text.
    pub fn open_at(&self, path: &str) -> Option<File> {
        self.open(&self::path(path)?)
    }

    /// [`File::open`]: None when it is not there, an error when it does not open.
    pub fn find(&self, path: &Path) -> Result<Option<File>, Status> {
        match self.open_as(path, FileMode::READ) {
            Err(Status::NOT_FOUND) => Ok(None),
            r => r.map(Some),
        }
    }

    pub fn open_to_write(&self, path: &Path) -> Option<File> {
        self.open_as(path, FileMode::READ | FileMode::WRITE).ok()
    }

    /// Whether `path` is there.
    pub fn has(&self, path: &str) -> bool {
        self.open_at(path).is_some()
    }

    /// Its size and attributes.
    pub fn info(&self) -> Option<(u64, FileAttribute)> {
        self.named().map(|(_, len, a)| (len, a))
    }

    /// Its name, as the directory has it, its size and its attributes.
    pub fn named(&self) -> Option<(String, u64, FileAttribute)> {
        // The name is 255 characters at most.
        let mut b = [0u64; (NAME + 512).div_ceil(8)];
        let mut len = size_of_val(&b);
        let s = unsafe { ((*self.0).get_info)(self.0, &FileInfo::ID, &mut len, b.as_mut_ptr().cast()) };
        let i = unsafe { &*b.as_ptr().cast::<FileInfo>() };
        let name = unsafe { core::slice::from_raw_parts(b.as_ptr().cast::<u8>().add(NAME).cast::<u16>(), 256) };
        let name = name.iter().copied().take_while(|&c| c != 0);
        let name = || char::decode_utf16(name).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        (s == Status::SUCCESS).then(|| (name(), i.file_size, i.attribute))
    }

    /// The whole of it, unless it is more than `max` bytes.
    pub fn read(&mut self, max: u64) -> Option<Vec<u8>> {
        let len = self.info()?.0;
        let mut b = vec![0; usize::try_from(len).ok().filter(|_| len <= max)?];
        self.read_at(0, &mut b).ok()?;
        Some(b)
    }

    /// Its text, of `max` bytes at most.
    pub fn text(&mut self, max: u64) -> Option<String> {
        String::from_utf8(self.read(max)?).ok()
    }

    /// `b` in place of its first bytes, on the disk when this returns.
    pub fn write(&mut self, b: &[u8]) -> bool {
        let mut n = b.len();
        unsafe {
            ((*self.0).set_position)(self.0, 0) == Status::SUCCESS
                && ((*self.0).write)(self.0, &mut n, b.as_ptr().cast()) == Status::SUCCESS
                && n == b.len()
                && ((*self.0).flush)(self.0) == Status::SUCCESS
        }
    }

    /// Gives it the name `to` in its directory, on the disk when this returns.
    pub fn rename(&mut self, to: &str) -> bool {
        let name: Vec<u16> = to.encode_utf16().chain([0]).collect();
        let len = NAME + 2 * name.len();
        let mut b = vec![0u64; (NAME + 512).max(len).div_ceil(8)];
        let mut had = size_of_val(&b[..]);
        unsafe {
            let p = b.as_mut_ptr().cast::<u8>();
            if ((*self.0).get_info)(self.0, &FileInfo::ID, &mut had, p.cast()) != Status::SUCCESS {
                return false;
            }
            (*p.cast::<FileInfo>()).size = len as u64;
            p.add(NAME).cast::<u16>().copy_from_nonoverlapping(name.as_ptr(), name.len());
            ((*self.0).set_info)(self.0, &FileInfo::ID, len, p.cast::<c_void>()) == Status::SUCCESS
                && ((*self.0).flush)(self.0) == Status::SUCCESS
        }
    }
}

impl Source for File {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        let short = || io::Error::new(io::ErrorKind::InvalidData, format!("the file ends before {at}"));
        let unread = |s: Status| io::Error::new(io::ErrorKind::Other, format!("does not read at {at}: {s:?}"));
        // A read from past the end is a device error too (UEFI 2.10, 13.5).
        if self.info().is_some_and(|(len, _)| at > len) {
            return Err(short());
        }
        crate::efi::ok(unsafe { ((*self.0).set_position)(self.0, at) }).map_err(unread)?;
        if unsafe { crate::efi::fill(self.0, buf) }.map_err(unread)? < buf.len() {
            return Err(short());
        }
        Ok(())
    }
}

/// The names of the files in `dir` of `root` that `keep` takes (its name, and whether it is a directory), hidden
/// ones aside, in name order; none where there is no `dir`. None: not all of them, or a name that is no text.
pub fn names(bs: &BootServices, root: &File, dir: &str, keep: impl Fn(&str, bool) -> bool) -> Option<Vec<String>> {
    let (names, all) = found(bs, root, dir, addon::MAX, keep);
    all.then_some(names)
}

/// Those of [`names`] that there are, `max` at most, and whether these are all.
pub fn found(
    bs: &BootServices,
    root: &File,
    dir: &str,
    max: usize,
    keep: impl Fn(&str, bool) -> bool,
) -> (Vec<String>, bool) {
    let mut p = Path::new();
    p.extend(ascii(dir));
    let text = |n: &[u16]| String::from_utf16(n);
    let keep = |n: &[u16], is_dir: bool| text(n).map_or(true, |n| keep(&n, is_dir));
    let (paths, all) = unsafe { addon::list(bs, root.raw(), &p, max, keep) };
    let names: Vec<String> = paths.iter().filter_map(|f| text(&f.chars()[dir.len() + 1..]).ok()).collect();
    let all = all == All::Taken && names.len() == paths.len();
    (names, all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_as_the_firmware_takes_them() {
        let p = |s: &str| path(s).map(|p| String::from_utf16_lossy(p.chars()));
        assert_eq!(p("/ostree/a/vmlinuz").as_deref(), Some("\\ostree\\a\\vmlinuz"));
        assert_eq!([p("/a/../b"), p("..\\b"), p(&"a".repeat(300))], [None, None, None]);
        assert!(p("/a..b/..c").is_some());
    }
}
