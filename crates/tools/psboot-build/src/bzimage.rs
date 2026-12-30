//! The release a kernel's own header gives.

/// In the header (Documentation/arch/x86/boot.rst).
const MAGIC: usize = 0x202;
/// Where the kernel's version is, less 0x200: "<release> (<who built it>) #1 ...".
const KERNEL_VERSION: usize = 0x20e;

/// The release of the bzImage `kernel`; None for any other kernel.
pub fn release(kernel: &[u8]) -> Option<&str> {
    kernel.get(MAGIC..).filter(|k| k.starts_with(b"HdrS"))?;
    let at = u16::from_le_bytes(kernel.get(KERNEL_VERSION..KERNEL_VERSION + 2)?.try_into().ok()?);
    let text = kernel.get(at as usize + 0x200..).filter(|_| at != 0)?;
    let end = text.iter().position(|b| matches!(b, 0 | b' '))?;
    std::str::from_utf8(&text[..end]).ok().filter(|r| !r.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kernels_release() {
        let mut k = vec![0xaa; 4 * 512];
        assert_eq!(release(&k), None);
        k[MAGIC..MAGIC + 4].copy_from_slice(b"HdrS");
        k[KERNEL_VERSION..KERNEL_VERSION + 2].fill(0);
        assert_eq!(release(&k), None);
        k[KERNEL_VERSION..KERNEL_VERSION + 2].copy_from_slice(&0x100u16.to_le_bytes());
        k[0x300..0x30f].copy_from_slice(b"7.0.1-ps5 (a@b)");
        assert_eq!(release(&k), Some("7.0.1-ps5"));
        assert_eq!(release(&k[..0x304]), None);
        assert_eq!(release(b"MZ"), None);
    }
}
