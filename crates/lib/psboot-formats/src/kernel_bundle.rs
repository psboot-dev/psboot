//! A kernel bundle (docs/kernel-bundle.md): a kernel and what an OS needs to start on it, in the OS's /var,
//! which psboot boots in place of the entry's kernel when the entry's own is not one the machine runs. psboot's
//! `psboot-build bundle` makes one; psboot-install puts it in /var.
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The bundle, in a root's /var.
pub const DIR: &str = "lib/psboot/kernel";
/// The bundle before it that a system came up on, kept by an update for when the new one does not start.
pub const PREVIOUS: &str = "lib/psboot/kernel.previous";
/// Either while it is written.
pub const NEW: &str = "lib/psboot/kernel.new";
/// There while the OS has an update to do at its next start (psboot-kernel-due.timer).
pub const DUE: &str = "lib/psboot/kernel.due";
pub const KERNEL: &str = "vmlinuz";
/// What the kernel unpacks after the entry's initramfs: its modules and firmware, the units that put them in place.
pub const ARCHIVE: &str = "bundle.img";
/// The kernel arguments it adds.
pub const CMDLINE: &str = "cmdline";
/// The kernel's release.
pub const RELEASE: &str = "release";
/// The kernel configuration symbols of a kernel the machine runs, by which an image's own counts as one.
pub const NATIVE: &str = "native";
/// The files every bundle has.
pub const FILES: [&str; 5] = [KERNEL, ARCHIVE, CMDLINE, RELEASE, NATIVE];
/// The number of the bundle's format, which a reader that knows only lower ones leaves alone; none is 1.
pub const FORMAT: &str = "format";
pub const VERSION: u32 = 1;
/// Beside them, when the machine has any: files on the ESP psboot was started from to unpack after the archive,
/// one path a line (firmware the machine's vendor put there).
pub const ESP: &str = "esp";
/// And psboot itself, which the OS puts on the ESP when it is newer, with U-Boot's shim where the machine starts it so.
pub const EFI: [&str; 2] = ["psboot.efi", "uboot-shim"];
/// And the names of the systemd units the archive brings the OS, one a line.
pub const UNITS: &str = "units";
/// And the platform's own program for what its machine wants of a system beside the kernel (docs/contracts.md).
pub const HOOK: &str = "hook";
/// The files a bundle need not have.
pub const OPTIONAL: [&str; 5] = [ESP, EFI[0], EFI[1], UNITS, FORMAT];
/// Written beside them by psboot-install: the digests of the layers they came from, which tell one bundle from another.
pub const DIGESTS: &str = "digests";
/// And the artifact they came from.
pub const IMAGE: &str = "image";
/// Beside them once psboot counted a boot on the bundle: the tries left, or [`GOOD`] once a system came up on it.
pub const TRIES: &str = "tries";
pub const GOOD: &str = "good";
/// Among the artifact's files, not kept beside the bundle: sha256sum's list of them, after a line that names the
/// artifact, and cosign's signature of that list.
pub const SUMS: &str = "SHA256SUMS";
pub const SIGNATURE: &str = "SHA256SUMS.sigstore.json";
/// Beside a bundle whose signature was checked: when it was signed, in unix seconds. An older one does not follow it.
pub const SIGNED: &str = "signed";
/// In [`RUN`], from the running bundle, and beside one psboot-install wrote: the artifact, a space, and the workflow that
/// signs it.
pub const SIGNER: &str = "signer";
/// In [`RUN`], from the running bundle: the platform's bundles for some systems, as `variants=` of psboot-install's config.
pub const VARIANTS: &str = "variants";
/// Where the running system has the bundle's files, among them the [`DIGESTS`] of the one psboot booted.
pub const RUN: &str = "/run/psboot-kernel";
/// What the bundle's archive has that is copied to /run, and in it, [`RUN`].
pub const TO_RUN: &str = "usr/lib/psboot-kernel/run";
pub const TO_RUN_OWN: &str = "usr/lib/psboot-kernel/run/psboot-kernel";
/// The most a file of a bundle may have: psboot-registry reads none that is larger.
pub const FILE_MAX: u64 = 256 << 20;

/// Whether an artifact's file `name` goes beside the bundle's others in /var: any, known here or not, but what is
/// written there itself and the signature.
pub fn kept(name: &str) -> bool {
    let own = [DIGESTS, IMAGE, SIGNED, SIGNER, TRIES, SUMS, SIGNATURE];
    !name.is_empty() && !name.starts_with('.') && !name.contains('/') && !own.contains(&name)
}

/// Whether a bundle whose [`FORMAT`] file, if it has one, says `text` is one this reads.
pub fn readable(text: Option<&str>) -> bool {
    text.is_none_or(|t| t.trim().parse().is_ok_and(|n: u32| n <= VERSION))
}

/// The words of a file of kernel arguments or symbols, without its comments.
pub fn words(text: &str) -> Vec<String> {
    let line = |l: &str| l.split('#').next().unwrap_or_default().to_string();
    text.lines().map(line).flat_map(|l| l.split_whitespace().map(String::from).collect::<Vec<_>>()).collect()
}

/// Whether one of the kernel configurations `configs` sets one of `symbols` (`CONFIG_<name>`), built in or as a
/// module: the kernel is one the machine runs. None without any.
pub fn native_in(configs: &[String], symbols: &[String]) -> Option<bool> {
    let set =
        |l: &str| l.split_once('=').is_some_and(|(k, v)| (v == "y" || v == "m") && symbols.iter().any(|s| s == k));
    (!configs.is_empty()).then(|| configs.iter().any(|c| c.lines().any(set)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_to_keep() {
        assert!(FILES.iter().chain(&OPTIONAL).all(|f| kept(f)) && kept("a file of tomorrow"));
        assert!(
            ["", ".", "..", ".hidden", "../x", "/etc/x", "a/b", DIGESTS, SIGNER, TRIES, SIGNATURE]
                .iter()
                .all(|f| !kept(f))
        );
    }

    #[test]
    fn formats() {
        assert!(readable(None) && readable(Some("1\n")));
        assert!(!readable(Some("2\n")) && !readable(Some("")));
    }

    #[test]
    fn words_without_comments() {
        assert_eq!(words("# kargs\na b=1 # c\n\n  d\n"), ["a", "b=1", "d"]);
    }
}
