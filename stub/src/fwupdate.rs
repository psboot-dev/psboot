//! Firmware updates that fwupd leaves on psboot's disk for the boot loader to give to the firmware, as systemd-boot
//! does it (its fwupdate.c): fwupd then has no program of its own started for that.
use crate::devpath::{self, END};
use crate::efi::{self, Handles, le32};
use crate::file::File;
use crate::vars::{self, set_as};
use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::{null, null_mut};
use uefi_raw::capsule::{CapsuleBlockDescriptor, CapsuleHeader};
use uefi_raw::protocol::block::BlockIoProtocol;
use uefi_raw::protocol::console::GraphicsOutputProtocol;
use uefi_raw::protocol::device_path::{DeviceSubType, DeviceType};
use uefi_raw::protocol::file_system::SimpleFileSystemProtocol;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::Revision;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::{ResetType, RuntimeServices, VariableAttributes};
use uefi_raw::table::system::SystemTable;
use uefi_raw::time::Time;
use uefi_raw::{Boolean, Guid, Handle, Status, guid};

pub(crate) const FWUPD: Guid = guid!("0abba7dc-e516-4167-bbf5-4d9d1c739416");
/// A capsule with the picture that shows while the others are installed.
const UX: Guid = guid!("3b8c8162-188c-46a4-aec9-be43f1d65697");

/// fwupd's variable: a version, the capsule's GUID, its flags, the hardware's instance, the time it was tried, its status
/// and where the file is.
const VERSION: u32 = 7;
const GUID: core::ops::Range<usize> = 4..20;
const FLAGS: usize = 20;
const TIME: core::ops::Range<usize> = 32..48;
const STATUS: core::ops::Range<usize> = 48..52;
const PATH: usize = 52;
const TO_DO: u32 = 1;
const TRIED: u32 = 2;

/// The most of a capsule that is read.
const MAX: u64 = 1 << 30;

/// EFI_CAPSULE_HEADER: its GUID, its own size, the flags, the size of all.
const HEADER: usize = size_of::<CapsuleHeader>();
const HEADER_SIZE: usize = 16;
const CAPSULE_FLAGS: core::ops::Range<usize> = 20..24;
const IMAGE_SIZE: usize = 24;
/// The header after that of a picture: a version, a checksum, a type, a reserved byte, GOP's mode, a place.
const UX_HEADER: usize = 16;

/// The disk psboot is on, and its path; None too where the firmware takes no capsules.
pub unsafe fn disk(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol) -> Option<(Handle, &'static [u8])> {
    let rt = unsafe { &(*st.runtime_services).header };
    if rt.revision < Revision::EFI_2_00
        || (rt.size as usize) < size_of::<RuntimeServices>()
        || li.device_handle.is_null()
    {
        return None;
    }
    let path = |h| unsafe { efi::device_path(bs, h) };
    let own = path(li.device_handle)?;
    let disk = devpath::disk(own);
    if disk.is_empty() || disk.len() == own.len() {
        return None;
    }
    Some((Handles::new(bs, Some(&BlockIoProtocol::GUID)).iter().find(|&h| path(h) == Some(disk))?, disk))
}

struct Update {
    name: String,
    attributes: VariableAttributes,
    info: Vec<u8>,
    volume: Handle,
    file: String,
}

/// The device and the file that fwupd's variable `v` names, if it is one, and still to be done.
fn to_do(v: &[u8]) -> Option<(&[u8], String)> {
    if le32(v, 0)? != VERSION || le32(v, STATUS.start)? & TO_DO == 0 {
        return None;
    }
    let path = v.get(PATH..)?.strip_suffix(&END)?;
    let is_file = |n: &devpath::Node| n.is(DeviceType::MEDIA, DeviceSubType::MEDIA_FILE_PATH);
    let mut len = 0;
    let first = devpath::nodes(path).inspect(|n| len += n.bytes.len()).find(is_file)?;
    // The file comes last, with a NUL at its end.
    let file: Vec<u16> = first.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let whole = len == path.len() && first.data.len() % 2 == 0;
    let file = String::from_utf16(file.strip_suffix(&[0])?).ok()?;
    (whole && !file.is_empty() && !file.contains('\0')).then_some((&path[..len - first.bytes.len()], file))
}

