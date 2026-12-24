//! What systemd-stub measures of a UKI it starts: the profile's number unless 0 (PCR 12), the profile's sections,
//! each its name with a NUL and then its data (PCR 11), the arguments it was given and then the addons' (PCR 12),
//! as UCS-2 with a NUL, the addons' DeviceTrees, microcode, the last first, and initrds (PCR 12). And psboot-stub's
//! own `nr_cpus=1` (PCR 12); its `lockdown=integrity` follows from Secure Boot, which PCR 7 holds, and from the
//! arguments measured. On x86, from the handover, what the kernel's EFI stub measures from its PE entry (PCR 9).
use crate::addon::{Addon, Addons};
use crate::efi::{self, pages};
use crate::pe::{Pe, section};
use crate::text::Text;
use crate::tpm::{self, PCR_KERNEL_IMAGE, PCR_KERNEL_PARAMETERS, bytes};
use crate::{Args, ONE_CPU, dt};
#[cfg(target_arch = "x86_64")]
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;

/// The sections systemd-stub measures, in its order; psboot-core's uki.rs has them too, for what psboot measures
/// itself.
const MEASURED: [&[u8]; 13] = [
    b".linux",
    b".osrel",
    b".cmdline",
    b".initrd",
    b".ucode",
    b".splash",
    b".dtb",
    b".uname",
    b".sbat",
    b".pcrpkey",
    b".profile",
    b".dtbauto",
    b".hwids",
];

/// systemd's event tags (tpm2-pcr.h).
const DEVICETREE_ADDON: u32 = 0x6c46_f751;
const INITRD_ADDON: u32 = 0x49df_fe0f;
const UCODE_ADDON: u32 = 0xdac0_8e1a;
const UKI_PROFILE: u32 = 0x13ae_d6db;

/// Whether it measured the image, and the parameters.
pub unsafe fn measure(
    bs: &BootServices,
    this: Pe,
    profile: usize,
    machine: Option<&[u8]>,
    args: &Args,
    addons: &Addons,
) -> (bool, bool) {
    if unsafe { tpm::find(bs) }.is_none() {
        return (false, false);
    }
    let mut params = None;
    let mut add = |ok: bool| params = Some(params.unwrap_or(true) && ok);
    if profile > 0 {
        let n = *Text::new().num(profile as u64, 1);
        add(unsafe { tpm::tagged(bs, PCR_KERNEL_PARAMETERS, UKI_PROFILE, bytes(n.get()), bytes(n.get())) });
    }
    let mut image = None;
    for name in MEASURED {
        let fits = |d: &[u8]| name != b".dtbauto" || machine.is_some() && dt::compatible(d) == machine;
        let Some(data) = this.find(name, fits).filter(|d| !d.is_empty()) else { continue };
        let mut z = [0u8; 9];
        z[..name.len()].copy_from_slice(name);
        let what = *Text::new().ascii(name);
        let ok = unsafe {
            tpm::measure(bs, PCR_KERNEL_IMAGE, &z[..=name.len()], what.get())
                && tpm::measure(bs, PCR_KERNEL_IMAGE, data, what.get())
        };
        image = Some(image.unwrap_or(true) && ok);
    }
    let one = *Text::new().ascii(ONE_CPU);
    for line in [args.given, args.addons, if args.spin { one.chars() } else { &[] }] {
        if !line.is_empty() {
            add(unsafe { options(bs, line) });
        }
    }
    let mut addon = |tag, a: &Addon, data: Option<&[u8]>| {
        if let Some(d) = data.filter(|d| !d.is_empty()) {
            add(unsafe { tpm::tagged(bs, PCR_KERNEL_PARAMETERS, tag, d, bytes(a.name)) });
        }
    };
    addons.iter().for_each(|a| addon(DEVICETREE_ADDON, a, a.tree));
    addons.iter().rev().for_each(|a| addon(UCODE_ADDON, a, section(a.image, b".ucode")));
    addons.iter().for_each(|a| addon(INITRD_ADDON, a, section(a.image, b".initrd")));
    (image == Some(true), params == Some(true))
}

/// Kernel arguments, with a NUL.
unsafe fn options(bs: &BootServices, line: &[u16]) -> bool {
    let len = line.len() + 1;
    let Ok(p) = (unsafe { pages(bs, len * 2) }) else { return false };
    let w = unsafe { core::slice::from_raw_parts_mut(p.cast::<u16>(), len) };
    w[..line.len()].copy_from_slice(line);
    w[line.len()] = 0;
    let ok = unsafe { tpm::measure(bs, PCR_KERNEL_PARAMETERS, bytes(w), w) };
    unsafe { efi::free_pages(bs, p, len * 2) };
    ok
}

/// What Linux's EFI stub measures when started from its PE entry and not from the handover, into PCR 9: the load
/// options, then the initrd, each an EV_EVENT_TAG event of its id and text (drivers/firmware/efi/libstub).
#[cfg(target_arch = "x86_64")]
pub unsafe fn linux(bs: &BootServices, kli: &LoadedImageProtocol, initrd: &[u8]) {
    let options = match kli.load_options.is_null() {
        true => &[][..],
        false => unsafe { core::slice::from_raw_parts(kli.load_options.cast::<u8>(), kli.load_options_size as usize) },
    };
    let events: [(u32, &[u8], &[u8]); 2] =
        [(0x8f3b_22ed, b"LOADED_IMAGE::LoadOptions\0", options), (0x8f3b_22ec, b"Linux initrd\0", initrd)];
    for (tag, text, data) in events.into_iter().filter(|e| !e.2.is_empty()) {
        unsafe { tpm::tagged(bs, 9, tag, data, text) };
    }
}
