//! A UKI on the network (`uki-url`), which the firmware fetches over HTTP.
use super::Why;
use crate::devpath;
use crate::efi::{self, Handles};
use crate::security::Hooks;
use alloc::vec::Vec;
use core::ptr::{null, null_mut};
use uefi_raw::protocol::media::LoadFileProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::{Boolean, Handle, Status};

/// How often the drivers are connected again until one has the network.
const TRIES: usize = 6;

/// The path the firmware has for what is at `path`, a URL alone, once one of its network cards has asked for it.
unsafe fn found(bs: &BootServices, path: &[u8]) -> Option<Vec<u8>> {
    for h in Handles::new(bs, Some(&LoadFileProtocol::GUID)).iter() {
        let Some(f) = (unsafe { efi::protocol::<LoadFileProtocol>(bs, h, &LoadFileProtocol::GUID) }) else { continue };
        let mut len = 0;
        let s = unsafe { ((*f).load_file)(f, path.as_ptr().cast(), Boolean::TRUE, &mut len, null_mut()) };
        if [Status::SUCCESS, Status::BUFFER_TOO_SMALL].contains(&s) {
            let nodes = unsafe { efi::device_path(bs, h) }?;
            return Some([nodes, &devpath::END].concat());
        }
    }
    None
}

/// The image at `url`, loaded.
pub(super) unsafe fn load(bs: &BootServices, image: Handle, url: &str, sb: bool) -> Result<Handle, Why> {
    let path = devpath::of_url(url).ok_or("a URL too long")?;
    let mut full = None;
    for _ in 0..TRIES {
        full = unsafe { found(bs, &path) };
        if full.is_some() {
            break;
        }
        efi::connect_all(bs);
    }
    // Without a card that knows it the firmware may still.
    let path = full.unwrap_or(path);
    let hooks = sb.then(|| unsafe { Hooks::install(bs, path.as_ptr().cast(), None) });
    let mut loaded: Handle = null_mut();
    let s = unsafe { (bs.load_image)(Boolean::TRUE, image, path.as_ptr().cast(), null(), 0, &mut loaded) };
    drop(hooks);
    match s {
        Status::SUCCESS => return Ok(loaded),
        _ if !loaded.is_null() => _ = unsafe { (bs.unload_image)(loaded) },
        _ => {}
    }
    Err(match s {
        Status::NOT_FOUND => "the firmware does not find the UKI on the network",
        Status::ACCESS_DENIED | Status::SECURITY_VIOLATION => "Secure Boot refuses the UKI",
        _ => "the UKI does not load from the network",
    })
}
