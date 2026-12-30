//! EFI variables through efivarfs, by their efivarfs names (`<name>-<guid>`), and the text ones of systemd's
//! Boot Loader Interface.
use psboot_chain::load;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The Boot Loader Interface's vendor GUID.
pub const LOADER: &str = "4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";
/// EFI_GLOBAL_VARIABLE.
pub const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
/// EFI_IMAGE_SECURITY_DATABASE_GUID: db, dbx.
pub const SECURITY_DB: &str = "d719b2cb-3d3a-4596-a3bc-dad00e67656f";
/// SHIM_LOCK_GUID: shim's own variables, the MOK lists and SbatLevel.
pub const SHIM: &str = "605dab50-e046-4300-abb6-3dd810dd8b23";
/// psboot's own vendor GUID, PsbootChain's too.
pub const PSBOOT: &str = psboot_chain::GUID;
/// Words for psboot's next boot only, as its command line takes them: text as the Boot Loader Interface's,
/// removed when read.
pub const OPTIONS_ONE_SHOT: &str = "PsbootOptionsOneShot";
/// Non-volatile, for boot and runtime services.
pub const NV_BS_RT: u32 = 7;

pub fn path(name: &str) -> PathBuf {
    Path::new(crate::text(crate::EFIVARS)).join(name)
}

/// A variable's efivarfs name.
pub fn name(name: &str, guid: &str) -> String {
    format!("{name}-{guid}")
}

/// A Boot Loader Interface variable's efivarfs name.
pub fn loader(name: &str) -> String {
    self::name(name, LOADER)
}

/// Whether there are EFI variables, efivarfs mounted.
pub fn there() -> bool {
    if !Path::new("/sys/firmware/efi").exists() {
        return false;
    }
    crate::efivarfs();
    true
}

/// Whether the firmware enforces Secure Boot: it is on, and not in setup mode. On EFI, variables that cannot be
/// read at all (no efivarfs), or a SecureBoot variable that is there but does not read, count as on.
pub fn secure_boot() -> bool {
    if !there() {
        return false;
    }
    secure_boot_in(Path::new(crate::text(crate::EFIVARS)))
}

fn secure_boot_in(vars: &Path) -> bool {
    if !fs::read_dir(vars).is_ok_and(|mut d| d.next().is_some()) {
        return true;
    }
    let read = |n| fs::read(vars.join(name(n, GLOBAL)));
    enforced(secure_boot_byte(read("SecureBoot")), read("SetupMode").ok().and_then(|v| v.get(4).copied()))
}

fn secure_boot_byte(read: io::Result<Vec<u8>>) -> Option<u8> {
    match read {
        Ok(v) => Some(v.get(4).copied().unwrap_or(1)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(1),
    }
}

fn enforced(secure_boot: Option<u8>, setup_mode: Option<u8>) -> bool {
    secure_boot == Some(1) && setup_mode != Some(1)
}

/// The value of the variable that is efivarfs' file `path`, past its attributes.
pub fn value(path: &Path) -> Option<Vec<u8>> {
    Some(fs::read(path).ok()?.get(4..)?.to_vec())
}

/// A Boot Loader Interface variable's text.
pub fn text(name: &str) -> Option<String> {
    text_of(&loader(name))
}

/// The text of the variable with efivarfs name `var`.
pub fn text_of(var: &str) -> Option<String> {
    decode(&fs::read(path(var)).ok()?)
}

/// The firmware's boot options: the number of each Boot####, BootOrder's first in its order, and its variable.
pub fn boots() -> Vec<(u16, PathBuf)> {
    let all = fs::read_dir(path("")).into_iter().flatten().flatten();
    let mut all: Vec<_> = all.filter_map(|e| Some((boot(e.file_name().to_str()?)?, e.path()))).collect();
    let order = order();
    all.sort_by_key(|b| (order.iter().position(|n| *n == b.0).unwrap_or(order.len()), b.0));
    all
}

/// The number of a boot option's variable: `Boot0001-<GLOBAL>`.
fn boot(name: &str) -> Option<u16> {
    let hex = name.strip_prefix("Boot")?.strip_suffix(GLOBAL)?.strip_suffix('-')?;
    u16::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 4)
}

/// BootOrder.
pub fn order() -> Vec<u16> {
    let order = value(&path(&name("BootOrder", GLOBAL))).unwrap_or_default();
    order.chunks_exact(2).map(|n| u16::from_le_bytes([n[0], n[1]])).collect()
}

/// The lowest number that none of `boots` has.
pub fn free(boots: &[(u16, PathBuf)]) -> Option<u16> {
    (0..=u16::MAX).find(|n| !boots.iter().any(|b| b.0 == *n))
}

/// An efivarfs file's text: UTF-16 up to its NUL, after the attributes. None when empty.
pub fn decode(file: &[u8]) -> Option<String> {
    Some(load::text(file.get(4..)?).0).filter(|s| !s.is_empty())
}

