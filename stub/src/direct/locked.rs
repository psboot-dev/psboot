//! LUKS volumes, as psboot's Linux has them where that is not there: a passphrase opens one, and what is in it boots as
//! from any other partition.
use super::all::{self, All};
use super::find::on_gpt;
use super::menu::{TITLE, ready, watchdog};
use super::{Why, given, loaders};
use crate::asks::Asks;
use crate::efi;
use crate::fs::crypt::{self, Came};
use crate::key::has_keyboard;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use psboot_formats::uki::LINUX;
use psboot_luks::{Header, Secret};
use psboot_ui as ui;
use uefi_raw::Handle;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;

/// Asks for a passphrase until one of the volumes opens with it: whether one did. `picked` in the menu, Esc goes back
/// there; else the boot goes on without them.
pub(super) unsafe fn unlock(bs: &BootServices, all: &All, picked: bool) -> bool {
    let locked = crypt::locked(bs);
    let name = |(dev, h): &(Handle, Header)| {
        let on = unsafe { efi::device_path(bs, *dev) }.and_then(on_gpt).map_or("", |(_, uuid)| all.named(&uuid));
        [&h.label, on, &h.uuid].into_iter().find(|n| !n.is_empty()).unwrap_or_default().into()
    };
    let names: Vec<String> = locked.iter().map(name).collect();
    if names.is_empty() {
        ui::tell(TITLE, "No volume that opens here", "");
        return false;
    }
    let label = format!("Passphrase for {}", names.join(", "));
    psboot_rt::log!("{label}?");
    let (mut note, mut why) = (String::new(), String::new());
    for _ in 0..3 {
        let ask = if picked { ui::secret } else { ui::secret_or_skip };
        let Some(pass) = ask(TITLE, &label, &note) else { return false };
        let pass = Secret::new(pass.into_bytes());
        let trying = ui::busy(TITLE, "Trying the passphrase", "This may take some seconds.");
        let (mut opened, mut wrong) = (false, false);
        for ((dev, header), name) in locked.iter().zip(&names) {
            match unsafe { crypt::unlock(bs, *dev, header, &pass) } {
                Ok(Came::Open) => {
                    psboot_rt::log!("{name} is open");
                    opened = true;
                }
                Ok(Came::Wrong) => wrong = true,
                Ok(Came::Unread) => why = format!("What is in {name} only psboot's Linux reads: it needs {LINUX}."),
                Err(e) => why = format!("{name}: {e}"),
            }
        }
        drop(trying);
        if opened {
            return true;
        }
        if !wrong {
            ui::tell(TITLE, "No volume opened", &why);
            return false;
        }
        psboot_rt::log!("wrong passphrase");
        note = if why.is_empty() { "Wrong passphrase".into() } else { format!("No volume opened. {why}") };
    }
    ui::tell(TITLE, "No volume opened with that passphrase", &why);
    false
}

/// [`unlock`] before a boot that has nothing else to start.
pub(super) unsafe fn before(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol, asks: &Asks) {
    if crypt::locked(bs).is_empty() {
        return;
    }
    let starts = unsafe { loaders::shown(st, asks) };
    let all: Result<_, Why> = unsafe { all::all(bs, &given(bs, li, asks), starts.as_deref(), true) };
    let Some(all) = all.ok().filter(|all| all.on.is_empty() && all.loaders.is_empty()) else { return };
    if !has_keyboard(st, bs) {
        return;
    }
    ready(asks);
    watchdog(bs, false);
    unsafe { unlock(bs, &all, false) };
    watchdog(bs, true);
}
