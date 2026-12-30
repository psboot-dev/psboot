//! Under U-Boot's UEFI ([`psboot_uboot`]), unless psboot.uefi=0: its variables kept from boot to boot.
use crate::boot::exec_boot;
use crate::{Boot, Plugin, log, scratch};
use std::path::Path;

pub struct Uefi;

impl Plugin for Uefi {
    fn name(&self) -> &'static str {
        "uefi"
    }

    fn options(&self) -> &'static [&'static str] {
        &["uefi"]
    }

    fn uefi_stand_in(&self) -> bool {
        psboot_uboot::uboot()
    }

    fn found(&self, dev: &Path) {
        if psboot_core::switch("uefi") != Some(false) {
            psboot_uboot::restore_from(dev)
        }
    }

    fn boot(&self, b: &Boot) {
        if psboot_core::switch("uefi") == Some(false) {
            return;
        }
        // What a plugin or a command boots has no id.
        let entry = (!b.id.is_empty()).then_some(b.dev.as_path());
        match psboot_uboot::with_vars(entry, &b.initrd, &b.options.join(" "), Path::new(scratch::EFI)) {
            Ok(Some((initrd, cmdline))) => exec_boot(b, &initrd, &cmdline),
            Ok(None) => {}
            Err(e) => log!("{e}: this boot's EFI variables are not saved"),
        }
    }
}
