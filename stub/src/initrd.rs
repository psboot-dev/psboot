//! The initrd, as Linux's EFI stub asks for it: LoadFile2 on a vendor media device path of its own.
use crate::efi::{PAGE, Pages, ok, pages};
use core::ffi::c_void;
use core::ptr::{self, null, null_mut};
use uefi_raw::protocol::device_path::{DevicePathProtocol, DeviceSubType, DeviceType};
use uefi_raw::protocol::media::LoadFile2Protocol;
use uefi_raw::table::boot::{BootServices, InterfaceType};
use uefi_raw::{Boolean, Guid, Handle, Status, guid};

/// The device path the kernel's EFI stub asks LoadFile2 for its initrd on.
#[repr(C, packed)]
struct InitrdPath {
    ty: u8,
    sub: u8,
    len: [u8; 2],
    guid: Guid,
    end: [u8; 4],
}

static INITRD_PATH: InitrdPath = InitrdPath {
    ty: DeviceType::MEDIA.0,
    sub: DeviceSubType::MEDIA_VENDOR.0,
    len: [20, 0],
    guid: guid!("5568e427-68fc-4f3d-ac74-ca555231cc68"),
    end: [DeviceType::END.0, DeviceSubType::END_ENTIRE.0, 4, 0],
};

/// Bytes as a file for LoadFile2.
#[repr(C)]
pub struct Served {
    proto: LoadFile2Protocol,
    data: *const u8,
    len: usize,
}

impl Served {
    pub const fn new(data: *const u8, len: usize) -> Served {
        Served { proto: LoadFile2Protocol { load_file }, data, len }
    }
}

static mut INITRD: Served = Served::new(null(), 0);

unsafe extern "efiapi" fn load_file(
    this: *mut LoadFile2Protocol,
    _: *const DevicePathProtocol,
    boot_policy: Boolean,
    size: *mut usize,
    buf: *mut c_void,
) -> Status {
    let me = this as *const Served;
    if boot_policy.0 != 0 {
        return Status::UNSUPPORTED;
    }
    unsafe {
        if buf.is_null() || *size < (*me).len {
            *size = (*me).len;
            return Status::BUFFER_TOO_SMALL;
        }
        ptr::copy_nonoverlapping((*me).data, buf as *mut u8, (*me).len);
        *size = (*me).len;
    }
    Status::SUCCESS
}

/// The initrd registered before this stub ran, taken off its device path.
pub unsafe fn previous(bs: &BootServices) -> Result<&'static [u8], Status> {
    unsafe {
        let mut dp = &INITRD_PATH as *const _ as *const DevicePathProtocol;
        let mut h: Handle = null_mut();
        if (bs.locate_device_path)(&LoadFile2Protocol::GUID, &mut dp, &mut h) != Status::SUCCESS {
            return Ok(&[]);
        }
        let mut lf: *mut c_void = null_mut();
        ok((bs.handle_protocol)(h, &LoadFile2Protocol::GUID, &mut lf))?;
        let lf = lf as *mut LoadFile2Protocol;
        let mut len = 0;
        match ((*lf).load_file)(lf, dp, Boolean(0), &mut len, null_mut()) {
            Status::BUFFER_TOO_SMALL => {}
            _ => return Ok(&[]),
        }
        let buf = pages(bs, len)?;
        ok(((*lf).load_file)(lf, dp, Boolean(0), &mut len, buf as *mut c_void))?;
        let mut path: *mut c_void = null_mut();
        ok((bs.handle_protocol)(h, &DevicePathProtocol::GUID, &mut path))?;
        ok((bs.uninstall_protocol_interface)(h, &DevicePathProtocol::GUID, path))?;
        Ok(core::slice::from_raw_parts(buf, len))
    }
}

/// `parts` one after the other in `buf`, each with zeros after it to a multiple of 4.
fn join(parts: &[&[u8]], buf: &mut [u8]) {
    let mut at = 0;
    for p in parts {
        let end = at + p.len().next_multiple_of(4);
        buf[at..at + p.len()].copy_from_slice(p);
        buf[at + p.len()..end].fill(0);
        at = end;
    }
}

/// What fills a part of the initrd: false when it does not read.
pub type Fill<'a> = &'a mut dyn FnMut(&mut [u8]) -> bool;

