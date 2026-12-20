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
    CONNECTIONS, KEYS, MNT, MNT_C, SCRATCH, SHARE, THEME, boolean, debug, efivarfs, hush_by_default, hushed, is_loud,
    kernel_cmdline, kernel_option, level, listen, log, loud, meminfo, name, open_file, read_all, read_file, read_text,
    room, say, say_debug, set_kernel_cmdline, set_level, set_name, wipe, wipe_text,
};

use psboot_rt::{EFIVARS, option_in, text};

use std::io;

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
