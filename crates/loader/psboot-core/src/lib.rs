//! A kexec boot loader's parts that know no platform: roots, their BLS entries, kexec.
pub mod bls;
pub mod chid;
pub mod config;
pub mod cpio;
pub mod devicetree;
pub mod disk;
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
pub mod version;

use psboot_rt::{given_cmdline, kernel_cmdline, option_in, read_all, switch_in};

use std::io;

/// The last `psboot.<key>=` on [`cmdline`].
pub fn option(key: &str) -> Option<String> {
    option_in(&cmdline(), key)
}

/// What the last on/off `psboot.<key>` on [`cmdline`] says ([`psboot_rt::switch`]).
pub fn switch(key: &str) -> Option<bool> {
    switch_in(&cmdline(), key)
}

/// The kernel command line (PSBOOT_CMDLINE stands in for it in tests, but not locked down), then the words of psboot's config,
/// then PsbootOptionsOneShot's psboot ones. Locked down the kernel's come last, so they win: the others are not
/// signed.
pub fn cmdline() -> String {
    let other = [config::words(), config::once_words()].concat().join(" ");
    let words = if kexec::locked_down() { [other, given_cmdline()] } else { [kernel_cmdline(), other] };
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
