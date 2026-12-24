//! Under U-Boot from psboot's uboot-shim (uefi/src/lib.rs): its platform's hook, which shows the steps of the boot
//! (never under Secure Boot, as nothing verified the hook), and when the shim started.
use core::ptr;
use uefi_raw::table::system::SystemTable;

#[path = "../../uefi/src/layout.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../../uefi/src/slots.rs"]
mod slots;
use layout::{MAPSAVE, MAPSAVE_MAGIC, RESV, RESV_SIZE, STARTED, STARTED_MAGIC};

static mut HOOK: usize = 0;
/// Under the shim: the TSC when it started, 0 when it did not say.
static mut SHIM: Option<u64> = None;

pub unsafe fn find(st: &SystemTable) {
    let v = st.firmware_vendor;
    let uboot = !v.is_null() && (0..10).all(|i| unsafe { *v.add(i) } == b"Das U-Boot"[i] as u16);
    if !uboot || unsafe { ptr::read_volatile(MAPSAVE as *const [u8; 8]) } != MAPSAVE_MAGIC {
        return;
    }
    let started = unsafe { marked(STARTED, STARTED_MAGIC) };
    unsafe { SHIM = Some(started) };
    let f = unsafe { ptr::read_volatile(hook_at(started, marked(slots::STAMP, slots::MAGIC)) as *const u64) };
    if !crate::efi::enforced(st) && (RESV..RESV + RESV_SIZE).contains(&f) {
        unsafe { HOOK = f as usize };
    }
}

/// The TSC after the magic at a, 0 without the magic.
unsafe fn marked(a: u64, magic: [u8; 8]) -> u64 {
    match unsafe { ptr::read_volatile(a as *const [[u8; 8]; 2]) } {
        [m, tsc] if m == magic => u64::from_le_bytes(tsc),
        _ => 0,
    }
}

/// Where this boot's shim left its hook. After a warm reboot into a 0.1 shim RAM still has another boot's slots,
/// stamped with that boot's TSC.
fn hook_at(started: u64, stamped: u64) -> u64 {
    if started != 0 && stamped == started { slots::HOOK } else { slots::OLD_HOOK }
}

/// Under the shim: the TSC when it started, 0 when it did not say.
pub fn shim() -> Option<u64> {
    unsafe { SHIM }
}

/// How far this stub got, for the hook, as U-Boot's "go <hook> <n>" calls it.
pub fn step(n: u8) {
    unsafe {
        if HOOK == 0 {
            return;
        }
        let arg = [b'0' + n, 0];
        let argv = [c"go".as_ptr().cast::<u8>(), arg.as_ptr()];
        let f: unsafe extern "sysv64" fn(i32, *const *const u8) -> i64 = core::mem::transmute(HOOK);
        f(2, argv.as_ptr());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hook_is_this_boots() {
        let at = |started: u64, magic: [u8; 8], tsc: u64| {
            let page = [magic, tsc.to_le_bytes()];
            hook_at(started, unsafe { marked(&raw const page as u64, slots::MAGIC) })
        };
        assert_eq!(at(7, slots::MAGIC, 7), slots::HOOK);
        // A 0.1 shim, over nothing and over what another shim left; one that did not say when it started.
        assert_eq!(at(7, [0; 8], 7), slots::OLD_HOOK);
        assert_eq!(at(7, slots::MAGIC, 6), slots::OLD_HOOK);
        assert_eq!(at(0, slots::MAGIC, 0), slots::OLD_HOOK);
    }
}
