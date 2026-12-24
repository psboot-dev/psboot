//! x86: the kernel's 64-bit EFI handover entry, through which psboot boots it with its initrd in boot_params.
//! Started from its PE entry, the kernel's EFI stub would load the initrd from LoadFile2 and describe it in an
//! INITRD config table, which outlives it, and which kernels kexec'd later read and wipe, over whatever is there by
//! then.
use crate::efi::{le16, le32, pages};
use core::ptr;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Handle, Status};

/// struct boot_params and its setup_header (arch/x86/include/uapi/asm/bootparam.h).
mod bp {
    pub const SIZE: usize = 4096;
    pub const EXT_RAMDISK_IMAGE: usize = 0x0c0;
    pub const EXT_RAMDISK_SIZE: usize = 0x0c4;
    pub const EXT_CMD_LINE_PTR: usize = 0x0c8;
    /// The setup header starts here.
    pub const SETUP_SECTS: usize = 0x1f1;
    /// Its second byte is how far the header goes past HEADER.
    pub const JUMP: usize = 0x200;
    pub const HEADER: usize = 0x202;
    pub const VERSION: usize = 0x206;
    pub const TYPE_OF_LOADER: usize = 0x210;
    pub const RAMDISK_IMAGE: usize = 0x218;
    pub const RAMDISK_SIZE: usize = 0x21c;
    pub const CMD_LINE_PTR: usize = 0x228;
    pub const XLOADFLAGS: usize = 0x236;
    /// The most bytes the kernel takes as its command line, without the NUL.
    pub const CMDLINE_SIZE: usize = 0x238;
    pub const HANDOVER_OFFSET: usize = 0x264;
    /// The most the setup header takes.
    pub const HDR_END: usize = 0x290;

    pub const MAGIC: &[u8; 4] = b"HdrS";
    /// 2.11, which has handover_offset.
    pub const VERSION_HANDOVER: u16 = 0x20b;
    pub const XLF_EFI_HANDOVER_64: u16 = 1 << 3;
    /// The 64-bit entry is this far past the 32-bit one, at handover_offset.
    pub const HANDOVER_64: usize = 0x200;
    pub const LOADER_UNDEFINED: u8 = 0xff;
}

/// Where the kernel's 64-bit EFI handover entry is from its image's start.
pub fn entry(linux: &[u8]) -> Option<usize> {
    let ok = linux.get(bp::HEADER..bp::HEADER + 4) == Some(bp::MAGIC)
        && le16(linux, bp::VERSION)? >= bp::VERSION_HANDOVER
        && le16(linux, bp::XLOADFLAGS)? & bp::XLF_EFI_HANDOVER_64 != 0;
    let off = le32(linux, bp::HANDOVER_OFFSET).filter(|&o| ok && o != 0)?;
    Some((*linux.get(bp::SETUP_SECTS)? as usize + 1) * 512 + off as usize + bp::HANDOVER_64)
}

/// `w` up to its NUL in `out` as UTF-8 with a NUL, as the kernel's efi_convert_cmdline: an unpaired surrogate is
/// U+FFFD, and what does not fit is cut at its last space outside quotes.
fn encode(w: &[u16], out: &mut [u8]) {
    let (mut n, mut space, mut quoted) = (0, 0, false);
    let max = out.len() - 1;
    for c in char::decode_utf16(w.iter().copied().take_while(|&c| c != 0)) {
        let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        quoted ^= c == '"';
        if !quoted && c.is_ascii_whitespace() {
            space = n;
        }
        if n + c.len_utf8() > max {
            n = space;
            break;
        }
        n += c.encode_utf8(&mut out[n..]).len();
    }
    out[n] = 0;
}

/// Starts the kernel at `entry` with boot_params: its setup header, the command line, `initrd`.
pub unsafe fn boot(
    bs: &BootServices,
    kernel: Handle,
    st: *const SystemTable,
    kli: &LoadedImageProtocol,
    linux: &[u8],
    entry: usize,
    initrd: &[u8],
) -> Result<Status, Status> {
    unsafe {
        let p = pages(bs, bp::SIZE)?;
        ptr::write_bytes(p, 0, bp::SIZE);
        let end = (bp::HEADER + linux[bp::JUMP + 1] as usize).min(bp::HDR_END);
        ptr::copy_nonoverlapping(linux.as_ptr().add(bp::SETUP_SECTS), p.add(bp::SETUP_SECTS), end - bp::SETUP_SECTS);
        *p.add(bp::TYPE_OF_LOADER) = bp::LOADER_UNDEFINED;
        let set = |lo: usize, hi: usize, v: u64| {
            ptr::write_unaligned(p.add(lo) as *mut u32, v as u32);
            ptr::write_unaligned(p.add(hi) as *mut u32, (v >> 32) as u32);
        };
        let w = match kli.load_options.is_null() {
            true => &[][..],
            false => core::slice::from_raw_parts(kli.load_options as *const u16, kli.load_options_size as usize / 2),
        };
        // UTF-8 takes at most three bytes for a unit of UTF-16.
        let max = (3 * w.len()).min(le32(linux, bp::CMDLINE_SIZE).unwrap_or(0) as usize);
        let cmdline = core::slice::from_raw_parts_mut(pages(bs, max + 1)?, max + 1);
        encode(w, cmdline);
        set(bp::CMD_LINE_PTR, bp::EXT_CMD_LINE_PTR, cmdline.as_ptr() as u64);
        if !initrd.is_empty() {
            set(bp::RAMDISK_IMAGE, bp::EXT_RAMDISK_IMAGE, initrd.as_ptr() as u64);
            set(bp::RAMDISK_SIZE, bp::EXT_RAMDISK_SIZE, initrd.len() as u64);
        }
        let f: unsafe extern "sysv64" fn(Handle, *const SystemTable, *mut u8) =
            core::mem::transmute(kli.image_base as usize + entry);
        f(kernel, st, p);
        Err(Status::LOAD_ERROR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_as_the_kernel_converts_it() {
        let line = |w: &[u16], max: usize| {
            let mut out = vec![0xff; max + 1];
            encode(w, &mut out);
            out.truncate(out.iter().position(|&b| b == 0).unwrap());
            String::from_utf8(out).unwrap()
        };
        let whole = |s: &str| {
            let w: Vec<u16> = s.encode_utf16().chain([0, b'x' as u16]).collect();
            line(&w, 3 * w.len())
        };
        for s in ["", "root=LABEL=os rw quiet", "root=LABEL=저장소 a=\"é ü\"", "\u{ffff}\u{ffff}", "a=😺😺"] {
            assert_eq!(whole(s), s);
        }
        let (high, low, a) = (0xd83d, 0xde3a, b'a' as u16);
        assert_eq!(line(&[high, a, low, a, high], 20), "\u{fffd}a\u{fffd}a\u{fffd}");
        // Cut at a space outside quotes, never in a character.
        let w: Vec<u16> = "a=1 b=\"2 3\" c=é".encode_utf16().collect();
        assert_eq!(line(&w, 16), "a=1 b=\"2 3\" c=é");
        assert_eq!(line(&w, 15), "a=1 b=\"2 3\"");
        assert_eq!(line(&w, 11), "a=1 b=\"2 3\"");
        assert_eq!(line(&w, 10), "a=1");
        assert_eq!(line(&w, 2), "");
    }
}
