//! Whether this is a virtual machine, and one whose host is not to be trusted, as systemd-boot tells.
#[cfg(target_arch = "x86_64")]
use psboot_ticks::cpuid;

/// CPUID's hypervisor bit; systemd-boot asks SMBIOS too.
#[cfg(target_arch = "x86_64")]
pub fn cpu_says() -> bool {
    cpuid(1).ecx & 1 << 31 != 0
}

/// systemd-boot trusts arm64's counter everywhere.
#[cfg(target_arch = "aarch64")]
pub fn cpu_says() -> bool {
    false
}

/// A confidential one: SEV, TDX, or either under Hyper-V, which hides the CPU's own word for it.
#[cfg(target_arch = "x86_64")]
pub fn confidential() -> bool {
    const HYPERV: u32 = 0x4000_0000;
    const AMD: u32 = 0x8000_0000;
    const SEV: u32 = 0x8000_001f;
    const SEV_STATUS: u32 = 0xc001_0131;
    let hyperv = |kind| {
        let l = cpuid(HYPERV);
        (HYPERV + 5..=0x4000_ffff).contains(&l.eax)
            && text([l.ebx, l.ecx, l.edx]) == *b"Microsoft Hv"
            // Isolated, and not the one that manages the others.
            && cpuid(HYPERV + 3).ebx & (1 << 22 | 1 << 12) == 1 << 22
            && cpuid(HYPERV + 0xc).ebx & 0xf == kind
    };
    let vendor = |leaf| {
        let l = cpuid(leaf);
        text([l.ebx, l.edx, l.ecx])
    };
    let sev = || match cpuid(SEV).eax & 1 << 1 {
        0 => hyperv(2),
        _ => {
            let on: u32;
            unsafe { core::arch::asm!("rdmsr", in("ecx") SEV_STATUS, out("eax") on, out("edx") _) };
            on & 0b111 != 0
        }
    };
    cpu_says()
        && match &vendor(0) {
            b"AuthenticAMD" => cpuid(AMD).eax >= SEV && sev(),
            b"GenuineIntel" => vendor(0x21) == *b"IntelTDX    " || hyperv(3),
            _ => false,
        }
}

#[cfg(target_arch = "aarch64")]
pub fn confidential() -> bool {
    false
}

#[cfg(target_arch = "x86_64")]
fn text(words: [u32; 3]) -> [u8; 12] {
    let mut t = [0; 12];
    t.chunks_exact_mut(4).zip(words).for_each(|(t, w)| t.copy_from_slice(&w.to_le_bytes()));
    t
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    #[test]
    fn a_vendor() {
        assert_eq!(super::text([0x756e_6547, 0x4965_6e69, 0x6c65_746e]), *b"GenuineIntel");
    }
}
