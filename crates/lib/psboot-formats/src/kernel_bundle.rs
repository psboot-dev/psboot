//! A kernel bundle (README, "Another kernel"): a kernel and what an OS needs to start on it, in the OS's /var,
//! which psboot boots in place of the entry's kernel when the entry's own is not one the machine runs. psboot's
//! `psboot-build bundle` makes one; psboot-install puts it in /var.
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The bundle, in a root's /var.
pub const DIR: &str = "lib/psboot/kernel";
/// The bundle before it that a system came up on, kept by an update for when the new one does not start.
pub const PREVIOUS: &str = "lib/psboot/kernel.previous";
/// Its files: the kernel, the archive the kernel unpacks after the entry's initramfs (the kernel's modules and
/// firmware, the units that put them in place), the kernel arguments it adds, the kernel's release, and the
/// kernel configuration symbols of a kernel the machine runs, by which an image's own counts as one.
pub const FILES: [&str; 5] = ["vmlinuz", "bundle.img", "cmdline", "release", "native"];
/// Beside them, when the machine has any: files on the ESP psboot was started from to unpack after the archive,
/// one path a line (firmware the machine's vendor put there).
pub const ESP: &str = "esp";
/// And psboot itself, which the OS puts on the ESP when it is newer, with U-Boot's shim where the machine starts it so.
pub const EFI: [&str; 2] = ["psboot.efi", "uboot-shim"];
/// And the names of the systemd units the archive brings the OS, one a line.
pub const UNITS: &str = "units";
/// The files a bundle need not have.
pub const OPTIONAL: [&str; 4] = [ESP, EFI[0], EFI[1], UNITS];
/// Written beside them by psboot-install: the digests of the layers they came from, which tell one bundle from another.
pub const DIGESTS: &str = "digests";
/// Beside them once psboot counted a boot on the bundle: the tries left, or [`GOOD`] once a system came up on it.
pub const TRIES: &str = "tries";
pub const GOOD: &str = "good";
/// Among the artifact's files, not kept beside the bundle: sha256sum's list of them, after a line that names the
/// artifact, and cosign's signature of that list.
pub const SUMS: &str = "SHA256SUMS";
pub const SIGNATURE: &str = "SHA256SUMS.sigstore.json";
/// Beside a bundle whose signature was checked: when it was signed, in unix seconds. An older one does not follow it.
pub const SIGNED: &str = "signed";
/// In [`RUN`], from the running bundle: the artifact, a space, and the workflow that signs it.
pub const SIGNER: &str = "signer";
/// Where the running system has the bundle's files, among them the [`DIGESTS`] of the one psboot booted.
pub const RUN: &str = "/run/psboot-kernel";
/// What the bundle's archive has that is copied to /run.
pub const TO_RUN: &str = "usr/lib/psboot-kernel/run";
/// The most a file of a bundle may have: psboot-registry reads none that is larger.
pub const FILE_MAX: u64 = 256 << 20;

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
    fn words_without_comments() {
        assert_eq!(words("# kargs\na b=1 # c\n\n  d\n"), ["a", "b=1", "d"]);
    }
}
