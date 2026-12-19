//! Bluetooth pairings and Wi-Fi networks handed to psboot: /psboot/connection.json in the initramfs, or one in
//! psboot's own directory (copied to /etc/psboot). psboot reads and writes no OS's own. The keys the remote shell
//! lets in come the same way.
use std::fs;

pub const HANDOFF: &str = "/psboot/connection.json";
const COPIED: &str = "/etc/psboot/connection.json";
/// authorized_keys in psboot's directory, where the plugins' loader copies it.
#[cfg_attr(not(feature = "remote"), allow(dead_code))]
pub const KEYS: &str = "/etc/psboot/authorized_keys";

/// The one in memory, then the one from a disk.
#[cfg_attr(not(any(feature = "bt", feature = "wifi")), allow(dead_code))]
pub fn texts() -> [String; 2] {
    [HANDOFF, COPIED].map(|f| fs::read_to_string(f).unwrap_or_default())
}

/// What boots on psboot's kernel keeps its initramfs: the passphrases, pairings and keys go before.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
pub fn forget() {
    for f in [HANDOFF, COPIED, KEYS] {
        let _ = fs::remove_file(f);
    }
}
