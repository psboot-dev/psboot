//! systemd-boot's drop-in drivers, \EFI\systemd\drivers\*<arch>.efi, started in name order when this stub is the
//! boot loader.
use crate::addon::{self, ends};
use crate::efi;
use crate::file::{All, File};
use crate::text::Path;
use core::ptr::null_mut;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::{BootServices, MemoryType};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Handle, Status};

#[cfg(target_arch = "x86_64")]
const END: &[u8] = b"x64.efi";
#[cfg(target_arch = "aarch64")]
const END: &[u8] = b"aa64.efi";

pub unsafe fn load(st: &SystemTable, bs: &BootServices, image: Handle, li: &LoadedImageProtocol, sb: bool) {
    unsafe {
        let Some(root) = File::root(bs, li.device_handle) else { return };
        let mut dir = Path::new();
        dir.ascii(b"\\EFI\\systemd\\drivers");
        let mut started = 0;
        let (names, all) = root.list(bs, &dir, addon::MAX, |n, dir| !dir && ends(n, END));
        if all == All::LeftOut {
            addon::left_out(st, &dir);
        }
        for p in names.iter() {
            let Some(h) = addon::one(bs, image, li.device_handle, &root, p, sb) else { continue };
            let driver = efi::protocol::<LoadedImageProtocol>(bs, h, &LoadedImageProtocol::GUID).is_some_and(|li| {
                matches!((*li).image_code_type, MemoryType::BOOT_SERVICES_CODE | MemoryType::RUNTIME_SERVICES_CODE)
            });
            // A driver that only sets something up returns ABORTED to be unloaded.
            match driver.then(|| (bs.start_image)(h, null_mut(), null_mut())) {
                Some(Status::SUCCESS) => started += 1,
                Some(Status::ABORTED) => {}
                _ => _ = (bs.unload_image)(h),
            }
        }
        if started > 0 {
            efi::connect_all(bs);
        }
    }
}
