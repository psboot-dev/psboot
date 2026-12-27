//! What psboot tells through the Boot Loader Interface's variables, and what the menu's keys keep there.
use super::{FOREVER, saving};
use crate::log;
use psboot_formats::bls::{self, Entry};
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
    let mut vars = vec![];
    if the_loader() {
        let mut names: Vec<String> = list.iter().map(|(p, e)| bls::loader_id(p, e)).collect();
        names.extend(items.iter().cloned());
        vars.push(("LoaderEntries", efivar::utf16(names.iter().map(String::as_str))));
        vars.push(("LoaderEntrySelected", efivar::utf16([id.as_str()])));
    }
    for (var, data) in vars {
        set(var, &data);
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

const EXEC_TIME: &str = "LoaderTimeExecUSec";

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
    if let Err(e) = efivar::set_loader(EXEC_TIME, &efivar::utf16([at.to_string().as_str()])) {
        log!("cannot set {EXEC_TIME}: {e}");
    }
}

/// The stub's `stub` and this kernel's `now`, unless systemd would refuse that: before `init`, or over an hour after.
pub(super) fn exec_usec(init: u64, stub: u64, now: u64) -> Option<u64> {
    let at = stub.checked_add(now)?;
    (at > 0 && at >= init && at - init <= 3_600_000_000).then_some(at)
}

/// What the menu's keys say when there is no variable to keep their setting in.
const NO_VARS: &str = "No EFI variables to keep it in.";

/// Removes a Boot Loader Interface variable, if it is there.
fn forget(name: &str) -> std::io::Result<()> {
    let path = efivar::path(&efivar::loader(name));
    if path.exists() { efivar::unset(&path) } else { Ok(()) }
}

/// Under U-Boot, what the menu set stays as set when the root's saved variables are put back at the boot.
fn keep(_name: &str) {
    #[cfg(feature = "uefi")]
    psboot_uboot::keep(_name);
}

/// The menu's d (`preferred`) and D: entry `id` in LoaderEntryPreferred or LoaderEntryDefault and the other
/// removed, as systemd-boot keeps them; both removed when one names it already. Returns what to say.
pub(crate) fn prefer(id: &str, preferred: bool) -> String {
    const VARS: [&str; 2] = ["LoaderEntryPreferred", "LoaderEntryDefault"];
    if !efivar::there() {
        return NO_VARS.into();
    }
    let (var, other) = if preferred { (VARS[0], VARS[1]) } else { (VARS[1], VARS[0]) };
    let set = VARS.iter().find_map(|v| efivar::text(v)).as_deref() != Some(id);
    VARS.iter().for_each(|v| keep(v));
    let kept = if set { efivar::set_loader(var, &efivar::utf16([id])) } else { forget(var) };
    let done = kept.and_then(|()| forget(other));
    // For the menu when it shows again: a system's item boots its default version.
    *super::PREFERRED.lock().unwrap() = Some(VARS.map(efivar::text));
    match done {
        Ok(()) if set => format!("{} boot entry selected: {id}", if preferred { "Preferred" } else { "Default" }),
        Ok(()) => format!("{} boot entry cleared.", if preferred { "Preferred" } else { "Default" }),
        Err(e) => format!("Cannot keep it in {var}: {e}"),
    }
}

/// The menu's t and T: its seconds in LoaderConfigTimeout, as systemd-boot keeps them. Returns why not.
pub(crate) fn keep_timeout(secs: u64) -> Result<(), String> {
    if !efivar::there() {
        return Err(NO_VARS.into());
    }
    keep("LoaderConfigTimeout");
    let text = if secs == FOREVER { "menu-force".into() } else { secs.to_string() };
    efivar::set_loader("LoaderConfigTimeout", &efivar::utf16([text.as_str()]))
        .map_err(|e| format!("Cannot keep it in LoaderConfigTimeout: {e}"))
}
