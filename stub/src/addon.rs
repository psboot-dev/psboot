//! systemd-stub's *.addon.efi from \loader\addons\, then <this UKI>.extra.d\, then those a boot loader hands over, in name order; LoadImage checks
//! them. One with a .linux, or a .uname other than the chosen profile's, is left out.
use crate::devpath;
use crate::efi::{self, PAGE, Pages};
use crate::file::NAME;
use crate::initrd::Served;
use crate::pe::{loaded, section};
use crate::text::{Path, Ucs2};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::null_mut;
use uefi_raw::protocol::device_path::{DevicePathProtocol, DeviceSubType, DeviceType};
use uefi_raw::protocol::file_system::{FileAttribute, FileInfo, FileMode, FileProtocolV1, SimpleFileSystemProtocol};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::protocol::media::LoadFile2Protocol;
use uefi_raw::table::boot::{BootServices, InterfaceType};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Boolean, Guid, Handle, Status, guid};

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

impl Addons {
    /// The image `h` as the addon `name` (with its NUL), if it is one for `uname`.
    unsafe fn add(&mut self, bs: &BootServices, h: Handle, name: &[u16], uname: Option<&[u8]>) {
        if let Some(b) = unsafe { loaded_of(bs, h) }
            && section(b, b".linux").is_none()
            && (uname.is_none() || section(b, b".uname").is_none_or(|u| Some(u) == uname))
        {
            self.a[self.n] = Addon { name: name.to_vec().leak(), image: b, tree: None };
            self.n += 1;
        }
    }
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
        if let Some(root) = root(bs, li) {
            let mut dir = Path::new();
            dir.extend(ascii("\\loader\\addons"));
            from(st, bs, image, li.device_handle, root, &dir, sb, uname, &mut a);
            let mut dir = Path::new();
            if file_path(li.file_path, &mut dir) && dir.extend(ascii(".extra.d")).whole() {
                from(st, bs, image, li.device_handle, root, &dir, sb, uname, &mut a);
            }
            let _ = ((*root).close)(root);
        }
        for (name, path, data) in given(bs).iter().take(MAX - a.n) {
            if let Ok(h) = crate::security::load(bs, image, path.as_ptr().cast(), data, sb, false) {
                a.add(bs, h, name, uname);
            }
        }
    }
    a
}

/// The device path of the addons that a boot loader hands a UKI's stub (its entry's `extra`), a file's node after it.
const GIVEN: Guid = guid!("703430c9-7b7f-4ada-b647-6c0eeb8ba48f");

/// These, by name: the name with its NUL, the device path and the bytes.
unsafe fn given(bs: &BootServices) -> Vec<(Vec<u16>, &[u8], Pages<'_>)> {
    let name = |path: &[u8]| {
        let mut nodes = devpath::nodes(path);
        let vendor = nodes.next().filter(|n| n.is(DeviceType::MEDIA, DeviceSubType::MEDIA_VENDOR))?;
        let file = nodes.next().filter(|n| n.is(DeviceType::MEDIA, DeviceSubType::MEDIA_FILE_PATH))?;
        let text = file.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0);
        let name: Vec<u16> = text.collect();
        let from = name.iter().rposition(|&c| c == b'\\' as u16).map_or(0, |i| i + 1);
        let name = [&name[from..], &[0]].concat();
        (vendor.data == GIVEN.to_bytes() && name.len() > 1).then_some(name)
    };
    let one = |h| unsafe {
        let path = efi::device_path(bs, h)?;
        let name = name(path)?;
        let f = efi::protocol::<LoadFile2Protocol>(bs, h, &LoadFile2Protocol::GUID)?;
        let (mut len, path_of) = (0, path.as_ptr().cast());
        if ((*f).load_file)(f, path_of, Boolean::FALSE, &mut len, null_mut()) != Status::BUFFER_TOO_SMALL {
            return None;
        }
        let mut data = Pages::new(bs, len).ok()?;
        let read = ((*f).load_file)(f, path_of, Boolean::FALSE, &mut len, data.as_mut_ptr().cast());
        (read == Status::SUCCESS).then_some((name, path, data))
    };
    let mut all: Vec<_> = efi::Handles::new(bs, Some(&LoadFile2Protocol::GUID)).iter().filter_map(one).collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.dedup_by(|a, b| a.0 == b.0);
    all
}

