//! Roots: finding, mounting and listing them.
use std::fs;
use std::path::Path;

mod entries;
mod look;
mod mount;
mod scan;
mod system;

pub use entries::{Choice, Root, dir_root, name, spec};
pub(crate) use mount::peek_as;
pub use mount::{
    Space, free, fs_root, has_uuid, hibernated, hibernated_for, loop_device, mount, mount_at, mount_ro, mount_top_at,
    on_esp, peek, peek_at, remount_ro_at, remount_rw_at, space, subvolume, umount, unwritable, whole,
};
pub use psboot_formats::bls::System;
pub use scan::{bootable, by_type, by_type_unlisted, find, gpt_auto_root, node, scan};

/// What a root's `dev` names.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// A block device with a file system: mounted, and what counts a boot or keeps a seed is written there.
    Disk,
    /// A directory with entries (fetched from a network, a plugin's): bound, never written.
    Dir,
    /// Nothing that is there: a root a plugin named and has not brought.
    Absent,
}

impl Kind {
    pub fn of(dev: &Path) -> Kind {
        match fs::metadata(dev) {
            Ok(m) if m.is_dir() => Kind::Dir,
            Ok(_) => Kind::Disk,
            Err(_) => Kind::Absent,
        }
    }
}
