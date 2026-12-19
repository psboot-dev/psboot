//! What the plugins that start a system after a restart share: the systems found, kept until the next scan, their
//! ids, and the restart.
use alloc::format;
use alloc::string::String;
use psboot_plugin::{self as host, Lock};

/// A value made at its first use and kept until [`Cached::clear`].
pub struct Cached<T>(Lock<Option<T>>);

impl<T: Clone> Cached<T> {
    pub const fn new() -> Self {
        Cached(Lock::new(None))
    }

    /// The value, made by `fill` (outside the lock) when there is none.
    pub fn get(&self, fill: impl FnOnce() -> T) -> T {
        if let Some(v) = self.0.with(|v| v.clone()) {
            return v;
        }
        let v = fill();
        self.0.with(|c| *c = Some(v.clone()));
        v
    }

    pub fn clear(&self) {
        self.0.with(|v| *v = None);
    }
}

/// The `n`th system of a kind as the Boot Loader Interface names it: systemd-boot's `base`, then `base-2`.
pub fn auto_id(base: &str, n: usize) -> String {
    if n == 0 { base.into() } else { format!("{base}-{}", n + 1) }
}

/// The `n` whose [`auto_id`] is `id`.
pub fn auto_index(base: &str, id: &str) -> Option<usize> {
    let rest = id.strip_prefix(base)?;
    let n = match rest.strip_prefix('-') {
        None if rest.is_empty() => 0,
        Some(k) => k.parse::<usize>().ok()?.checked_sub(1)?,
        None => return None,
    };
    (auto_id(base, n) == id).then_some(n)
}

/// Runs `set`, which arms the firmware for the next start and says what it starts, then restarts; returns why
/// it did not.
pub fn restart_after(set: impl FnOnce() -> Result<String, String>) -> String {
    match set() {
        Ok(what) => {
            host::log(&format!("booting {what}, after a restart"));
            host::restart()
        }
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert_eq!((auto_id("auto-osx", 0), auto_id("auto-osx", 1)), ("auto-osx".into(), "auto-osx-2".into()));
        for n in 0..12 {
            assert_eq!(auto_index("auto-windows", &auto_id("auto-windows", n)), Some(n));
        }
        for id in ["auto-osx-1", "auto-osx-0", "auto-osx-02", "auto-osx2", "auto-osx-", "auto-osxx", "auto", "x"] {
            assert_eq!(auto_index("auto-osx", id), None, "{id}");
        }
    }

    #[test]
    fn cached() {
        let c = Cached::new();
        assert_eq!(c.get(|| 1), 1);
        assert_eq!(c.get(|| 2), 1);
        c.clear();
        assert_eq!(c.get(|| 3), 3);
    }
}