/// An addon handed to the stub of the UKI that starts, until dropped.
pub struct Given<'a> {
    bs: &'a BootServices,
    handle: Handle,
    path: Vec<u8>,
    served: Box<Served>,
    _data: Pages<'a>,
}

impl<'a> Given<'a> {
    pub unsafe fn new(bs: &'a BootServices, name: &str, data: Pages<'a>) -> Result<Given<'a>, Status> {
        let node = |sub: DeviceSubType, data: &[u8]| {
            let len = (4 + data.len() as u16).to_le_bytes();
            [&[DeviceType::MEDIA.0, sub.0, len[0], len[1]], data].concat()
        };
        let file: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let vendor = node(DeviceSubType::MEDIA_VENDOR, &GIVEN.to_bytes());
        let path = [&vendor[..], &node(DeviceSubType::MEDIA_FILE_PATH, &file), &devpath::END].concat();
        let served = Box::new(Served::new(data.as_ptr(), data.len()));
        let mut g = Given { bs, handle: null_mut(), path, served, _data: data };
        for (id, with) in g.protocols() {
            let install = bs.install_protocol_interface;
            efi::ok(unsafe { install(&mut g.handle, id, InterfaceType::NATIVE_INTERFACE, with) })?;
        }
        Ok(g)
    }

    fn protocols(&self) -> [(&'static Guid, *const c_void); 2] {
        let served: *const Served = &*self.served;
        [(&DevicePathProtocol::GUID, self.path.as_ptr().cast()), (&LoadFile2Protocol::GUID, served.cast())]
    }
}

impl Drop for Given<'_> {
    fn drop(&mut self) {
        for (id, with) in self.protocols() {
            let _ = unsafe { (self.bs.uninstall_protocol_interface)(self.handle, id, with) };
        }
    }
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
    /// More than asked for.
    LeftOut,
    /// The directory is there and does not read whole, or a path is too long.
    Unread,
}

/// The paths of the files in `dir` that `keep` takes (the name, and whether it is a directory), hidden ones aside, the
/// first `max` of them in name order; none where there is no `dir`.
pub unsafe fn list(
    bs: &BootServices,
    root: *mut FileProtocolV1,
    dir: &Path,
    max: usize,
    keep: impl Fn(&[u16], bool) -> bool,
) -> (Vec<Path>, All) {
    unsafe {
        let mut d = null_mut();
        match ((*root).open)(root, &mut d, dir.get().as_ptr(), FileMode::READ, FileAttribute::empty()) {
            Status::SUCCESS => {}
            Status::NOT_FOUND => return (vec![], All::Taken),
            _ => return (vec![], All::Unread),
        }
        let Ok(mut info) = Pages::new(bs, PAGE) else {
            let _ = ((*d).close)(d);
            return (vec![], All::Unread);
        };
        let info = info.as_mut_ptr();
        let (mut names, mut all) = (vec![], All::Taken);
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
            } else if names.len() < max {
                names.push(p);
            } else {
                smallest(&mut names, p);
                if all == All::Taken {
                    all = All::LeftOut;
                }
            }
        }
        let _ = ((*d).close)(d);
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
        let (names, all) = list(bs, root, dir, MAX, |n, dir| !dir && ends(n, b".addon.efi"));
        let mut left = all == All::LeftOut;
        for p in names.iter() {
            if a.n == MAX {
                left = true;
                break;
            }
            if let Some(h) = one(bs, image, dev, root, p, sb) {
                a.add(bs, h, &p.get()[dir.chars().len() + 1..], uname);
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
            let _ = ((*f).set_position)(f, 0);
            if efi::fill(f, &mut buf) != Ok(len as usize) {
                return None;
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
