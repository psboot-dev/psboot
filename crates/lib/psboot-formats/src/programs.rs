//! The EFI programs systemd-boot offers without an entry file: their ids, and their files by their paths from the top.
use crate::bls::ARCH;
use alloc::format;
use alloc::string::String;

/// macOS' loader.
pub const OSX: &str = "auto-osx";
/// The EFI shell beside the boot loader, [`shell`].
pub const SHELL: &str = "auto-efi-shell";
/// The loader for removable media beside it, [`removable`], when it is [`another`].
pub const REMOVABLE: &str = "auto-efi-default";

/// Their titles and icons in the menu.
pub fn shown(id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        OSX => Some(("macOS", "macos")),
        SHELL => Some(("EFI Shell", "efi-shell")),
        REMOVABLE => Some(("EFI Default Loader", "disk")),
        _ => None,
    }
}

pub fn shell() -> String {
    format!("shell{ARCH}.efi")
}

pub fn removable() -> String {
    format!("EFI/BOOT/BOOT{ARCH}.efi")
}

/// Windows' loader, whatever the case.
const WINDOWS: &str = "EFI/Microsoft/Boot/bootmgfw.efi";

/// Whether `path` is one that psboot has an entry for where it is to have one.
pub fn found(path: &str) -> bool {
    let path = path.trim_start_matches('/');
    [WINDOWS, &shell(), &removable()].iter().any(|p| path.eq_ignore_ascii_case(p))
}

/// Whether [`removable`] is neither what `started` psboot, by its paths as the firmware names them, nor psboot itself,
/// nor shim before it.
pub fn another<'a>(started: impl IntoIterator<Item = &'a str>, is_psboot: impl Fn(&str) -> bool) -> bool {
    let plain = |p: &str| p.replace('\\', "/").trim_start_matches('/').to_lowercase();
    let file = removable();
    !started.into_iter().any(|s| plain(s) == plain(&file))
        && !is_psboot(&file)
        && !is_psboot(&format!("EFI/BOOT/grub{ARCH}.efi"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_loader_for_removable_media() {
        let upper = format!("\\EFI\\BOOT\\BOOT{}.EFI", ARCH.to_uppercase());
        assert!(another(["\\EFI\\Linux\\psboot.efi"], |_| false) && !another([&upper[..]], |_| false));
        assert!(!another([], |p| p == removable()) && !another([], |p| p.contains("/grub")));
    }
}
