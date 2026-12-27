//! psboot's own installer, psboot-install, where a platform's build puts it in psboot's initramfs (psboot-build's
//! install set), with its config: `key=value` lines, as the settings have them.
use alloc::format;
use alloc::string::String;
pub const COMMAND: &str = "usr/lib/psboot/psboot-install";
pub const CONF: &str = "etc/psboot/install.conf";
/// Its target (the settings' `target=`): a new partition in a drive's free space, the partitions
/// after it one number higher, nothing on them changed.
pub const FREE: &str = "free";
/// Another: a partition chosen for the root, all on it erased, and one for /home, as it is.
pub const PART: &str = "part";
/// Made while an install or a store runs, by any installer on psboot-install: it stops at its next safe point.
pub const CANCEL: &str = "/run/psboot-install.cancel";
/// Where psboot-install's `auto` keeps its whole log, which psboot's install page names.
pub const LOG: &str = "/tmp/psboot-install.log";
/// The kernel bundle the config may name, an artifact's reference: an image whose kernel is not one the machine runs gets it
/// in its /var, for psboot to boot (psboot-install's kernel module).
pub const KERNEL: &str = "kernel";
/// With it, the symbols of the bundle's `native` file: an install then knows an image's kernel as one the machine
/// runs without the network.
pub const NATIVE: &str = "native";
/// With it, other bundles for images whose own kernel's configuration sets a symbol: pairs of the symbol and the
/// artifact's reference. The same workflow signs them.
pub const VARIANTS: &str = "variants";
/// With it, the GitHub workflow that signs the bundle, as its certificate names it: one it did not sign is refused.
pub const SIGNER: &str = "signer";

/// What a platform's installer is called by, both in its psboot's menu (psboot's `install::Installer`) and in the
/// installer itself (psboot-install's `Names`): one definition for the two programs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Words {
    /// The installer's command: `ps5-install`.
    pub command: &'static str,
    /// The way to store an image on a USB drive besides the command, outside psboot's menu: the PS5's payload's
    /// download. None where it is psboot's own menu's ([`MENU_DOWNLOAD`]).
    pub download: Option<&'static str>,
}

/// psboot's menu's way to store an image on a USB drive.
pub const MENU_DOWNLOAD: &str = "psboot's \"Download to a USB drive\" in Install from bootc";

impl Words {
    /// psboot-install's own.
    pub const OWN: Words = Words { command: "psboot-install", download: None };

    /// How to have an image and the runtime without the network, as the installer says it.
    pub fn store_how(&self) -> String {
        let download = self.download.unwrap_or(MENU_DOWNLOAD);
        format!(
            "store them on a USB drive beforehand ({download}, or {} store IMAGE --to DRIVE in Linux)",
            self.command
        )
    }

    /// [`Words::store_how`] as psboot's menu says it, which does not name its own download.
    pub fn store_how_in_menu(&self) -> String {
        match self.download {
            Some(d) => format!("store one on a USB drive ({d}, or {} store IMAGE --to DRIVE in Linux)", self.command),
            None => format!("store one on a USB drive ({} store IMAGE --to DRIVE in Linux)", self.command),
        }
    }
}

