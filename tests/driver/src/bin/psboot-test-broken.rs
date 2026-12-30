//! A drop-in driver for the tests (tests/direct.sh): makes the firmware broken in the way PsbootTestBroken says, as
//! real ones are: `g`, a screen without a mode, as a GPU's without a display; `r`, no read of more than 1 MiB of a file,
//! and none at all after one (https://github.com/systemd/systemd/issues/25911).
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::mem::transmute;
use core::ptr::null_mut;
use core::slice::from_raw_parts;
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering::Relaxed};
use uefi_raw::protocol::console::*;
use uefi_raw::protocol::file_system::*;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Char16, Guid, Handle, Status, guid};

/// The firmware's own, of its one FAT driver.
static VOLUME: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static OPEN: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static READ: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static BROKEN: AtomicBool = AtomicBool::new(false);

type Volume = unsafe extern "efiapi" fn(*mut SimpleFileSystemProtocol, *mut *mut FileProtocolV1) -> Status;
type Open = unsafe extern "efiapi" fn(
    *mut FileProtocolV1,
    *mut *mut FileProtocolV1,
    *const Char16,
    FileMode,
    FileAttribute,
) -> Status;
type Read = unsafe extern "efiapi" fn(*mut FileProtocolV1, *mut usize, *mut c_void) -> Status;

unsafe fn breaks(s: Status, f: *mut *mut FileProtocolV1) -> Status {
    if s == Status::SUCCESS {
        let f = unsafe { &mut **f };
        // It may be one that is open already.
        if f.read as *const () != read as *const () {
            OPEN.store(f.open as *mut c_void, Relaxed);
            READ.store(f.read as *mut c_void, Relaxed);
            (f.open, f.read) = (open, read);
        }
    }
    s
}

unsafe extern "efiapi" fn volume(fs: *mut SimpleFileSystemProtocol, f: *mut *mut FileProtocolV1) -> Status {
    unsafe {
        let own: Volume = transmute(VOLUME.load(Relaxed));
        breaks(own(fs, f), f)
    }
}

unsafe extern "efiapi" fn open(
    of: *mut FileProtocolV1,
    f: *mut *mut FileProtocolV1,
    name: *const Char16,
    mode: FileMode,
    attributes: FileAttribute,
) -> Status {
    unsafe {
        let own: Open = transmute(OPEN.load(Relaxed));
        breaks(own(of, f, name, mode, attributes), f)
    }
}

unsafe extern "efiapi" fn read(f: *mut FileProtocolV1, n: *mut usize, to: *mut c_void) -> Status {
    unsafe {
        if *n > 1 << 20 {
            BROKEN.store(true, Relaxed);
        }
        if BROKEN.load(Relaxed) {
            return Status::DEVICE_ERROR;
        }
        let own: Read = transmute(READ.load(Relaxed));
        own(f, n, to)
    }
}

/// The protocols `id` there are.
unsafe fn all<T: 'static>(bs: &BootServices, id: &Guid, mut each: impl FnMut(&mut T)) {
    let (mut n, mut handles) = (0, null_mut::<Handle>());
    unsafe {
        if (bs.locate_handle_buffer)(2, id, null_mut(), &mut n, &mut handles) != Status::SUCCESS {
            return;
        }
        for &h in from_raw_parts(handles, n) {
            let mut p = null_mut();
            if (bs.handle_protocol)(h, id, &mut p) == Status::SUCCESS {
                each(&mut *p.cast());
            }
        }
    }
}

#[unsafe(export_name = "efi_main")]
unsafe extern "efiapi" fn main(_: Handle, st: *const SystemTable) -> Status {
    let name = b"PsbootTestBroken\0".map(u16::from);
    let loader = guid!("4a67b082-0a4c-41cf-b6c7-440b29bb8c4f");
    let (mut what, mut n) = ([0u8; 32], 32);
    unsafe {
        let (rt, bs) = (&*(*st).runtime_services, &*(*st).boot_services);
        let s = (rt.get_variable)(name.as_ptr(), &loader, null_mut(), &mut n, what.as_mut_ptr());
        if s != Status::SUCCESS {
            return s;
        }
        match what[0] {
            b'g' => {
                all::<GraphicsOutputProtocol>(bs, &GraphicsOutputProtocol::GUID, |g| (*g.mode.cast_mut()).max_mode = 0)
            }
            _ => all::<SimpleFileSystemProtocol>(bs, &SimpleFileSystemProtocol::GUID, |fs| {
                VOLUME.store(fs.open_volume as *mut c_void, Relaxed);
                fs.open_volume = volume;
            }),
        }
    }
    Status::SUCCESS
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