/// The file system at `device` of the disk at `disk`: fwupd names no more than the partition.
unsafe fn volume(bs: &BootServices, disk: &[u8], device: &[u8]) -> Option<Handle> {
    let partition = devpath::nodes(device).next().and_then(devpath::hard_drive);
    let device = match partition {
        Some(_) => [disk, device].concat(),
        None => Some(device).filter(|d| d.starts_with(disk))?.into(),
    };
    let volumes = Handles::new(bs, Some(&SimpleFileSystemProtocol::GUID));
    volumes.iter().find(|&h| unsafe { efi::device_path(bs, h) } == Some(&device[..]))
}

/// The capsule in `file`, as the firmware is to get it: with fwupd's `flags`, or a picture with the screen's `mode`.
fn capsule(mut file: Vec<u8>, picture: bool, flags: [u8; 4], mode: Option<u32>) -> Option<Vec<u8>> {
    let (header, image) = (le32(&file, HEADER_SIZE)? as usize, le32(&file, IMAGE_SIZE)? as usize);
    if header < HEADER || header > image || image > file.len() {
        return None;
    }
    if picture {
        let ux = file[..image].get_mut(header..header + UX_HEADER)?;
        ux[4..8].copy_from_slice(&mode?.to_le_bytes());
        // systemd-boot's, of the header alone.
        ux[1] = 0;
        ux[1] = ux.iter().fold(0, |sum: u8, &b| sum.wrapping_add(b));
    } else if file[CAPSULE_FLAGS] == [0; 4] {
        file[CAPSULE_FLAGS].copy_from_slice(&flags);
    }
    file.truncate(image);
    Some(file)
}

/// Gives the firmware the capsules there are on psboot's disk, once each, and restarts for it to install them.
pub unsafe fn install(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol) {
    let Some((handle, disk)) = (unsafe { disk(st, bs, li) }) else { return };
    let mut names = unsafe { vars::names_of(st, &FWUPD) };
    names.retain(|n| n.get(..6).is_some_and(|n| n.eq_ignore_ascii_case("fwupd-")));
    if names.is_empty() {
        return;
    }
    // A fast boot may have left its other partitions alone.
    let _ = unsafe { (bs.connect_controller)(handle, null_mut(), null(), Boolean::TRUE) };
    // What is on another disk is not this boot loader's.
    let found = names.into_iter().filter_map(|name| {
        let (attributes, info) = unsafe { vars::read_all(st, &FWUPD, &name) }?;
        let (device, file) = to_do(&info)?;
        let volume = unsafe { volume(bs, disk, device) }?;
        Some(Update { name, attributes, info, volume, file })
    });
    let mut found: Vec<Update> = found.collect();
    if found.is_empty() {
        return;
    }
    let mode = unsafe { efi::locate::<GraphicsOutputProtocol>(bs, &GraphicsOutputProtocol::GUID) };
    let mode = mode.and_then(|g| unsafe { (*g).mode.as_ref() }).map(|m| m.mode);
    let read = |u: &Update| {
        let file = unsafe { File::root(bs, u.volume) }?.open_at(&u.file)?.read(MAX)?;
        capsule(file, u.info[GUID] == UX.to_bytes(), [0, 1, 2, 3].map(|n| u.info[FLAGS + n]), mode)
    };
    let capsules: Vec<Vec<u8>> = found.iter().filter_map(read).collect();
    // Before anything else, also of one that does not read: none is tried at every start.
    let mut now = Time::invalid();
    let time = unsafe { ((*st.runtime_services).get_time)(&mut now, null_mut()) } == Status::SUCCESS;
    let now = if time { unsafe { core::mem::transmute::<Time, [u8; 16]>(now) } } else { [0; 16] };
    for u in &mut found {
        u.info[TIME].copy_from_slice(&now);
        u.info[STATUS].copy_from_slice(&TRIED.to_le_bytes());
        if unsafe { set_as(st, &FWUPD, &u.name, u.attributes, &u.info) }.is_err() {
            return;
        }
    }
    if !capsules.is_empty() {
        unsafe { apply(st, &capsules) };
    }
}

