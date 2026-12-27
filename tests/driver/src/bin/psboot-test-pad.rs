//! A drop-in driver for the tests (tests/direct.sh): a stand-in for a USB game pad, an EFI_USB_IO_PROTOCOL that does
//! what PsbootTestPad says.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering::Relaxed};
use uefi_raw::protocol::usb::io::UsbIoProtocol;
use uefi_raw::protocol::usb::*;
use uefi_raw::table::boot::InterfaceType;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Boolean, Char16, Handle, Status, guid};

/// `h`eld; `i`dle; `q`uiet: held and says so only when asked; `t`aken: held, and a driver has it; `x`: held, an
/// Xbox 360 pad's.
static WHAT: AtomicU8 = AtomicU8::new(0);
static READS: AtomicUsize = AtomicUsize::new(0);

/// A game pad of 8 buttons, then two axes.
const REPORT: [u8; 35] = [
    0x05, 0x01, 0x09, 0x05, 0xa1, 0x01, 0x05, 0x09, 0x19, 0x01, 0x29, 0x08, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95,
    0x08, 0x81, 0x02, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x75, 0x08, 0x95, 0x02, 0x81, 0x02, 0xc0,
];
/// Its configuration, with an interface, the HID descriptor and an endpoint.
const CONFIG: [u8; 34] = [
    9,
    2,
    34,
    0,
    1,
    1,
    0,
    0x80,
    50,
    9,
    4,
    0,
    0,
    1,
    3,
    0,
    0,
    0,
    9,
    0x21,
    0x11,
    1,
    0,
    1,
    0x22,
    REPORT.len() as u8,
    0,
    7,
    5,
    0x81,
    3,
    32,
    0,
    4,
];

fn is(what: u8) -> bool {
    WHAT.load(Relaxed) == what
}

/// As EDK2's, which takes no other length than the device's.
unsafe fn answer(with: &[u8], to: *mut c_void, len: usize) -> Status {
    if len != with.len() {
        return Status::DEVICE_ERROR;
    }
    unsafe { to.cast::<u8>().copy_from_nonoverlapping(with.as_ptr(), len) };
    Status::SUCCESS
}

unsafe extern "efiapi" fn control(
    _: *mut UsbIoProtocol,
    request: *const DeviceRequest,
    _: DataDirection,
    timeout: u32,
    data: *mut c_void,
    len: usize,
    status: *mut UsbTransferStatus,
) -> Status {
    let r = unsafe { *request };
    unsafe { *status = UsbTransferStatus::SUCCESS };
    match (timeout, r.request_type, r.request, r.value) {
        (0, ..) => {}
        (_, 0x80, 6, 0x200) => return unsafe { answer(&CONFIG[..len.min(CONFIG.len())], data, len) },
        (_, 0x81, 6, 0x2200) => return unsafe { answer(&REPORT, data, len) },
        (_, 0xa1, 1, 0x100) => return unsafe { answer(&[u8::from(!is(b'i')), 0x80, 0x80], data, len) },
        _ => {}
    }
    unsafe { *status = UsbTransferStatus::STALL };
    Status::DEVICE_ERROR
}

unsafe extern "efiapi" fn interrupt(
    _: *mut UsbIoProtocol,
    endpoint: u8,
    data: *mut c_void,
    len: *mut usize,
    timeout: usize,
    status: *mut UsbTransferStatus,
) -> Status {
    // The first report is one from before the button.
    let old = READS.fetch_add(1, Relaxed) == 0;
    unsafe { *status = UsbTransferStatus::SUCCESS };
    if timeout == 0 || endpoint != 0x81 || is(b'q') && !old {
        unsafe { *status = UsbTransferStatus::TIMEOUT };
        return Status::TIMEOUT;
    }
    let down = !old && !is(b'i');
    let mut r = [0u8; 20];
    let r = if is(b'x') {
        (r[1], r[3]) = (20, u8::from(down) << 4);
        &r[..]
    } else {
        (r[0], r[1], r[2]) = (down.into(), 0x80, 0x80);
        &r[..3]
    };
    if unsafe { *len } < r.len() {
        unsafe { *status = UsbTransferStatus::BABBLE };
        return Status::DEVICE_ERROR;
    }
    unsafe { *len = r.len() };
    unsafe { answer(r, data, r.len()) }
}

unsafe extern "efiapi" fn device(_: *mut UsbIoProtocol, d: *mut DeviceDescriptor) -> Status {
    let mut b = [0u8; 18];
    (b[0], b[1], b[8], b[17]) = (18, 1, 1, 1);
    unsafe { answer(&b, d.cast(), 18) }
}

