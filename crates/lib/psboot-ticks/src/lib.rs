//! The CPU's counter and its rate, for programs that run on the firmware: psboot-stub and its menu.
#![cfg_attr(not(test), no_std)]

#[cfg(target_arch = "x86_64")]
pub fn ticks() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

#[cfg(target_arch = "aarch64")]
pub fn ticks() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mrs {}, cntvct_el0", out(reg) v) };
    v
}

/// The counter's rate, from the CPU or else a millisecond's `stall`, which takes microseconds.
pub fn hz(stall: impl FnOnce(usize)) -> u64 {
    match said() {
        0 => {
            let t = ticks();
            stall(1000);
            ticks().saturating_sub(t) * 1000
        }
        hz => hz,
    }
}

/// The TSC's rate from CPUID's leaf 0x15 (Intel's only), else 0.
#[cfg(target_arch = "x86_64")]
fn said() -> u64 {
    let l0 = cpuid(0);
    if l0.eax < 0x15 || [l0.ebx, l0.edx, l0.ecx] != [0x756e_6547, 0x4965_6e69, 0x6c65_746e] {
        return 0;
    }
    let l = cpuid(0x15);
    let (den, num) = (l.eax as u64, l.ebx as u64);
    if den == 0 || num == 0 {
        return 0;
    }
    let crystal = match l.ecx as u64 {
        0 if l0.eax >= 0x16 => (cpuid(0x16).eax as u64) * 1_000_000 * den / num,
        c => c,
    };
    crystal * num / den
}

#[cfg(target_arch = "aarch64")]
fn said() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mrs {}, cntfrq_el0", out(reg) v) };
    v
}

/// Safe in newer Rust, unsafe down to rust-version.
#[cfg(target_arch = "x86_64")]
#[allow(unused_unsafe)]
pub fn cpuid(leaf: u32) -> core::arch::x86_64::CpuidResult {
    unsafe { core::arch::x86_64::__cpuid(leaf) }
}