/// `words` as the variables hold text: each in UTF-16 with its NUL.
pub fn utf16<'a>(words: impl IntoIterator<Item = &'a str>) -> Vec<u8> {
    words.into_iter().flat_map(load::utf16).collect()
}

/// Sets a Boot Loader Interface variable to `data`, non-volatile, unless it has that already.
pub fn set_loader(name: &str, data: &[u8]) -> io::Result<()> {
    let value = [&NV_BS_RT.to_le_bytes()[..], data].concat();
    let path = path(&loader(name));
    if fs::read(&path).is_ok_and(|v| v == value) {
        return Ok(());
    }
    set(&path, &value)
}

/// One write of attributes and data, as efivarfs wants it; a variable there already may be immutable.
pub fn set(path: &Path, value: &[u8]) -> io::Result<()> {
    let write = || File::options().write(true).create(true).truncate(false).open(path)?.write(value).map(|_| ());
    match write() {
        Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
            mutable(path)?;
            write()
        }
        r => r,
    }
}

/// Removes a variable; one that is not there is as asked.
pub fn unset(path: &Path) -> io::Result<()> {
    match mutable(path).and_then(|()| fs::remove_file(path)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// Clears what efivarfs sets on variables not to delete by accident. A file system without such flags has none
/// to clear.
fn mutable(path: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    const IMMUTABLE: libc::c_long = 0x10; // FS_IMMUTABLE_FL
    let f = File::open(path)?;
    let mut flags: libc::c_long = 0;
    if unsafe { libc::ioctl(f.as_raw_fd(), libc::FS_IOC_GETFLAGS, &mut flags) } < 0 {
        let e = io::Error::last_os_error();
        let none = matches!(e.raw_os_error(), Some(libc::ENOTTY | libc::EOPNOTSUPP));
        return if none { Ok(()) } else { Err(e) };
    }
    if flags & IMMUTABLE == 0 {
        return Ok(());
    }
    flags &= !IMMUTABLE;
    if unsafe { libc::ioctl(f.as_raw_fd(), libc::FS_IOC_SETFLAGS, &flags) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn words_as_utf16() {
        assert_eq!(super::utf16(["a", "b"]), b"a\0\0\0b\0\0\0");
        assert_eq!(super::loader("X"), "X-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f");
    }

    #[test]
    fn a_free_number_is_no_variables() {
        let names = [format!("Boot0000-{}", super::GLOBAL), format!("Boot0002-{}", super::GLOBAL)];
        let taken: Vec<_> = names.iter().filter_map(|n| Some((super::boot(n)?, n.into()))).collect();
        assert_eq!(super::free(&taken), Some(1));
        for other in ["BootOrder", "Boot001"].map(|n| super::name(n, super::GLOBAL)) {
            assert_eq!(super::boot(&other), None, "{other}");
        }
        assert_eq!(super::boot("Boot0001-00000000-0000-0000-0000-000000000000"), None);
    }

    #[test]
    fn unset_twice() {
        let var = std::env::temp_dir().join(format!("psboot-efivar-unset-{}", std::process::id()));
        std::fs::write(&var, "x").unwrap();
        assert!(super::unset(&var).is_ok() && !var.exists() && super::unset(&var).is_ok());
        assert!(super::unset(&var.join("\0")).is_err());
    }

    #[test]
    fn secure_boot_is_enforced() {
        assert!(super::enforced(Some(1), Some(0)) && super::enforced(Some(1), None));
        assert!(
            !super::enforced(Some(1), Some(1)) && !super::enforced(Some(0), Some(0)) && !super::enforced(None, None)
        );
    }

    #[test]
    fn a_secure_boot_variable_that_does_not_read_is_on() {
        use std::io::{Error, ErrorKind};
        let byte = super::secure_boot_byte;
        assert_eq!(byte(Err(Error::from(ErrorKind::NotFound))), None);
        assert_eq!(byte(Err(Error::from(ErrorKind::PermissionDenied))), Some(1));
        assert_eq!(byte(Err(Error::other("EIO"))), Some(1));
        assert_eq!(byte(Ok(vec![6, 0, 0, 0])), Some(1));
        assert_eq!(byte(Ok(vec![6, 0, 0, 0, 0])), Some(0));
    }

    #[test]
    fn efi_variables_that_cannot_be_read_lock() {
        use std::fs;
        let vars = std::env::temp_dir().join(format!("psboot-efivars-{}", std::process::id()));
        let _ = fs::remove_dir_all(&vars);
        assert!(super::secure_boot_in(&vars));
        fs::create_dir_all(&vars).unwrap();
        assert!(super::secure_boot_in(&vars));
        let var = |n: &str, v: u8| fs::write(vars.join(super::name(n, super::GLOBAL)), [6, 0, 0, 0, v]).unwrap();
        var("BootOrder", 0);
        assert!(!super::secure_boot_in(&vars));
        var("SecureBoot", 1);
        assert!(super::secure_boot_in(&vars));
        var("SetupMode", 1);
        assert!(!super::secure_boot_in(&vars));
        fs::remove_dir_all(&vars).unwrap();
    }
}
