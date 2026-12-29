//! Where the BIOS put PCI devices past what the page tables map: 64-bit BARs, as high as the CPU's addresses go.
use core::arch::asm;

/// How many GiBs of them [`far`] finds.
pub const FAR: usize = 8;

/// An address in each GiB above the first 4 that a BAR starts in, then zeros. The buses are bus 0 and those behind
/// its bridges, as U-Boot looks. `read` reads a register of the configuration space by its CONFIG_ADDRESS.
fn find(read: impl Fn(u32) -> u32) -> [u64; FAR] {
    let (mut found, mut n) = ([0; FAR], 0);
    let (mut bus, mut last) = (0, 0);
    while bus <= last {
        for slot in 0..32 {
            for f in 0..8 {
                let at = 1 << 31 | bus << 16 | slot << 11 | f << 8;
                let there = read(at) as u16 != 0xffff;
                let kind = if there { read(at + 0xc) >> 16 } else { 0 };
                let bars = match kind & 0x7f {
                    _ if !there => 0,
                    0 => 6,
                    1 => {
                        last = last.max(read(at + 0x18) >> 16 & 0xff);
                        2
                    }
                    _ => 0,
                };
                let mut i = 0;
                while i < bars {
                    let bar = |i: u32| read(at + 0x10 + i * 4) as u64;
                    let lo = bar(i);
                    i += 1;
                    // Memory, 64-bit: the next BAR is its upper half.
                    if lo & 7 == 4 {
                        let a = bar(i) << 32 | lo & !0xf;
                        i += 1;
                        if a >> 32 != 0 && n < FAR && !found.iter().any(|&b| b >> 30 == a >> 30) {
                            found[n] = a;
                            n += 1;
                        }
                    }
                }
                if f == 0 && kind & 0x80 == 0 {
                    break;
                }
            }
        }
        bus += 1;
    }
    found
}

/// For [`crate::Platform::far`], on a PC.
pub fn far() -> [u64; FAR] {
    find(|at| unsafe {
        let v: u32;
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") at, options(nomem, nostack));
        asm!("in eax, dx", out("eax") v, in("dx") 0xcfcu16, options(nomem, nostack));
        v
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_above_4_gib() {
        const NVME: u64 = 0x3800_0000_0000;
        let at = |bus: u32, slot: u32, f: u32, reg: u32| 1 << 31 | bus << 16 | slot << 11 | f << 8 | reg;
        let regs = [
            // A bridge to buses 1 to 2, of several functions.
            (at(0, 1, 0, 0), 0x1234_8086),
            (at(0, 1, 0, 0xc), 0x81 << 16),
            (at(0, 1, 0, 0x18), 0x0002_0100),
            // A 32-bit BAR whose neighbour looks like an upper half, then a 64-bit one below 4 GiB.
            (at(0, 1, 3, 0), 0x1234_8086),
            (at(0, 1, 3, 0x10), 0xf000_0000),
            (at(0, 1, 3, 0x14), 0x0000_0004),
            (at(0, 1, 3, 0x18), 0),
            // Not looked at: slot 2 has one function.
            (at(0, 2, 0, 0), 0x1234_8086),
            (at(0, 2, 1, 0), 0x1234_8086),
            (at(0, 2, 1, 0x10), 4),
            (at(0, 2, 1, 0x14), 0x99),
            (at(2, 0, 0, 0), 0x0010_1b36),
            (at(2, 0, 0, 0x10), NVME as u32 | 4),
            (at(2, 0, 0, 0x14), (NVME >> 32) as u32),
            // The same GiB, then another.
            (at(2, 0, 0, 0x18), 0x10_000c),
            (at(2, 0, 0, 0x1c), (NVME >> 32) as u32),
            (at(2, 0, 0, 0x20), 0x4000_0004),
            (at(2, 0, 0, 0x24), (NVME >> 32) as u32),
            // No bridge leads there.
            (at(3, 0, 0, 0), 0x1234_8086),
            (at(3, 0, 0, 0x10), 4),
            (at(3, 0, 0, 0x14), 0x77),
        ];
        let read = |a: u32| {
            let id = regs.iter().any(|&(r, _)| r == a & !0xff);
            regs.iter().find(|r| r.0 == a).map_or(if id { 0 } else { !0 }, |r| r.1)
        };
        assert_eq!(find(read), [NVME, NVME + (1 << 30), 0, 0, 0, 0, 0, 0]);
    }
}
