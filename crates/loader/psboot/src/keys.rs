//! What the boot menu's typed keys say, as systemd-boot's do: the countdown t and T step, v's line, p's page.
use crate::{bli, policy};
use psboot_formats::loader;
use psboot_rt::efivar;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// The countdown the menu started with, then as t and T left it.
static SECS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn start(secs: u64) {
    SECS.store(secs, Ordering::Relaxed);
}

/// t (`longer`) or T ([`loader::step_timeout`]).
pub(crate) fn timeout(longer: bool) -> String {
    let mut secs = SECS.load(Ordering::Relaxed);
    let said = loader::step_timeout(&bli::Efi, &mut secs, longer, crate::opts().menu.is_some());
    SECS.store(secs, Ordering::Relaxed);
    said
}

/// v's line.
pub(crate) fn version() -> String {
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    loader::version(&bli::Efi, &crate::version(), Some(kernel.trim()))
}

/// p's page.
pub(crate) fn status(entries: &[(&str, &str)]) -> String {
    let facts = loader::Facts {
        stands_in: crate::uefi_stand_in(),
        secure_boot: efivar::secure_boot(),
        locked: policy().locked,
        tpm: Path::new("/sys/class/tpm/tpm0").exists(),
        secs: SECS.load(Ordering::Relaxed),
        editor: bli::editor(),
    };
    loader::status(&bli::Efi, &version(), &facts, entries)
}
