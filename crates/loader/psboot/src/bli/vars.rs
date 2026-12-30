//! What psboot tells through the Boot Loader Interface's variables, and what the menu's keys keep there.
use super::saving;
use crate::log;
use psboot_formats::bls::{self, Entry};
use psboot_formats::loader;
use psboot_rt::efivar;
use std::path::PathBuf;

/// Whether psboot is the boot loader the variables speak of: where it stands in for the firmware
/// ([`crate::Plugin::uefi_stand_in`]), or [`loader_info`].
fn the_loader() -> bool {
    crate::uefi_stand_in() || loader_info()
}

/// psboot's stub said psboot is the boot loader (LoaderInfo): no other loader started it.
pub(crate) fn loader_info() -> bool {
    efivar::there() && efivar::text("LoaderInfo").is_some_and(|i| i.starts_with("psboot"))
}

/// The entry booted: LoaderEntryLastBooted when the default is `@saved`; and, as the boot loader, the entries
/// of its root, the `items` with systemd-boot's ids after them, and that one. systemd-boot sets these two for
/// one boot; from Linux only a variable that stays can be made. It is written only when its value changes, and
/// psboot-stub removes it only when another loader starts it, which then sets its own.
pub fn report(list: &[(PathBuf, Entry)], items: &[String], booted: &(PathBuf, Entry)) {
    let id = bls::loader_id(&booted.0, &booted.1);
    save_last(&id);
    if the_loader() {
        let mut names: Vec<String> = list.iter().map(|(p, e)| bls::loader_id(p, e)).collect();
        names.extend(items.iter().cloned());
        set("LoaderEntries", &efivar::utf16(names.iter().map(String::as_str)));
        set("LoaderEntrySelected", &efivar::utf16([id.as_str()]));
    }
}

fn set(var: &str, data: &[u8]) {
    if let Err(e) = efivar::set_loader(var, data) {
        log!("cannot set {var}: {e}");
    }
}

/// The entry `id` in LoaderEntryLastBooted, when the default is `@saved`.
pub(crate) fn save_last(id: &str) {
    if saving() && efivar::there() {
        set("LoaderEntryLastBooted", &efivar::utf16([id]));
    }
}

/// LoaderTimeExecUSec, as systemd-boot sets it when it starts the kernel: when psboot-stub started psboot's
/// (StubTimeExecUSec) and that kernel's time since, as LoaderTimeInitUSec counts. Only after psboot-stub set that,
/// and only where psboot stands in for the firmware: on real UEFI the variable from Linux would be a write to
/// NVRAM at every boot, and where there is an ACPI FPDT systemd reads that instead.
pub fn exec_time() {
    if !crate::uefi_stand_in() || !efivar::there() {
        return;
    }
    let num = |var: &str| efivar::text_of(var)?.parse().ok();
    let (Some(init), Some(stub)) =
        (num(&efivar::loader("LoaderTimeInitUSec")), num(&efivar::name("StubTimeExecUSec", efivar::PSBOOT)))
    else {
        return;
    };
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    let Some(at) = exec_usec(init, stub, t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000) else { return };
    set("LoaderTimeExecUSec", &efivar::utf16([at.to_string().as_str()]));
}

/// The stub's `stub` and this kernel's `now`, unless systemd would refuse that: before `init`, or over an hour after.
pub(super) fn exec_usec(init: u64, stub: u64, now: u64) -> Option<u64> {
    let at = stub.checked_add(now)?;
    (at > 0 && at >= init && at - init <= 3_600_000_000).then_some(at)
}

/// The firmware's, where the menu's keys keep what they set.
pub(crate) struct Efi;

impl loader::Vars for Efi {
    fn there(&self) -> bool {
        efivar::there()
    }

    fn get(&self, name: &str) -> Option<String> {
        efivar::text(name)
    }

    fn set(&self, name: &str, text: Option<&str>) -> Result<(), String> {
        let path = efivar::path(&efivar::loader(name));
        let set = match text {
            Some(text) => efivar::set_loader(name, &efivar::utf16([text])),
            None if path.exists() => efivar::unset(&path),
            None => Ok(()),
        };
        set.map_err(|e| e.to_string())
    }
}

/// The menu's d (`preferred`) and D ([`loader::prefer`]).
pub(crate) fn prefer(id: &str, preferred: bool) -> String {
    let said = loader::prefer(&Efi, id, preferred);
    reread();
    said
}

/// The menu's t (`longer`) and T ([`loader::step_timeout`]).
pub(crate) fn step_timeout(secs: &mut u64, longer: bool, given: bool) -> String {
    let said = loader::step_timeout(&Efi, secs, longer, given);
    reread();
    said
}

/// Sets these variables, or without a text removes them.
pub(crate) fn put(vars: &[(&str, Option<&str>)]) -> Result<(), String> {
    use loader::Vars;
    let done = vars.iter().try_for_each(|(name, text)| Efi.set(name, *text));
    reread();
    done
}

/// For the menu when it shows again: a system's item boots its default version.
fn reread() {
    if efivar::there() {
        let of = ["LoaderEntryPreferred", "LoaderEntryDefault", "LoaderConfigTimeout"];
        *super::SET.lock().unwrap() = Some(of.map(efivar::text));
    }
}
