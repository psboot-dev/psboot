//! systemd-stub's *.addon.efi from \loader\addons\, then <this UKI>.extra.d\, in name order; LoadImage checks
//! them. One with a .linux, or a .uname other than the chosen profile's, is left out.
use crate::devpath;
use crate::efi::{self, PAGE, Pages, pages};
use crate::file::NAME;
use crate::pe::{loaded, section};
use crate::text::{Path, Ucs2};
use core::ffi::c_void;
use core::ptr::null_mut;
use uefi_raw::protocol::device_path::{DevicePathProtocol, DeviceSubType, DeviceType};
use uefi_raw::protocol::file_system::{FileAttribute, FileInfo, FileMode, FileProtocolV1, SimpleFileSystemProtocol};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Handle, Status};

pub const MAX: usize = 32;

#[derive(Clone, Copy)]
pub struct Addon {
    /// Its file's name, with its NUL.
    pub name: &'static [u16],
    /// As loaded.
    pub image: &'static [u8],
    /// Its DeviceTree, once it was installed.
    pub tree: Option<&'static [u8]>,
}

/// The addons, in order.
pub struct Addons {
    a: [Addon; MAX],
    n: usize,
}

impl core::ops::Deref for Addons {
    type Target = [Addon];

    fn deref(&self) -> &[Addon] {
        &self.a[..self.n]
    }
}

impl core::ops::DerefMut for Addons {
    fn deref_mut(&mut self) -> &mut [Addon] {
        &mut self.a[..self.n]
    }
}

pub fn ascii(s: &str) -> impl Iterator<Item = u16> + '_ {
    s.bytes().map(u16::from)
}

/// The file path nodes of `dp`, joined.
pub unsafe fn file_path(dp: *const DevicePathProtocol, p: &mut Path) -> bool {
    let Some(path) = (unsafe { devpath::of(dp) }) else { return false };
    for n in devpath::nodes(path).filter(|n| n.is(DeviceType::MEDIA, DeviceSubType::MEDIA_FILE_PATH)) {
        let s = n.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0);
        let lead = s.clone().next() == Some(b'\\' as u16);
        if p.chars().last() != Some(&(b'\\' as u16)) && !lead {
            p.push(b'\\' as u16);
        }
        if !p.extend(s).whole() {
            return false;
        }
    }
    !p.chars().is_empty()
}

/// The root directory of the file system the image `li` came from.
pub unsafe fn root(bs: &BootServices, li: &LoadedImageProtocol) -> Option<*mut FileProtocolV1> {
    if li.device_handle.is_null() { None } else { unsafe { root_of(bs, li.device_handle) } }
}

/// The root directory of the file system on `device`.
pub unsafe fn root_of(bs: &BootServices, device: Handle) -> Option<*mut FileProtocolV1> {
    unsafe {
        let fs = efi::protocol::<SimpleFileSystemProtocol>(bs, device, &SimpleFileSystemProtocol::GUID)?;
        let mut root = null_mut();
        (((*fs).open_volume)(fs, &mut root) == Status::SUCCESS).then_some(root)
    }
}

/// `uname`: the chosen profile's .uname.
pub unsafe fn load(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    sb: bool,
    uname: Option<&[u8]>,
) -> Addons {
    let mut a = Addons { a: [Addon { name: &[], image: &[], tree: None }; MAX], n: 0 };
    unsafe {
        let Some(root) = root(bs, li) else { return a };
        let mut dir = Path::new();
        dir.extend(ascii("\\loader\\addons"));
        from(st, bs, image, li.device_handle, root, &dir, sb, uname, &mut a);
        let mut dir = Path::new();
        if file_path(li.file_path, &mut dir) && dir.extend(ascii(".extra.d")).whole() {
            from(st, bs, image, li.device_handle, root, &dir, sb, uname, &mut a);
        }
        let _ = ((*root).close)(root);
    }
    a
}

/// Whether `name` ends in `end`, letters in any case.
pub fn ends(name: &[u16], end: &[u8]) -> bool {
    name.len() > end.len()
        && name[name.len() - end.len()..].iter().zip(end).all(|(&c, &e)| c < 128 && (c as u8).to_ascii_lowercase() == e)
}

/// Whether [`list`] has all there are.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum All {
    Taken,
    /// More than MAX.
    LeftOut,
    /// The directory is there and does not read whole, or a path is too long.
    Unread,
}

/// The paths of the files in `dir` that `keep` takes (the name, and whether it is a directory), hidden ones aside, the
/// first MAX of them in name order; none where there is no `dir`.
pub unsafe fn list(
    bs: &BootServices,
    root: *mut FileProtocolV1,
    dir: &Path,
    keep: impl Fn(&[u16], bool) -> bool,
) -> (&'static mut [Path], All) {
    unsafe {
        let mut d = null_mut();
        match ((*root).open)(root, &mut d, dir.get().as_ptr(), FileMode::READ, FileAttribute::empty()) {
            Status::SUCCESS => {}
            Status::NOT_FOUND => return (&mut [], All::Taken),
            _ => return (&mut [], All::Unread),
        }
        let (Ok(names), Ok(info)) = (pages(bs, MAX * size_of::<Path>()), pages(bs, PAGE)) else {
            let _ = ((*d).close)(d);
            return (&mut [], All::Unread);
        };
        let names = names as *mut Path;
        let (mut n, mut all) = (0, All::Taken);
        loop {
            let mut size = PAGE;
            let read = ((*d).read)(d, &mut size, info as *mut c_void) == Status::SUCCESS;
            if !read || size <= NAME {
                if !read || size != 0 {
                    all = All::Unread;
                }
                break;
            }
            let name = core::slice::from_raw_parts(info.add(NAME) as *const u16, (size - NAME) / 2);
            let name = &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())];
            let is_dir = (*(info as *const FileInfo)).attribute.contains(FileAttribute::DIRECTORY);
            let mut p = Path::new();
            // Hidden: `.`, `..` and what macOS leaves on a FAT, a `._<name>` beside each file it writes.
            if name.first() == Some(&(b'.' as u16)) || !keep(name, is_dir) {
                continue;
            }
            if !p.extend(dir.chars().iter().copied().chain(ascii("\\")).chain(name.iter().copied())).whole() {
                all = All::Unread;
            } else if n < MAX {
                names.add(n).write(p);
                n += 1;
            } else {
                smallest(core::slice::from_raw_parts_mut(names, n), p);
                if all == All::Taken {
                    all = All::LeftOut;
                }
            }
        }
        let _ = ((*d).close)(d);
        let names = core::slice::from_raw_parts_mut(names, n);
        names.sort_unstable_by(|x, y| x.chars().cmp(y.chars()));
        (names, all)
    }
}

