//! What a plugin keeps between hooks.
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

/// How often a waiter for a [`Lock`] spins before it yields the CPU.
const SPINS: u32 = 64;

/// What a plugin keeps between hooks: one caller at a time has it. Not for the time of a call that comes back to it.
pub struct Lock<T> {
    held: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: `with` gives the value to one caller at a time.
unsafe impl<T: Send> Sync for Lock<T> {}

impl<T> Lock<T> {
    pub const fn new(value: T) -> Self {
        Lock { held: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut spins = 0;
        while self.held.swap(true, Ordering::Acquire) {
            // On one CPU the holder runs only once the waiter gives its time up.
            if spins < SPINS {
                spins += 1;
                core::hint::spin_loop();
            } else {
                rustix::thread::sched_yield();
            }
        }
        let r = f(unsafe { &mut *self.value.get() });
        self.held.store(false, Ordering::Release);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn lock() {
        extern crate std;
        static N: Lock<u32> = Lock::new(0);
        let threads: Vec<_> =
            (0..4).map(|_| std::thread::spawn(|| (0..10_000).for_each(|_| N.with(|n| *n += 1)))).collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(N.with(|n| *n), 40_000);
    }
}
