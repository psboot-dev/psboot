//! The entry booted with UEFI ([`psboot_uboot`]), unless psboot.uefi=0: through U-Boot behind a shim, the
//! entry on an ESP image.
use crate::boot::exec_boot;
use crate::{Boot, MNT, Plugin, log, scratch};
use psboot_uboot::wrap;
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
        match wrap(Path::new(MNT), entry, &b.kernel, &b.initrd, &b.options.join(" "), Path::new(scratch::EFI)) {
            Ok(Some(w)) => {
                if w.shim {
                    log!("booting through UEFI: {} with the entry on an ESP", w.kernel.display());
                }
                exec_boot(b, &w.kernel, &w.initrd, &w.cmdline)
            }
            Ok(None) => {}
            Err(e) => log!("cannot make the ESP image ({e}); booting without UEFI"),
        }
    }
}
