//! What std's HashMap takes its random seed from.
use super::{handles, services};
use std::ffi::c_void;
use std::hash::{BuildHasher, RandomState};
use std::ptr::null_mut;
use uefi_raw::Status;
use uefi_raw::protocol::rng::{RngAlgorithmType, RngProtocol};
use uefi_raw::table::boot::InterfaceType;

/// Has std take the seed it keeps, which it panics without: from a stand-in for the firmware's random numbers where
/// it has none, gone again before anyone else could take them for random. Before anything else of the menu.
pub fn seed() {
    let own = RngProtocol { get_info, get_rng };
    let (own, guid) = ((&raw const own).cast::<c_void>(), &RngProtocol::GUID);
    let mut handle = null_mut();
    let installed = handles(guid).is_empty()
        && unsafe { (services().install_protocol_interface)(&mut handle, guid, InterfaceType::NATIVE_INTERFACE, own) }
            == Status::SUCCESS;
    RandomState::new().hash_one(0);
    if installed {
        let _ = unsafe { (services().uninstall_protocol_interface)(handle, guid, own) };
    }
}

unsafe extern "efiapi" fn get_info(_: *mut RngProtocol, _: *mut usize, _: *mut RngAlgorithmType) -> Status {
    Status::UNSUPPORTED
}

unsafe extern "efiapi" fn get_rng(_: *mut RngProtocol, _: *const RngAlgorithmType, len: usize, to: *mut u8) -> Status {
    for i in 0..len {
        unsafe { to.add(i).write((psboot_ticks::ticks() >> (i % 4)) as u8) };
    }
    Status::SUCCESS
}
