//! The names convert gives the old install's directories.

/// The directories at the top of the root where convert keeps the old ostree or composefs install until `--finish`.
/// Roots that are half way through a conversion have them, so the names stay as they are.
pub const OLD_OSTREE: &str = "ps5-ostree";
pub const OLD_COMPOSEFS: &str = "ps5-composefs";

/// The directories that convert moves the old install into before it renames them to [`OLD_OSTREE`] or
/// [`OLD_COMPOSEFS`].
pub const MOVING_OSTREE: &str = "ps5-ostree.tmp";
pub const MOVING_COMPOSEFS: &str = "ps5-composefs.tmp";