/// `p` in place of the largest of `names` when it is smaller.
fn smallest(names: &mut [Path], p: Path) {
    if let Some(max) = names.iter_mut().max_by(|x, y| x.chars().cmp(y.chars()))
        && p.chars() < max.chars()
    {
        *max = p;
    }
}

/// Says that files of `dir` were left out.
pub fn left_out(st: &SystemTable, dir: &Path) {
    let mut t = Ucs2::<320>::new();
    t.ascii(b"psboot-stub: ").extend(dir.chars().iter().copied());
    t.ascii(b": files left out; at most ").num(MAX as u64, 1).ascii(b" are taken, the first by name\r\n");
    efi::print(st, t.get());
}

#[allow(clippy::too_many_arguments)]
unsafe fn from(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    dev: Handle,
    root: *mut FileProtocolV1,
    dir: &Path,
    sb: bool,
    uname: Option<&[u8]>,
    a: &mut Addons,
) {
    unsafe {
        let (names, all) = list(bs, root, dir, |n, dir| !dir && ends(n, b".addon.efi"));
        let mut left = all == All::LeftOut;
        for p in names.iter() {
            if a.n == MAX {
                left = true;
                break;
            }
            if let Some(b) = one(bs, image, dev, root, p, sb).and_then(|h| loaded_of(bs, h))
                && section(b, b".linux").is_none()
                && (uname.is_none() || section(b, b".uname").is_none_or(|u| Some(u) == uname))
            {
                a.a[a.n] = Addon { name: &p.get()[dir.chars().len() + 1..], image: b, tree: None };
                a.n += 1;
            }
        }
        if left {
            left_out(st, dir);
        }
    }
}

/// The image `h` as loaded; none (and unloaded) when it has none.
pub unsafe fn loaded_of(bs: &BootServices, h: Handle) -> Option<&'static [u8]> {
    unsafe {
        let mut li: *mut c_void = null_mut();
        if (bs.handle_protocol)(h, &LoadedImageProtocol::GUID, &mut li) != Status::SUCCESS {
            let _ = (bs.unload_image)(h);
            return None;
        }
        Some(loaded(&*(li as *const LoadedImageProtocol)))
    }
}

/// The file at `p`, whole.
pub unsafe fn read<'a>(bs: &'a BootServices, root: *mut FileProtocolV1, p: &Path) -> Option<Pages<'a>> {
    unsafe {
        let mut f = null_mut();
        if ((*root).open)(root, &mut f, p.get().as_ptr(), FileMode::READ, FileAttribute::empty()) != Status::SUCCESS {
            return None;
        }
        let mut len = 0u64;
        let data = (|| {
            if ((*f).set_position)(f, u64::MAX) != Status::SUCCESS
                || ((*f).get_position)(f, &mut len) != Status::SUCCESS
            {
                return None;
            }
            let mut buf = Pages::new(bs, len as usize).ok()?;
            let mut got = 0;
            let _ = ((*f).set_position)(f, 0);
            while got < len as usize {
                let mut n = len as usize - got;
                if ((*f).read)(f, &mut n, buf[got..].as_mut_ptr().cast()) != Status::SUCCESS || n == 0 {
                    return None;
                }
                got += n;
            }
            Some(buf)
        })();
        let _ = ((*f).close)(f);
        data
    }
}

/// The file at `p`, loaded as an image.
pub unsafe fn one(
    bs: &BootServices,
    image: Handle,
    dev: Handle,
    root: *mut FileProtocolV1,
    p: &Path,
    sb: bool,
) -> Option<Handle> {
    unsafe {
        let data = read(bs, root, p)?;
        // Its device path: the device's, then the file's.
        let device = efi::device_path(bs, dev).unwrap_or_default();
        let path = devpath::with_file(bs, device, p.chars().iter().copied()).ok()?;
        crate::security::load(bs, image, path, &data, sb, false).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_names_are_kept_whatever_the_directory_order() {
        let path = |i: usize| *Path::new().ascii(format!("{:02}.addon.efi", (i * 17) % 45).as_bytes());
        let mut names: Vec<Path> = (0..MAX).map(path).collect();
        (MAX..45).for_each(|i| smallest(&mut names, path(i)));
        let mut got: Vec<String> = names.iter().map(|p| String::from_utf16_lossy(p.chars())).collect();
        got.sort();
        assert_eq!(got, (0..MAX).map(|i| format!("{i:02}.addon.efi")).collect::<Vec<_>>());
    }
}