unsafe extern "efiapi" fn interface(_: *mut UsbIoProtocol, i: *mut InterfaceDescriptor) -> Status {
    let (class, sub, protocol) = if is(b'x') { (0xff, 0x5d, 1) } else { (3, 0, 0) };
    unsafe { answer(&[9, 4, 0, 0, 1, class, sub, protocol, 0], i.cast(), 9) }
}

unsafe extern "efiapi" fn endpoint(_: *mut UsbIoProtocol, n: u8, e: *mut EndpointDescriptor) -> Status {
    if n != 0 {
        return Status::NOT_FOUND;
    }
    unsafe { answer(&[7, 5, 0x81, 3, 32, 0, 4], e.cast(), 7) }
}

unsafe extern "efiapi" fn no_bulk(
    _: *mut UsbIoProtocol,
    _: u8,
    _: *mut c_void,
    _: *mut usize,
    _: usize,
    _: *mut UsbTransferStatus,
) -> Status {
    Status::UNSUPPORTED
}

unsafe extern "efiapi" fn no_async(
    _: *mut UsbIoProtocol,
    _: u8,
    _: Boolean,
    _: usize,
    _: usize,
    _: Option<AsyncUsbTransferCallback>,
    _: *const c_void,
) -> Status {
    Status::UNSUPPORTED
}

unsafe extern "efiapi" fn no_isochronous(
    _: *mut UsbIoProtocol,
    _: u8,
    _: *mut c_void,
    _: usize,
    _: *mut UsbTransferStatus,
) -> Status {
    Status::UNSUPPORTED
}

unsafe extern "efiapi" fn no_async_isochronous(
    _: *mut UsbIoProtocol,
    _: u8,
    _: *mut c_void,
    _: usize,
    _: AsyncUsbTransferCallback,
    _: *const c_void,
) -> Status {
    Status::UNSUPPORTED
}

unsafe extern "efiapi" fn config(_: *mut UsbIoProtocol, c: *mut ConfigDescriptor) -> Status {
    unsafe { answer(&CONFIG[..9], c.cast(), 9) }
}

unsafe extern "efiapi" fn no_string(_: *mut UsbIoProtocol, _: u16, _: u8, _: *mut *mut Char16) -> Status {
    Status::NOT_FOUND
}

unsafe extern "efiapi" fn no_languages(_: *mut UsbIoProtocol, _: *mut *mut u16, _: *mut u16) -> Status {
    Status::NOT_FOUND
}

unsafe extern "efiapi" fn no_reset(_: *mut UsbIoProtocol) -> Status {
    Status::UNSUPPORTED
}

static PAD: UsbIoProtocol = UsbIoProtocol {
    control_transfer: control,
    bulk_transfer: no_bulk,
    async_interrupt_transfer: no_async,
    sync_interrupt_transfer: interrupt,
    isochronous_transfer: no_isochronous,
    async_isochronous_transfer: no_async_isochronous,
    get_device_descriptor: device,
    get_config_descriptor: config,
    get_interface_descriptor: interface,
    get_endpoint_descriptor: endpoint,
    get_string_descriptor: no_string,
    get_supported_languages: no_languages,
    port_reset: no_reset,
};

#[unsafe(export_name = "efi_main")]
unsafe extern "efiapi" fn main(image: Handle, st: *const SystemTable) -> Status {
    const BY_DRIVER: u32 = 0x10;
    let name = b"PsbootTestPad\0".map(u16::from);
    let loader = guid!("4a67b082-0a4c-41cf-b6c7-440b29bb8c4f");
    let (mut what, mut n) = ([0u8; 32], 32);
    unsafe {
        let (rt, bs) = (&*(*st).runtime_services, &*(*st).boot_services);
        let s = (rt.get_variable)(name.as_ptr(), &loader, null_mut(), &mut n, what.as_mut_ptr());
        if s != Status::SUCCESS {
            return s;
        }
        WHAT.store(what[0], Relaxed);
        let mut h: Handle = null_mut();
        let s = (bs.install_protocol_interface)(
            &mut h,
            &UsbIoProtocol::GUID,
            InterfaceType::NATIVE_INTERFACE,
            (&raw const PAD).cast(),
        );
        if s != Status::SUCCESS || !is(b't') {
            return s;
        }
        let mut pad = null_mut::<c_void>();
        (bs.open_protocol)(h, &UsbIoProtocol::GUID, &mut pad, image, h, BY_DRIVER)
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