/// What a line of an installer's log says to a screen that shows how far it is rather than its lines (psboot's
/// menu). After the program's name and `: `, `step: TEXT` is what it does now, and `progress: N% DETAIL` how much of
/// that it did (N of 100, a tenth at most), or `progress: DETAIL` when it does not know; `warning: TEXT` is what went
/// wrong without stopping it, for the screen to show once it ended; `stopped: TEXT` is that it ended because it was asked
/// to ([`CANCEL`]), and what is on the drive now; any other line is the log's alone. A reader that does not know
/// `warning:` or `stopped:` keeps it as a line of the log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Said<'a> {
    Step(&'a str),
    Progress(Option<f32>, &'a str),
    Warning(&'a str),
    Stopped(&'a str),
    Log,
}

pub fn said(line: &str) -> Said<'_> {
    let Some((name, rest)) = line.split_once(": ") else { return Said::Log };
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Said::Log;
    }
    if let Some(step) = rest.strip_prefix("step: ") {
        return Said::Step(step.trim());
    }
    if let Some(warning) = rest.strip_prefix("warning: ") {
        return Said::Warning(warning.trim());
    }
    if let Some(left) = rest.strip_prefix("stopped: ") {
        return Said::Stopped(left.trim());
    }
    let Some(p) = rest.strip_prefix("progress: ").map(str::trim) else { return Said::Log };
    let (first, detail) = p.split_once(' ').unwrap_or((p, ""));
    match first.strip_suffix('%').and_then(|n| n.parse::<f32>().ok()).filter(|n| (0.0..=100.0).contains(n)) {
        Some(n) => Said::Progress(Some(n), detail.trim()),
        None => Said::Progress(None, p),
    }
}

/// [`Said::Step`]'s line, after the program's name.
pub fn step(text: &str) -> String {
    format!("step: {text}")
}

/// [`Said::Warning`]'s line, after the program's name.
pub fn warning(text: &str) -> String {
    format!("warning: {text}")
}

/// [`Said::Stopped`]'s line, after the program's name.
pub fn stopped(text: &str) -> String {
    format!("stopped: {text}")
}

/// [`Said::Progress`]'s line, after the program's name: `done` bytes of `total`, at `per_s` bytes a second when it
/// is more than 0; in MB and GB, as psboot's screens give sizes. More than the total is no share of it.
pub fn progress(done: u64, total: Option<u64>, per_s: u64) -> String {
    const MB: u64 = 1_000_000;
    // In GB with a tenth where `of` is that much, else in MB.
    let size = |b: u64, of: u64| match of >= 1000 * MB {
        true => format!("{}.{}", b / (1000 * MB), b % (1000 * MB) / (100 * MB)),
        false => format!("{}", b / MB),
    };
    let unit = |of: u64| if of >= 1000 * MB { "GB" } else { "MB" };
    let rate = match per_s {
        0 => String::new(),
        r if r < 10 * MB => format!(" · {}.{} MB/s", r / MB, r % MB / (MB / 10)),
        r => format!(" · {} MB/s", r / MB),
    };
    match total.filter(|&t| t > 0 && done <= t) {
        Some(t) => {
            let tenths = (done as u128 * 1000 / t as u128) as u64;
            let (of, all, u) = (size(done, t), size(t, t), unit(t));
            format!("progress: {}.{}% {of} of {all} {u}{rate}", tenths / 10, tenths % 10)
        }
        None => format!("progress: {} {}{rate}", size(done, done), unit(done)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_progress() {
        assert_eq!(said("psboot-install: step: Downloading the image"), Said::Step("Downloading the image"));
        assert_eq!(said("ps5-install: progress: 41% 548 of 1330 MiB"), Said::Progress(Some(41.0), "548 of 1330 MiB"));
        assert_eq!(said("psboot-install: progress: 100%"), Said::Progress(Some(100.0), ""));
        assert_eq!(said("psboot-install: progress: 2.7 GB · 9.5 MB/s"), Said::Progress(None, "2.7 GB · 9.5 MB/s"));
        assert_eq!(said("psboot-install: progress: 130% x"), Said::Progress(None, "130% x"));
        for log in [
            "psboot-install: getting the installer runtime x",
            "method: making a btrfs file system on /dev/sda3",
            "a line: step: of another's",
            "step: no name",
            "platform: unknown step: frobnicate",
            "",
        ] {
            assert_eq!(said(log), Said::Log, "{log}");
        }
        let line = |done, total, per_s| format!("psboot-install: {}", progress(done, total, per_s));
        let (gb, mb) = (1_000_000_000, 1_000_000);
        assert_eq!(
            line(1234 * mb, Some(2987 * mb), 31_400_000),
            "psboot-install: progress: 41.3% 1.2 of 2.9 GB · 31 MB/s"
        );
        assert_eq!(said(&line(1234 * mb, Some(2987 * mb), 0)), Said::Progress(Some(41.3), "1.2 of 2.9 GB"));
        assert_eq!(
            said(&line(548 * mb, Some(930 * mb), 1_250_000)),
            Said::Progress(Some(58.9), "548 of 930 MB · 1.2 MB/s")
        );
        // More than the total: how much, not a share.
        assert_eq!(said(&line(3 * gb, Some(2 * gb), 0)), Said::Progress(None, "3.0 GB"));
        assert_eq!(said(&line(5 * mb, None, 0)), Said::Progress(None, "5 MB"));
        assert_eq!(said(&line(gb - 1, Some(gb), 0)), Said::Progress(Some(99.9), "0.9 of 1.0 GB"));
        assert_eq!(said(&format!("x: {}", step("Writing the boot files"))), Said::Step("Writing the boot files"));
        let w = format!("psboot-install: {}", warning("SELinux: x; the image's files keep their layers' labels"));
        assert_eq!(said(&w), Said::Warning("SELinux: x; the image's files keep their layers' labels"));
        assert_eq!(said(&format!("x: {}", stopped("p removed again"))), Said::Stopped("p removed again"));
    }

    #[test]
    fn how_to_store_in_both_programs() {
        let own = Words::OWN;
        assert_eq!(
            own.store_how(),
            "store them on a USB drive beforehand (psboot's \"Download to a USB drive\" in Install from bootc, or \
             psboot-install store IMAGE --to DRIVE in Linux)"
        );
        assert_eq!(
            own.store_how_in_menu(),
            "store one on a USB drive (psboot-install store IMAGE --to DRIVE in Linux)"
        );
        let payload = Words { command: "x-install", download: Some("the payload's \"Download\"") };
        assert_eq!(
            payload.store_how(),
            "store them on a USB drive beforehand (the payload's \"Download\", or x-install store IMAGE --to DRIVE in Linux)"
        );
        assert_eq!(
            payload.store_how_in_menu(),
            "store one on a USB drive (the payload's \"Download\", or x-install store IMAGE --to DRIVE in Linux)"
        );
    }
}