/// `parts`, each of a length, read into one block as [`install`] joins them: beside it no part is in memory. None:
/// one does not read.
pub fn read<'a>(bs: &'a BootServices, parts: &mut [(usize, Fill)]) -> Result<Option<Pages<'a>>, Status> {
    let whole = |len: usize| len.checked_next_multiple_of(4);
    let len = match parts {
        [(len, _)] => Some(*len),
        _ => parts.iter().try_fold(0usize, |sum, (len, _)| sum.checked_add(whole(*len)?)),
    };
    let len = len.ok_or(Status::OUT_OF_RESOURCES)?;
    let mut buf = Pages::new(bs, len.checked_add(PAGE + 3).ok_or(Status::OUT_OF_RESOURCES)?)?;
    let read = fill(parts, &mut buf);
    buf.truncate(len);
    Ok(read.then_some(buf))
}

/// Fills `buf`, a page and 3 bytes longer than the parts. Each is read to the start of a page, which a driver may want,
/// and then moved to its place.
fn fill(parts: &mut [(usize, Fill)], buf: &mut [u8]) -> bool {
    let mut at = 0usize;
    parts.iter_mut().all(|(len, read)| {
        let from = at.next_multiple_of(PAGE);
        let ok = read(&mut buf[from..from + *len]);
        buf.copy_within(from..from + *len, at);
        let end = at + len.next_multiple_of(4);
        buf[at + *len..end].fill(0);
        at = end;
        ok
    })
}

/// `parts` as the initrd, when there is any, which with `offer` the kernel's EFI stub finds on LoadFile2.
pub unsafe fn install(bs: &BootServices, parts: &[&'static [u8]], offer: bool) -> Result<(), Status> {
    if let [one] = parts {
        return unsafe { register(bs, one, offer) };
    }
    let len: usize = parts.iter().map(|p| p.len().next_multiple_of(4)).sum();
    if len == 0 {
        return Ok(());
    }
    let buf = unsafe { core::slice::from_raw_parts_mut(pages(bs, len)?, len) };
    join(parts, buf);
    unsafe { register(bs, buf, offer) }
}

/// `data` as the initrd, which stays where it is until [`withdraw`].
pub unsafe fn register(bs: &BootServices, data: &[u8], offer: bool) -> Result<(), Status> {
    if data.is_empty() {
        return Ok(());
    }
    let initrd = &raw mut INITRD;
    unsafe {
        (*initrd).data = data.as_ptr();
        (*initrd).len = data.len();
    }
    if offer {
        let mut h: Handle = null_mut();
        let path = &INITRD_PATH as *const _ as *const c_void;
        ok(unsafe {
            (bs.install_protocol_interface)(&mut h, &DevicePathProtocol::GUID, InterfaceType::NATIVE_INTERFACE, path)
        })?;
        ok(unsafe {
            (bs.install_protocol_interface)(
                &mut h,
                &LoadFile2Protocol::GUID,
                InterfaceType::NATIVE_INTERFACE,
                initrd as *const c_void,
            )
        })?;
    }
    Ok(())
}

/// Takes back what [`register`] offered: another kernel starts.
pub unsafe fn withdraw(bs: &BootServices) {
    let initrd = &raw mut INITRD;
    unsafe {
        (*initrd).len = 0;
        let _ = previous(bs);
    }
}

/// What [`register`] was given.
#[cfg(target_arch = "x86_64")]
pub fn get() -> &'static [u8] {
    let i = &raw const INITRD;
    unsafe { if (*i).len == 0 { &[] } else { core::slice::from_raw_parts((*i).data, (*i).len) } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_read_in_place_are_as_parts_joined() {
        let sizes = [5, 0, PAGE, PAGE + 1, 3 * PAGE - 2, 7];
        let data: Vec<Vec<u8>> = sizes.iter().enumerate().map(|(i, &n)| vec![i as u8 + 1; n]).collect();
        let len: usize = sizes.iter().map(|n| n.next_multiple_of(4)).sum();
        let mut joined = vec![0xff; len];
        join(&data.iter().map(|d| &d[..]).collect::<Vec<_>>(), &mut joined);
        let mut buf = vec![0xff; len + PAGE + 3];
        let copy = |d: &Vec<u8>, b: &mut [u8]| {
            b.copy_from_slice(d);
            true
        };
        let mut reads: Vec<_> = data.iter().map(|d| move |b: &mut [u8]| copy(d, b)).collect();
        let mut parts: Vec<(usize, Fill)> = sizes.into_iter().zip(reads.iter_mut().map(|r| r as Fill)).collect();
        assert!(fill(&mut parts, &mut buf));
        assert!(buf[..len] == joined);
    }
}
