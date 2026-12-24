//! The PS5 installer's values. The method uses them on every platform because the method contract has no way yet
//! for METHOD_PLATFORM to give them.

/// The environment the method's tools need on the PS5. bootctl checks the ESP's partition type with libblkid, and
/// libblkid cannot read the M.2 SSD's partition table.
pub const ENV: [(&str, &str); 1] = [("SYSTEMD_RELAX_ESP_CHECKS", "1")];

/// The directories at the top of the root where convert keeps the old ostree or composefs install until `--finish`.
/// Roots that are half way through a conversion have them, so the names stay as they are.
pub const OLD_OSTREE: &str = "ps5-ostree";
pub const OLD_COMPOSEFS: &str = "ps5-composefs";

/// The directories that convert moves the old install into before it renames them to [`OLD_OSTREE`] or
/// [`OLD_COMPOSEFS`].
pub const MOVING_OSTREE: &str = "ps5-ostree.tmp";
pub const MOVING_COMPOSEFS: &str = "ps5-composefs.tmp";
