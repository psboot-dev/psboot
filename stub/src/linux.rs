//! psboot's Linux, in this image or beside it: a file of its own that is read when nothing starts without it, so that
//! the firmware loads a small psboot.efi at every boot. It is a PE image for its signature, checked as an EFI program's;
//! only its sections count.
use crate::addon;
use crate::file::{self, File};
use crate::pe::{Pe, section};
use psboot_formats::uki::LINUX;
use uefi_raw::Handle;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;

const UNREAD: &str = "it does not read";

/// Whether an image with this .osrel is psboot's.
pub fn own(osrel: Option<&[u8]>) -> bool {
    osrel.is_some_and(|o| o.starts_with(b"ID=psboot\n"))
}

/// Whether the file is beside this image, whatever is in it.
pub unsafe fn beside(bs: &BootServices, li: &LoadedImageProtocol) -> bool {
    unsafe { File::root(bs, li.device_handle) }.is_some_and(|r| r.has(LINUX))
}

/// The file, taken by the firmware or shim; or what is wrong with it.
pub unsafe fn load(
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    sb: bool,
) -> Result<Pe<'static>, &'static str> {
    let root = unsafe { File::root(bs, li.device_handle) }.ok_or(UNREAD)?;
    let path = file::path(LINUX).ok_or(UNREAD)?;
    let refused = if sb { "it does not read, or Secure Boot refuses it" } else { UNREAD };
    let h = unsafe { addon::one(bs, image, li.device_handle, root.raw(), &path, sb) }.ok_or(refused)?;
    let b = unsafe { addon::loaded_of(bs, h) }.ok_or(UNREAD)?;
    // Another's that is signed would get psboot's arguments.
    if !own(section(b, b".osrel")) || section(b, b".linux").is_none() {
        let _ = unsafe { (bs.unload_image)(h) };
        return Err("it is not psboot's");
    }
    Ok(Pe::whole(b))
}
