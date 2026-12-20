//! A kexec boot loader's parts that know no platform: roots, their BLS entries, kexec.
pub mod bls;
pub mod chid;
pub mod config;
pub mod cpio;
pub mod devicetree;
pub mod disk;
pub mod efivar;
pub mod extras;
pub mod firmware;
pub mod fslayout;
pub mod home;
pub mod icon;
pub mod image;
pub mod kernel_bundle;
pub mod kexec;
pub mod modules;
pub mod rooted;
pub mod seed;
pub mod tpm;
pub mod uki;

pub use psboot_formats::fdt;
pub use psboot_rt::{
    boolean, debug, hush_by_default, hushed, is_loud, kernel_cmdline, kernel_option, level, listen, log, loud, name,
    say, say_debug, set_kernel_cmdline, set_level, set_name, wipe, wipe_text,
};

use psboot_rt::option_in;

use std::ffi::CStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Where a root is mounted while it is looked at.
pub const MNT_C: &CStr = c"/mnt";
/// [`MNT_C`] as text.
pub const MNT: &str = text(MNT_C);

/// Where psboot writes the files it boots: kernels and initrds split out of UKIs, a uki-url's image, joined initrds.
pub const SCRATCH: &str = "/tmp/psboot";

/// Where efivarfs is.
pub(crate) const EFIVARS: &CStr = c"/sys/firmware/efi/efivars";

/// A mount point as text: each is named once, as mount(2) takes it.
pub(crate) const fn text(at: &CStr) -> &str {
    match at.to_str() {
        Ok(s) => s,
        Err(_) => panic!("a mount point that is not text"),
    }
}

/// Where themes and icon packs are, from the initramfs, plugins or psboot's directory ([`home`]).
pub const SHARE: &str = "usr/share/psboot";

/// What psboot's directory gives psboot, copied by the plugins' loader (psboot-psb): the theme's name, Bluetooth
/// pairings and Wi-Fi networks, the keys the remote shell lets in.
pub const THEME: &str = "/etc/psboot/theme";
pub const CONNECTIONS: &str = "/etc/psboot/connection.json";
pub const KEYS: &str = "/etc/psboot/authorized_keys";

/// The last `psboot.<key>=` on [`cmdline`].
pub fn option(key: &str) -> Option<String> {
    option_in(&cmdline(), key)
}

/// The kernel command line (PSBOOT_CMDLINE stands in for it in tests), then the words of psboot's config,
/// then PsbootOptionsOneShot's psboot ones. Locked down the kernel's come last, so they win: the others are not
/// signed.
pub fn cmdline() -> String {
    let other = [config::words(), config::once_words()].concat().join(" ");
    let words = if kexec::locked_down() { [other, kernel_cmdline()] } else { [kernel_cmdline(), other] };
    words.join(" ").trim().to_string()
}

/// A regular file opened to read: a link on a disk may lead to a FIFO or a device, which is an error, not a wait.
pub fn open_file(path: &Path, flags: i32) -> io::Result<File> {
    let f = File::options().read(true).custom_flags(flags | libc::O_NONBLOCK | libc::O_CLOEXEC).open(path)?;
    if f.metadata()?.is_file() { Ok(f) } else { Err(io::Error::other("not a regular file")) }
}

/// All that `r` gives; an error past `cap` bytes.
pub fn read_all(r: impl Read, cap: u64) -> io::Result<Vec<u8>> {
    let mut b = vec![];
    if r.take(cap.saturating_add(1)).read_to_end(&mut b)? as u64 > cap {
        return Err(io::Error::other(format!("more than {cap} bytes")));
    }
    Ok(b)
}

/// Every zstd frame of `b`, as zstd -d gives them; an error past `cap` bytes. A frame's checksum is not checked.
pub fn unzstd(mut b: &[u8], cap: u64) -> io::Result<Vec<u8>> {
    use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
    let mut out = vec![];
    while !b.is_empty() {
        match ruzstd::decoding::StreamingDecoder::new(&mut b) {
            Ok(frame) => out.extend(read_all(frame, cap - out.len() as u64)?),
            Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame { length, .. })) => {
                b = b.get(length as usize..).ok_or(io::ErrorKind::UnexpectedEof)?
            }
            Err(e) => return Err(io::Error::other(e)),
        }
    }
    Ok(out)
}

/// A small file of a disk that is not trusted: a regular file, not a link, of at most `cap` bytes.
pub fn read_file(path: impl AsRef<Path>, cap: u64) -> io::Result<Vec<u8>> {
    read_all(open_file(path.as_ref(), libc::O_NOFOLLOW)?, cap)
}

pub fn read_text(path: impl AsRef<Path>, cap: u64) -> io::Result<String> {
    String::from_utf8(read_file(path, cap)?).map_err(io::Error::other)
}

/// A /proc/meminfo value ("MemAvailable") in bytes.
pub fn meminfo(key: &str) -> Option<u64> {
    let s = fs::read_to_string("/proc/meminfo").ok()?;
    let kb =
        s.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok());
    Some(kb? << 10)
}

/// What unpacking (a plugin, a kernel) may come to: half the memory that is free.
pub fn room() -> u64 {
    meminfo("MemAvailable").map_or(512 << 20, |m| m / 2)
}

/// Mounts efivarfs, unless it is (it has variables).
pub fn efivarfs() {
    if fs::read_dir(text(EFIVARS)).is_ok_and(|mut d| d.next().is_some()) {
        return;
    }
    let _ = disk::sys_mount(Some(c"efivarfs"), EFIVARS, Some(c"efivarfs"), 0, None);
}
