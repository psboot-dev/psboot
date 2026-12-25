//! The clock of a machine that keeps none (an Apple Silicon Mac under psboot reads 1970), before a registry or an
//! update's host is used, and once psboot's network is up ([`command`]): set to the time the host's answer says, or
//! to when the installer was built when that is later or the host says none. A certificate issued since the build is
//! not valid yet by the build's time, so the host is asked its time on a connection of its own, which takes such a
//! certificate and is checked like any other in everything else (psboot_clock, as psboot's https plugin does it);
//! what is downloaded comes on connections checked as usual, once the clock is set. A clock that is set is left alone.
use crate::store::registry_of;
use crate::{Res, log};
use psboot_clock::{decide, http_date};
use std::time::{SystemTime, UNIX_EPOCH};

/// When the installer was built (build.rs: SOURCE_DATE_EPOCH, else the time).
fn built() -> u64 {
    env!("BUILT").parse().unwrap_or(0)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Sets the clock before image's registry is looked at, when it reads earlier than the build.
pub fn set_if_unset(image: &str) {
    set_by(&registry_of(image), |built| psboot_registry::date(image, built))
}

/// Sets the clock before `host` is used, when it reads earlier than the build: `date` has host's time, an HTTP date,
/// its certificates checked as of the build's time it is given at least. The clock is set once, to what it stays:
/// another run that finds it set does not ask.
pub fn set_by(host: &str, date: impl FnOnce(u64) -> Result<String, String>) {
    let (was, built) = (now(), built());
    if was >= built {
        return;
    }
    let unset = format!("the clock was not set ({})", day(was));
    let (to, why) = match served(was, built, date) {
        Ok(to) if to > built => (to, format!("as {host} says")),
        Ok(_) => (built, format!("when this installer was built; {host}'s time is earlier")),
        Err(e) => (built, format!("when this installer was built; {host}'s time: {e}")),
    };
    log(&match set(to) {
        Ok(()) => format!("{unset}: now {}, {why}", minute(to)),
        Err(e) => format!("{unset} and cannot be set to {}, {why}: {e}", minute(to)),
    });
}

/// `clock`: psboot runs it once its network is up. Sets a clock that is not set by the registry of the installer's
/// runtime; without its answer the clock stays as it is, for the download that needs it to ask again.
pub fn command() -> Res {
    let (was, built, runtime) = (now(), built(), &crate::config::config().runtime);
    if was >= built {
        return Ok(());
    }
    let host = registry_of(runtime);
    let to = served(was, built, |built| psboot_registry::date(runtime, built))
        .map_err(|e| format!("the clock is not set ({}); {host}'s time: {e}", day(was)))?;
    set(to).map_err(|e| format!("the clock is not set ({}) and cannot be: {e}", day(was)))?;
    log(&format!("the clock was not set ({}): now {}, as {host} says", day(was), minute(to)));
    Ok(())
}

/// What a clock that reads `was` becomes by the answer of `date`: never earlier than `built`.
fn served(was: u64, built: u64, date: impl FnOnce(u64) -> Result<String, String>) -> Result<u64, String> {
    let d = date(built)?;
    let served = http_date(&d).ok_or_else(|| format!("{d:?}: not a date"))?;
    Ok(decide(was, built, Some(served)).unwrap_or(was))
}

/// Sets the clock to `t`, a time a loader handed over.
pub fn set_to(t: u64) {
    match set(t) {
        Ok(()) => log(&format!("clock set to {}", minute(t))),
        Err(e) => log(&format!("clock not set to {}: {e}", minute(t))),
    }
}

/// The one call that sets the clock: no test makes it.
fn set(t: u64) -> Result<(), String> {
    // musl's timespec has padding on some targets.
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    ts.tv_sec = t as _;
    match unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error().to_string()),
    }
}

/// The date of day n since 1970-01-01 (civil_from_days).
fn civil(n: u64) -> (u64, u64, u64) {
    let z = n + 719468;
    let (era, doe) = (z / 146097, z % 146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe + era * 400 + u64::from(m <= 2), m, d)
}

/// `1970-01-01`
fn day(t: u64) -> String {
    let (y, m, d) = civil(t / 86400);
    format!("{y}-{m:02}-{d:02}")
}

/// `2026-12-13 23:30 UTC`
fn minute(t: u64) -> String {
    format!("{} {:02}:{:02} UTC", day(t), t % 86400 / 3600, t % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_is_a_time() {
        assert!(built() > 1_700_000_000, "BUILT is {}", env!("BUILT"));
    }

    #[test]
    fn a_servers_time() {
        const DATE: &str = "Sun, 13 Dec 2026 23:30:00 GMT";
        let at = |built, date: &str| {
            served(76, built, |floor| {
                assert_eq!(floor, built);
                Ok(date.into())
            })
        };
        assert_eq!(at(1797000000, DATE), Ok(1797204600));
        assert_eq!(at(1798000000, DATE), Ok(1798000000));
        assert_eq!(at(1797000000, "now"), Err("\"now\": not a date".into()));
        assert_eq!(served(76, 1797000000, |_| Err("no Date".into())), Err("no Date".into()));
    }

    #[test]
    fn dates_for_the_log() {
        assert_eq!(day(76), "1970-01-01");
        assert_eq!(minute(1797204600), "2026-12-13 23:30 UTC");
        assert_eq!(minute(951782400 + 86399), "2000-02-29 23:59 UTC");
        assert_eq!(day(1798761599 + 1), "2027-01-01");
        for (t, date) in [(784111777, (1994, 11, 6)), (1709164800, (2024, 2, 29)), (4_102_444_800, (2100, 1, 1))] {
            assert_eq!(civil(t / 86400), date, "{t}");
        }
    }
}
