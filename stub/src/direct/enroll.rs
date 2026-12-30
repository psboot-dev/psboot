//! Secure Boot keys from loader/keys/, enrolled while the firmware is in setup mode as systemd-boot does it.
use super::menu::{TITLE, ready};
use crate::asks::Asks;
use crate::file::{File, names};
use crate::vars::set_as;
use crate::{efi, vm};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::null;
pub(super) use psboot_formats::enroll::{NOT_ENROLLED, RISK};
use psboot_formats::enroll::{VARS, title, unsigned};
use psboot_formats::loader::Mode;
use psboot_ui as ui;
use uefi_raw::protocol::console::InputKey;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::{ResetType, VariableAttributes, VariableVendor};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Status, guid};

const DIR: &str = "\\loader\\keys";
const FILE_MAX: u64 = 1 << 20;

const GLOBAL: Guid = VariableVendor::GLOBAL_VARIABLE.0;
const SECURITY_DB: Guid = guid!("d719b2cb-3d3a-4596-a3bc-dad00e67656f");
/// EDK2's, for CustomMode: a PK without a signature is taken then.
const CUSTOM: Guid = guid!("c076ec0c-7028-4399-a072-71ee5c448b9f");

/// A directory of loader/keys/ with at least db, KEK and PK, and the values of [`VARS`].
pub(super) struct Keys {
    pub(super) name: String,
    vars: [Option<Vec<u8>>; 4],
}

impl Keys {
    pub(super) fn title(&self) -> String {
        title(&self.name)
    }
}

/// Those to offer.
pub(super) fn offered(st: &SystemTable, bs: &BootServices, asks: &Asks, esp: &File) -> Vec<Keys> {
    if asks.conf.enroll.mode == Mode::Off || !efi::setup_mode(st) {
        return vec![];
    }
    let read = |name: String| {
        let vars = VARS.each_ref().map(|v| esp.open_at(&format!("{DIR}\\{name}\\{}.auth", v.name))?.read(FILE_MAX));
        VARS.iter().zip(&vars).all(|(v, got)| !v.needed || got.is_some()).then_some(Keys { name, vars })
    };
    names(bs, esp, DIR, |_, is_dir| is_dir).unwrap_or_default().into_iter().filter_map(read).collect()
}

/// Writes them; then the machine restarts or shuts down as loader.conf says. Returns why it did not.
pub(super) unsafe fn enroll(st: &SystemTable, asks: &Asks, k: &Keys) -> String {
    let basic = VariableAttributes::NON_VOLATILE | VariableAttributes::BOOTSERVICE_ACCESS;
    let signed = basic | VariableAttributes::RUNTIME_ACCESS | VariableAttributes::TIME_BASED_AUTHENTICATED_WRITE_ACCESS;
    if k.vars[3].as_deref().is_some_and(unsigned)
        && let Err(s) = unsafe { set_as(st, &CUSTOM, "CustomMode", basic, &[1]) }
    {
        return format!("Its PK.auth is not signed, and the firmware does not take it so: {:#x}.", s.0);
    }
    for (var, v) in VARS.iter().zip(&k.vars) {
        let Some(v) = v else { continue };
        let vendor = if var.security_db { &SECURITY_DB } else { &GLOBAL };
        if let Err(s) = unsafe { set_as(st, vendor, var.name, signed, v) } {
            return format!("The firmware does not take {}: {:#x}.", var.name, s.0);
        }
    }
    let off = asks.conf.enroll.shut_down;
    let next = if off { "shuts down" } else { "restarts" };
    let _said = ui::busy(TITLE, &format!("Secure Boot keys enrolled: {}", k.name), &format!("The machine {next}."));
    unsafe {
        let _ = ((*st.boot_services).stall)(2_000_000);
        let how = if off { ResetType::SHUTDOWN } else { ResetType::COLD };
        ((*st.runtime_services).reset_system)(how, Status::SUCCESS, 0, null())
    }
}

/// What is under a set's title while the forced enrolment waits.
fn waits(left: u64) -> String {
    format!("{RISK}\n\nIn {left} s. Any key stops it.")
}

/// Whether this is a virtual machine, as systemd-boot tells: the CPU says it runs under a hypervisor, or SMBIOS does.
fn virtual_machine(st: &SystemTable) -> bool {
    vm::cpu_says() || efi::smbios(st).is_some_and(psboot_formats::smbios::virtual_machine)
}

/// The keys named "auto", before anything boots: in a virtual machine, where they can do no harm, or on any machine if
/// loader.conf says so, a key pressed in the seconds it gives stopping it there.
pub(super) unsafe fn auto(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol, asks: &Asks) {
    let e = &asks.conf.enroll;
    let safe = virtual_machine(st);
    if !(e.mode == Mode::Force || e.mode == Mode::IfSafe && safe) || !efi::setup_mode(st) {
        return;
    }
    let Some(esp) = (unsafe { File::root(bs, li.device_handle) }) else { return };
    let Some(k) = offered(st, bs, asks, &esp).into_iter().find(|k| k.name.eq_ignore_ascii_case("auto")) else {
        return;
    };
    ready(asks);
    if !safe && let Some(secs) = e.wait {
        let mut said = ui::busy(TITLE, &k.title(), &waits(secs));
        for left in (0..secs).rev() {
            if unsafe { pressed(st, bs) } {
                return psboot_rt::log!("not enrolling them");
            }
            said.say(TITLE, &k.title(), &waits(left));
        }
    }
    psboot_rt::log!("{NOT_ENROLLED}: {}", unsafe { enroll(st, asks, &k) });
}

/// Whether a key comes within a second.
unsafe fn pressed(st: &SystemTable, bs: &BootServices) -> bool {
    (0..50).any(|_| unsafe {
        let _ = (bs.stall)(20_000);
        !st.stdin.is_null() && ((*st.stdin).read_key_stroke)(st.stdin, &mut InputKey::default()) == Status::SUCCESS
    })
}
