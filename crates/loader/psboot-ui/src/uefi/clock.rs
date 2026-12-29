//! Time from the CPU's counter: std's Instant panics where the firmware has no timestamp protocol, on arm64 always.
use std::ops::Add;
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub(crate) struct Instant(Duration);

impl Instant {
    pub(crate) fn now() -> Instant {
        static HZ: OnceLock<u64> = OnceLock::new();
        let hz = *HZ.get_or_init(|| {
            let hz = psboot_ticks::hz(|us| {
                let _ = unsafe { (super::services().stall)(us) };
            });
            hz.max(1)
        });
        let t = psboot_ticks::ticks();
        Instant(Duration::new(t / hz, ((t % hz) as u128 * 1_000_000_000 / hz as u128) as u32))
    }

    pub(crate) fn saturating_duration_since(self, from: Instant) -> Duration {
        self.0.saturating_sub(from.0)
    }

    pub(crate) fn duration_since(self, from: Instant) -> Duration {
        self.saturating_duration_since(from)
    }

    pub(crate) fn elapsed(self) -> Duration {
        Instant::now().saturating_duration_since(self)
    }
}

impl Add<Duration> for Instant {
    type Output = Instant;

    fn add(self, d: Duration) -> Instant {
        Instant(self.0 + d)
    }
}
