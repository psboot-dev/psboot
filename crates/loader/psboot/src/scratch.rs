//! Where psboot keeps what it makes as it runs, in its initramfs' memory. Each is one feature's.

/// In [`psboot_rt::SCRATCH`]: a UKI's copy, and one fetched.
pub const UKI: &str = "uki.efi";
#[cfg(feature = "net")]
pub const UKI_URL: &str = "uki-url.efi";
/// There too: the kernel and the initrd kexec loads, and the kernel's copy Secure Boot's checks passed.
pub const KERNEL: &str = "staged-kernel";
pub const INITRD: &str = "staged-initrd";
/// The entry's initrd with what makes `psboot.mkdir=`'s directories.
pub const MKDIR: &str = "mkdir-initrd";
pub const CHECKED: &str = "checked-kernel";
/// The UKI's initrd with what is beside it, and the archive [`MKDIR`] ends with.
pub const EXTRAS: &str = "initrd-extras";
pub const MKDIR_ARCHIVE: &str = "mkdir.cpio";
/// The copies measured of what a plugin hands over: a UKI, and each initrd, its number after this.
#[cfg(feature = "plugins")]
pub const PLUGIN_UKI: &str = "plugin.efi";
#[cfg(feature = "plugins")]
pub const PLUGIN_MORE: &str = "plugin-initrd-";
/// The copy measured of an initrd that boots on psboot's kernel.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
pub const SWITCHED: &str = "staged-switch";
/// The directory there for a UKI's parts once it is checked whole. Nothing else may write to it: its kernel is not
/// checked again.
pub const SIGNED: &str = "signed";

/// The menu was shown before, by this initramfs.
pub const AGAIN: &str = "/tmp/psboot-again";
/// The Secure Boot keys named "auto" had their one try at being enrolled, by this initramfs.
pub const ENROLLING: &str = "/tmp/psboot-enrolling";
/// An empty initramfs.
pub const NO_INITRD: &str = "/tmp/psboot-no-initrd";
pub const TYPED_INITRDS: &str = "/tmp/psboot-typed-initrds";
/// The root the menu starts on, mounted for its loader.conf.
pub const LOADER: &str = "/tmp/psboot-loader";
/// The partition psboot was started from, for its cache.
pub const CACHE: &str = "/run/psboot-cache";
/// Under U-Boot, the entry's initrd with what saves its EFI variables.
#[cfg(feature = "uefi")]
pub const EFI: &str = "/tmp/psboot-efi";
/// What a plugin hands over to boot: a unified kernel image's parts, several initrds as one.
#[cfg(feature = "plugins")]
pub const PLUGIN: &str = "/tmp/psboot-plugin";
#[cfg(feature = "plugins")]
pub const PLUGIN_INITRD: &str = "/tmp/psboot-plugin-initrd";
#[cfg(feature = "plugins")]
pub const PLUGIN_MOUNTS: &str = "/run/psboot-plugins";
/// Image stores "Install from bootc" and "Try Linux" read, mounted read-only.
#[cfg(any(feature = "install", feature = "live"))]
pub const STORES: &str = "/run/psboot-stores";
/// What is tried without installing: the image's kernel and the initrd made for it.
#[cfg(any(feature = "install", feature = "live"))]
pub const LIVE: &str = "/tmp/psboot-live";
/// The network's entries, and an address typed in the menu: what it brought, and brings until it is whole.
#[cfg(feature = "net")]
pub const NET: &str = "/run/psboot-net";
#[cfg(feature = "net")]
pub const NET_FETCHING: &str = "/run/psboot-net-fetching";
#[cfg(feature = "net")]
pub const NET_TYPED: &str = "/run/psboot-net-typed";
#[cfg(feature = "net")]
pub const NET_TYPING: &str = "/run/psboot-net-typing";
/// A list of entries a plugin fetches.
#[cfg(feature = "net")]
pub const NET_LIST: &str = "/run/psboot-list";
/// wpa_supplicant's configuration, and the start of psboot's end of its control sockets.
#[cfg(feature = "wifi")]
pub const WIFI_CONF: &str = "/run/psboot-wifi.conf";
#[cfg(feature = "wifi")]
pub const WPA_CLIENT: &str = "/run/psboot-wpa-";
/// An initrd that boots on psboot's kernel, unpacked: on the file system of /, which its files then move over.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
pub const SWITCH: &str = "/psboot-switch";
/// The remote shell's host key and the keys it lets in.
#[cfg(feature = "remote")]
pub const REMOTE: &str = "/run/psboot-remote";
/// The control groups, mounted for the remote shell's own.
#[cfg(feature = "remote")]
pub const REMOTE_GROUPS: &str = "/run/psboot-remote-groups";
