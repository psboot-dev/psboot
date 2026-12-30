//! loader.conf's `beep`: a PC's speaker, by the timer's and the speaker's ports.
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Whether the menu beeps.
pub fn beeps(on: bool) {
    ON.store(on && cfg!(any(target_arch = "x86", target_arch = "x86_64")), Ordering::Relaxed);
}

pub(crate) fn stop() {}

/// `count` beeps, for the menu's entry of that place from 1, as systemd-boot tells its entries apart. The menu waits
/// for them, but at a key.
pub(crate) fn beep(count: usize) {
    if ON.load(Ordering::Relaxed) {
        ports::beep(count);
    }
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
mod ports {
    pub(super) fn beep(_: usize) {}
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod ports {
    use super::super::{services, table};
    use core::arch::asm;
    use uefi_raw::Status;

    /// systemd-boot's pitch, in Hz, and how long a beep and the silence after it are, in µs.
    const PITCH: u32 = 500;
    const BEEP: usize = 100_000;
    const WAIT: usize = 400_000;

    const PIT_FREQUENCY: u32 = 0x1234dd;
    const TIMER_CONTROL: u16 = 0x43;
    const TIMER_2: u16 = 0x42;
    const SPEAKER: u16 = 0x61;
    const SPEAKER_ON: u8 = 0x03;

    fn write(port: u16, v: u8) {
        unsafe { asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags)) }
    }

    fn speaker(on: bool) {
        let now: u8;
        unsafe { asm!("in al, dx", in("dx") SPEAKER, out("al") now, options(nomem, nostack, preserves_flags)) }
        write(SPEAKER, if on { now | SPEAKER_ON } else { now & !SPEAKER_ON });
    }

    /// Waits this long, and says whether no key came meanwhile.
    fn quiet(us: usize) -> bool {
        const STEP: usize = 20_000;
        let input = table().stdin;
        (0..us / STEP).all(|_| {
            let _ = unsafe { (services().stall)(STEP) };
            input.is_null() || unsafe { (services().check_event)((*input).wait_for_key) } != Status::SUCCESS
        })
    }

    pub(super) fn beep(count: usize) {
        // Square waves from timer 2, at the pitch.
        write(TIMER_CONTROL, 0xb6);
        ((PIT_FREQUENCY / PITCH) as u16).to_le_bytes().into_iter().for_each(|b| write(TIMER_2, b));
        for n in 0..count {
            speaker(true);
            let _ = unsafe { (services().stall)(BEEP) };
            speaker(false);
            if n + 1 < count && !quiet(WAIT) {
                break;
            }
        }
    }
}
