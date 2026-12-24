//! A plugin's entry points, allocator and panic handler.
use crate::host::{HOST, host};
#[cfg(doc)]
use crate::set_host;
use crate::{Answer, Hook, Plugin};
use core::alloc::{GlobalAlloc, Layout};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

/// A plugin's allocator: psboot's.
pub struct Alloc;

unsafe impl GlobalAlloc for Alloc {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if HOST.load(Ordering::Acquire).is_null() {
            return core::ptr::null_mut();
        }
        unsafe { (host().alloc)(l.size(), l.align()) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { (host().free)(p, l.size(), l.align()) }
    }
}

/// [`FromPlugin::Panic`](crate::FromPlugin::Panic)'s line without an allocation, cut where it is full.
struct PanicLine {
    b: [u8; 512],
    n: usize,
}

impl PanicLine {
    const END: &[u8] = b"\"}";

    fn new() -> PanicLine {
        let mut l = PanicLine { b: [0; 512], n: 0 };
        l.push(b"{\"panic\":\"");
        l
    }

    /// `b` whole, with room left for the end, or none of it.
    fn push(&mut self, b: &[u8]) -> bool {
        let fits = self.n + b.len() + Self::END.len() <= self.b.len();
        if fits {
            self.b[self.n..self.n + b.len()].copy_from_slice(b);
            self.n += b.len();
        }
        fits
    }

    fn end(&mut self) -> &[u8] {
        let n = self.n + Self::END.len();
        self.b[self.n..n].copy_from_slice(Self::END);
        &self.b[..n]
    }
}

impl Write for PanicLine {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let all = s.chars().all(|c| match c {
            '"' => self.push(b"\\\""),
            '\\' => self.push(b"\\\\"),
            c if c.is_control() => self.push(b" "),
            c => self.push(c.encode_utf8(&mut [0; 4]).as_bytes()),
        });
        if all { Ok(()) } else { Err(fmt::Error) }
    }
}

/// A plugin's panic: psboot logs it and ends. It may be the allocator's, so nothing here allocates.
pub fn panicked(i: &core::panic::PanicInfo) -> ! {
    static AGAIN: AtomicBool = AtomicBool::new(false);
    // psboot ends on it; with no host there is no one to tell.
    if !HOST.load(Ordering::Acquire).is_null() {
        let mut l = PanicLine::new();
        if !AGAIN.swap(true, Ordering::Relaxed) {
            let _ = write!(l, "{i}");
        }
        let (line, mut n) = (l.end(), 0);
        unsafe { (host().call)(line.as_ptr(), line.len(), &mut n) };
    }
    loop {
        core::hint::spin_loop()
    }
}

/// The plugin's version and entry points for `$p`, a static [`Plugin`]; its allocator and panic handler. `needs`: the
/// lowest [`MINOR`](crate::MINOR) of psboot it works with, where that is not the one it is built with; it asks
/// [`minor`](crate::minor) before it uses what came later.
#[macro_export]
macro_rules! plugin {
    ($p:expr) => {
        $crate::plugin!($p, needs = $crate::MINOR);
    };
    ($p:expr, needs = $minor:expr) => {
        #[allow(non_upper_case_globals)]
        #[unsafe(no_mangle)]
        pub static psboot_plugin_version: u32 = {
            assert!($minor <= $crate::MINOR, "a minor newer than psboot-plugin's");
            $crate::version($crate::MAJOR, $minor)
        };

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn psboot_plugin_start(h: *const $crate::Host) {
            unsafe { $crate::set_host(h) };
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn psboot_plugin_hook(p: *const u8, n: usize, len: *mut usize) -> *mut u8 {
            unsafe { $crate::hook(&$p, core::slice::from_raw_parts(p, n), len) }
        }

        #[cfg(not(test))]
        #[global_allocator]
        static ALLOC: $crate::Alloc = $crate::Alloc;

        #[cfg(not(test))]
        #[panic_handler]
        fn panic(i: &core::panic::PanicInfo) -> ! {
            $crate::panicked(i)
        }
    };
}

/// A [`Hook`] line for `p`; its [`Answer`], allocated by psboot, its length in `len`.
///
/// # Safety
/// `len` is writable; [`set_host`] was called.
pub unsafe fn hook(p: &dyn Plugin, line: &[u8], len: *mut usize) -> *mut u8 {
    let answer = match core::str::from_utf8(line).ok().and_then(Hook::parse) {
        Some(h) => h.call(p).line(),
        None => Answer::None.line(),
    };
    let out = unsafe { (host().alloc)(answer.len(), 1) };
    if !out.is_null() {
        unsafe {
            core::ptr::copy_nonoverlapping(answer.as_ptr(), out, answer.len());
            *len = answer.len();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromPlugin;
    use alloc::string::String;

    #[test]
    fn a_panics_line_is_psboots_and_ends_when_it_is_full() {
        let said = |l: &mut PanicLine| match FromPlugin::parse(core::str::from_utf8(l.end()).unwrap()) {
            Some(FromPlugin::Panic(t)) => t,
            _ => panic!("no panic line"),
        };
        let mut l = PanicLine::new();
        write!(l, "at {}:\n{}", 5, r#"a "b" \ é"#).unwrap();
        assert_eq!(said(&mut l), r#"at 5: a "b" \ é"#);
        let mut l = PanicLine::new();
        assert!(write!(l, "{}", "é\"".repeat(400)).is_err());
        let t: String = said(&mut l);
        assert!(t.len() > 300 && t.starts_with("é\"é\""));
        assert_eq!(said(&mut PanicLine::new()), "");
    }
}
