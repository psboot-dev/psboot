//! A terminal's font and size.
use std::fs::File;
use std::os::fd::AsRawFd;

const KDFONTOP: libc::Ioctl = 0x4b72;
const KD_FONT_OP_SET_DEFAULT: u32 = 2;

#[repr(C)]
struct FontOp {
    op: u32,
    flags: u32,
    width: u32,
    height: u32,
    charcount: u32,
    data: *const u8,
}

/// A font that reads on a TV, when the kernel has it.
pub(crate) fn big_font(tty: &File) {
    let data = c"TER16x32".as_ptr().cast();
    let op = FontOp { op: KD_FONT_OP_SET_DEFAULT, flags: 0, width: 0, height: 0, charcount: 0, data };
    unsafe { libc::ioctl(tty.as_raw_fd(), KDFONTOP, &op) };
}

pub(crate) fn size(tty: &File) -> (usize, usize) {
    let mut w: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCGWINSZ, &mut w) } != 0 || w.ws_row == 0 {
        return (25, 80);
    }
    (w.ws_row as usize, w.ws_col as usize)
}
