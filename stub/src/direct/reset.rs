//! A factory reset's part of the boot loader, as systemd-boot does it (its efivar-erase.c): once somebody at the machine
//! agrees, the variables of the boot loader's and systemd's go.
use super::menu::{TITLE, ready, watchdog};
use crate::asks::Asks;
use crate::efi;
use crate::key::has_keyboard;
use crate::vars::{self, LOADER};
use core::ptr::null;
use psboot_formats::loader::boolean;
use psboot_ui as ui;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::ResetType;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Status, guid};

const SYSTEMD: Guid = guid!("8cf2644b-4b0b-428f-9387-6d876050dc67");
const REQUEST: &str = "LoaderFactoryResetVariables";
/// The OS's own, for its partitions at the next boot.
const OF_THE_OS: &str = "FactoryResetRequest";

pub(crate) unsafe fn asked(st: &SystemTable, bs: &BootServices, asks: &Asks) {
    let Some(text) = (unsafe { vars::text(st, REQUEST) }) else { return };
    let drop_it = || unsafe { vars::erase(st, &LOADER, REQUEST) };
    match boolean(&text) {
        Some(true) => {}
        Some(false) => return,
        None => return drop_it(),
    }
    if !has_keyboard(st, bs) {
        efi::connect_all(bs);
    }
    if !has_keyboard(st, bs) {
        return psboot_rt::log!("no keyboard to confirm {REQUEST} with");
    }
    ready(asks);
    let note = "All EFI variables of the boot loader and of systemd are erased, with the default entry and the system token. \
                The machine then restarts.";
    watchdog(bs, false);
    let agreed = ui::confirm_to(TITLE, "Factory reset: erase the EFI variables?", note, "erase", true);
    watchdog(bs, true);
    if !agreed {
        return drop_it();
    }
    for (vendor, kept) in [(&LOADER, REQUEST), (&efi::PSBOOT, ""), (&SYSTEMD, OF_THE_OS)] {
        for name in unsafe { vars::names_of(st, vendor) }.iter().filter(|n| *n != kept) {
            unsafe { vars::erase(st, vendor, name) };
        }
    }
    // Last, for the next start to go on where this one is cut off.
    drop_it();
    unsafe { ((*st.runtime_services).reset_system)(ResetType::COLD, Status::SUCCESS, 0, null()) }
}
