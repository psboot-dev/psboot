//! psboot-install: psboot's own installer, psboot_install with the generic platform, as psboot's "Install from bootc"
//! runs it: into a new partition in a drive's free space, nothing on another partition changed but, on a Mac's disk,
//! the number of those after it, or into a partition a person chose; `partition` runs a partitioning tool; `remove`
//! deletes a system's partition; `update` puts psboot's new boot files on its ESP.
use psboot_install::{GENERIC, GENERIC_COMMANDS, main_with};

fn main() {
    main_with(&GENERIC, &GENERIC_COMMANDS)
}
