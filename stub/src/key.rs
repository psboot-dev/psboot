//! The key or the pad's button that asks for the menu at the stub's start.
use crate::asks::Shows;
use crate::efi;
use crate::pad;
use core::ptr::null_mut;
use uefi_raw::protocol::console::{
    InputKey, KeyData, KeyShiftState, SimpleTextInputExProtocol, SimpleTextInputProtocol,
};
use uefi_raw::table::boot::{BootServices, EventType, TimerDelay, Tpl};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Event, Status};

/// Whether a key is pressed or held at the firmware's console in the stub's first [`KEY_WAIT`], for systemd-boot's
/// hidden menu, other work going on meanwhile. psboot's Linux, where it boots, looks again.
pub struct Key {
    /// Signaled once the time is over; none where the firmware gave none.
    timer: Option<Event>,
    over: bool,
    /// Keys say nothing ([`crate::asks::First::keys`]).
    pub off: bool,
    /// The console's, which tells a held Shift; none under U-Boot, or where the firmware has none.
    ex: Option<*mut SimpleTextInputExProtocol>,
    /// The key pressed first, by its scan code and character, and whether one was, or was held.
    pub first: Option<(u16, u16)>,
    pub pressed: bool,
    pub menu: Shows,
    /// Why the stub starts no entry itself, whichever it is.
    pub not_direct: Option<&'static str>,
}

/// systemd-boot's 100 ms, in the firmware's 100 ns: a PS/2 keyboard repeats a held key every 92 ms.
const KEY_WAIT: u64 = 1_000_000;

/// Shift, Ctrl and Alt, of either side.
const HELD: KeyShiftState = KeyShiftState::from_bits_retain(0x3f);

/// Only a key a person types: a serial line without a terminal reads as 0xff.
fn typed(k: &InputKey) -> bool {
    k.scan_code != 0 || (0x08..0x7f).contains(&k.unicode_char)
}

/// Whether what ReadKeyStrokeEx gave has a key, or a [`HELD`] one: NOT_READY, without a keystroke, comes with the
/// state of these too.
fn holds(s: Status, k: &KeyData) -> bool {
    let shift = k.key_state.key_shift_state;
    s == Status::SUCCESS && typed(&k.key)
        || matches!(s, Status::SUCCESS | Status::NOT_READY)
            && shift.contains(KeyShiftState::VALID)
            && shift.intersects(HELD)
}

impl Key {
    pub unsafe fn new(st: &SystemTable, bs: &BootServices) -> Key {
        let mut timer = null_mut();
        let set = unsafe {
            (bs.create_event)(EventType::TIMER, Tpl::APPLICATION, None, null_mut(), &mut timer) == Status::SUCCESS
                && (bs.set_timer)(timer, TimerDelay::RELATIVE, KEY_WAIT) == Status::SUCCESS
        };
        let ex = (!efi::uboot(st) && !st.stdin_handle.is_null())
            .then(|| unsafe { efi::protocol(bs, st.stdin_handle, &SimpleTextInputExProtocol::GUID) });
        Key {
            timer: set.then_some(timer),
            over: false,
            off: false,
            ex: ex.flatten(),
            first: None,
            pressed: false,
            menu: Shows::No,
            not_direct: None,
        }
    }

    /// One until now, or Shift, Ctrl or Alt held alone. SetState could have those come as keystrokes, but it sets the
    /// lock keys too.
    pub unsafe fn now(&mut self, st: &SystemTable) -> bool {
        let input = st.stdin;
        if self.off || input.is_null() {
            return false;
        }
        let mut k = InputKey::default();
        match (unsafe { ((*input).read_key_stroke)(input, &mut k) }, self.ex) {
            (Status::SUCCESS, _) => {
                if typed(&k) {
                    self.first = self.first.or(Some((k.scan_code, k.unicode_char)));
                }
                typed(&k)
            }
            (Status::NOT_READY, Some(ex)) => {
                let mut k = KeyData::default();
                holds(unsafe { ((*ex).read_key_stroke_ex)(ex, &mut k) }, &k)
            }
            _ => false,
        }
    }

    /// Whether a pad's button is held: a look of its own, inside the time where a pad answers.
    pub unsafe fn pad(&self, bs: &BootServices) -> bool {
        !self.off && unsafe { pad::held(bs) }
    }

    /// One until the time is over, waiting for what is left of it.
    pub unsafe fn waited(&mut self, st: &SystemTable, bs: &BootServices) -> bool {
        if self.off {
            return false;
        }
        // As many looks as fill the time where there is no timer.
        for _ in 0..10 {
            if unsafe { self.now(st) } {
                return true;
            }
            self.over |= self.timer.is_some_and(|t| unsafe { (bs.check_event)(t) } == Status::SUCCESS);
            if self.over {
                return false;
            }
            let _ = unsafe { (bs.stall)(10_000) };
        }
        self.over = true;
        unsafe { self.now(st) }
    }
}

/// Whether the firmware has a console input of a device beside the one that joins them all: a fast boot may leave the
/// USB keyboards alone, and then no key says nothing. Never under U-Boot, which misses keyboards (a Mac's, a PS5's).
pub fn has_keyboard(st: &SystemTable, bs: &BootServices) -> bool {
    !efi::uboot(st) && efi::Handles::new(bs, Some(&SimpleTextInputProtocol::GUID)).iter().count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_that_count() {
        let key = |s, scan_code, unicode_char, shift| {
            let mut k = KeyData { key: InputKey { scan_code, unicode_char }, ..Default::default() };
            k.key_state.key_shift_state = KeyShiftState::from_bits_retain(shift);
            holds(s, &k)
        };
        let (got, none) = (Status::SUCCESS, Status::NOT_READY);
        // Esc and a space; not a serial line's noise, nor the last key's rest without a new one.
        assert!(key(got, 0x17, 0, 0) && key(got, 0, 0x20, 0x8000_0000));
        assert!(!key(got, 0, 0xff, 0x8000_0000) && !key(none, 0, 0x20, 0));
        // Shift, Ctrl and Alt of either side, as a state or a keystroke of their own.
        assert!((0..6).all(|b| key(none, 0, 0, 0x8000_0000 | 1 << b) && key(got, 0, 0, 0x8000_0000 | 1 << b)));
        // A state that is not valid, no key, the logo key, and a console that does not read.
        assert!(!key(none, 0, 0, 2) && !key(none, 0, 0, 0x8000_0000) && !key(none, 0, 0, 0x8000_0040));
        assert!(!key(Status::DEVICE_ERROR, 0x17, 0x20, 0x8000_0002));
    }
}