/// Returns only where the firmware does not take them.
unsafe fn apply(st: &SystemTable, capsules: &[Vec<u8>]) {
    let rt = unsafe { &*st.runtime_services };
    let headers: Vec<*const CapsuleHeader> = capsules.iter().map(|c| c.as_ptr().cast()).collect();
    let block = |c: &Vec<u8>| CapsuleBlockDescriptor { length: c.len() as u64, address: c.as_ptr() as u64 };
    let mut blocks: Vec<CapsuleBlockDescriptor> = capsules.iter().map(block).collect();
    blocks.push(CapsuleBlockDescriptor { length: 0, address: 0 });
    let (mut most, mut how) = (0, ResetType::WARM);
    unsafe {
        if (rt.query_capsule_capabilities)(headers.as_ptr(), headers.len(), &mut most, &mut how) != Status::SUCCESS {
            how = ResetType::WARM;
        }
        if (rt.update_capsule)(headers.as_ptr(), headers.len(), blocks.as_ptr() as u64) == Status::SUCCESS {
            (rt.reset_system)(how, Status::SUCCESS, 0, null())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISK: [u8; 5] = [4, 1, 5, 0, 9];

    /// fwupd's variable with `path`, its nodes.
    fn info(version: u8, status: u8, path: &[&[u8]]) -> Vec<u8> {
        let mut v = [&[version][..], &[0; 47], &[status, 0, 0, 0]].concat();
        path.iter().for_each(|n| v.extend(*n));
        v
    }

    fn file(name: &[u8]) -> Vec<u8> {
        let name = name.iter().flat_map(|&c| [c, 0]);
        [&[4, 4, 4 + name.clone().count() as u8, 0][..], &name.collect::<Vec<u8>>()].concat()
    }

    #[test]
    fn what_fwupd_leaves_to_do() {
        let f = file(b"\\a.cap\0");
        let of = |v: Vec<u8>| to_do(&v).map(|(d, f)| (d.to_vec(), f));
        assert_eq!(of(info(7, 1, &[&DISK, &f, &END])), Some((DISK.to_vec(), "\\a.cap".into())));
        assert_eq!(of(info(7, 2, &[&DISK, &f, &END])), None, "tried");
        assert_eq!(of(info(6, 1, &[&DISK, &f, &END])), None, "of another version");
        for path in [
            &[&DISK[..], &f][..],
            &[&DISK, &END],
            &[&DISK, &f, &DISK, &END],
            &[&DISK, &f, &END, &END],
            &[&DISK, &file(b"\\a.cap"), &END],
            &[&DISK, &file(b"\\a\0b\0"), &END],
            &[&DISK, &file(b"\0"), &END],
            &[&DISK, &[4, 4, 5, 0, 0], &END],
            &[&DISK, &[4, 4, 99, 0, 0, 0], &END],
            &[],
        ] {
            assert_eq!(of(info(7, 1, path)), None, "{path:x?}");
        }
        for n in 0..56 {
            assert_eq!(of(info(7, 1, &[&f, &END])[..n].to_vec()), None);
        }
    }

    #[test]
    fn a_capsule_as_the_firmware_gets_it() {
        // Its header with 4 bytes more, then `data`, of `image` bytes.
        let of = |header: u8, flags: u8, image: u8, data: &[u8]| {
            let v = [&[7; 16][..], &[header, 0, 0, 0, flags, 0, 0, 0, image, 0, 0, 0], &[5; 4], data].concat();
            assert_eq!(v.len(), 32 + data.len());
            v
        };
        let given = [0, 0, 1, 0];
        let plain = |v| capsule(v, false, given, None);
        assert_eq!(plain(of(32, 0, 34, b"abc")).unwrap()[20..], [0, 0, 1, 0, 34, 0, 0, 0, 5, 5, 5, 5, b'a', b'b']);
        assert_eq!(plain(of(32, 9, 35, b"abc")).unwrap()[20..24], [9, 0, 0, 0], "its own flags stay");
        assert_eq!(
            [plain(of(27, 0, 35, b"abc")), plain(of(36, 0, 35, b"abc")), plain(of(32, 0, 36, b"abc"))],
            [None, None, None]
        );
        assert_eq!(plain(vec![0; 27]), None);
        let ux = [&[1, 0xaa, 0, 0, 9, 9, 9, 9, 1, 0, 0, 0, 2, 0, 0, 0][..], b"bmp"].concat();
        let picture = |v, mode| capsule(v, true, given, mode);
        let c = picture(of(32, 0, 51, &ux), Some(3)).unwrap();
        assert_eq!((&c[20..24], &c[32..40], &c[48..]), (&[0; 4][..], &[1, 7, 0, 0, 3, 0, 0, 0][..], &b"bmp"[..]));
        assert_eq!([picture(of(32, 0, 51, &ux), None), picture(of(32, 0, 47, &ux), Some(3))], [None, None]);
    }
}
