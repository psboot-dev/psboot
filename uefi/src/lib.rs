//! U-Boot (coreboot64, UEFI) behind a bzImage header. head.s enters with
//! boot_params; main turns them into a coreboot table at CB, copies
//! U-Boot to its TEXT_BASE and leaves page tables and a GDT in RESV, which
//! U-Boot keeps using. A final crate (pc/, or a machine's own) has shim!
//! name its platform.
#![cfg_attr(not(test), no_std)]
#![allow(unsafe_op_in_unsafe_fn, clippy::missing_safety_doc)]

use core::arch::{asm, x86_64::__cpuid};
use core::ptr;
use paging::{Map, Tables};
use ram::{HOLES, Range};

mod layout;
mod paging;
mod parse;
mod ram;
use layout::{GDT_DESC, MAPSAVE, MAPSAVE_MAGIC, PT_SIZE, STARTED_MAGIC};
/// [`main`] sets [`STARTED`]; a platform that started earlier may put its own start there.
pub use layout::{RESV, RESV_SIZE, STARTED};
/// "bootargs=" and the loader's command line.
const CMDBUF: u64 = MAPSAVE + 0x1000;
/// psboot.uefi.entry= as UTF-16.
const ONESHOT: u64 = CMDBUF + 0x1000;
/// A UART in RAM that never has input.
const NOUART: u64 = ONESHOT + 0x1000;
/// The platform's environment text, up to a page.
const ENV: u64 = NOUART + 0x1000;
/// The page of [`slots`].
const SLOTS: u64 = ENV + 0x1000;
/// Free in RESV, for the platform's hook: its code ([`hook`]), up to [`SCRATCH`].
pub const FREE: u64 = RESV + 0xc0000;
/// The platform's own in RESV, after its hook: what it keeps for the OS to read, such as a log.
pub const SCRATCH: u64 = FREE + 0x1_0000;
pub const SCRATCH_SIZE: u64 = 0x1_0000;
/// What is left above for the stack head.s sets, which U-Boot starts on.
const STACK: u64 = RESV + RESV_SIZE - (SCRATCH + SCRATCH_SIZE);
/// U-Boot's TEXT_BASE, right after RESV.
const UBOOT: u64 = 0x90_0000;
/// The coreboot table.
const CB: u64 = 0x500;
/// COM1's line status register.
const COM1_LSR: u16 = 0x3fd;
const IA32_PAT: u32 = 0x277;

/// struct boot_params (arch/x86/include/uapi/asm/bootparam.h).
pub mod bp {
    pub const ACPI_RSDP_ADDR: u64 = 0x070;
    pub const EXT_RAMDISK_IMAGE: u64 = 0x0c0;
    pub const EXT_RAMDISK_SIZE: u64 = 0x0c4;
    pub const EXT_CMD_LINE_PTR: u64 = 0x0c8;
    /// efi_info.efi_loader_signature.
    pub const EFI_LOADER_SIGNATURE: u64 = 0x1c0;
    pub const E820_ENTRIES: u64 = 0x1e8;
    pub const RAMDISK_IMAGE: u64 = 0x218;
    pub const RAMDISK_SIZE: u64 = 0x21c;
    pub const CMD_LINE_PTR: u64 = 0x228;
    pub const HARDWARE_SUBARCH: u64 = 0x23c;
    pub const E820_TABLE: u64 = 0x2d0;
    /// One of E820_TABLE's, at most E820_MAX: address, size, and at +16 its type.
    pub const E820_ENTRY: u64 = 20;
    pub const E820_MAX: u64 = 128;
    pub const E820_RAM: u32 = 1;
}

/// struct screen_info (include/uapi/linux/screen_info.h), at the start of boot_params.
pub mod si {
    pub const ORIG_VIDEO_IS_VGA: u64 = 0x0f;
    pub const LFB_WIDTH: u64 = 0x12;
    pub const LFB_HEIGHT: u64 = 0x14;
    pub const LFB_DEPTH: u64 = 0x16;
    pub const LFB_BASE: u64 = 0x18;
    pub const LFB_SIZE: u64 = 0x1c;
    pub const LFB_LINELENGTH: u64 = 0x24;
    pub const RED_SIZE: u64 = 0x26;
    pub const RED_POS: u64 = 0x27;
    pub const GREEN_SIZE: u64 = 0x28;
    pub const GREEN_POS: u64 = 0x29;
    pub const BLUE_SIZE: u64 = 0x2a;
    pub const BLUE_POS: u64 = 0x2b;
    pub const RSVD_SIZE: u64 = 0x2c;
    pub const RSVD_POS: u64 = 0x2d;
    pub const CAPABILITIES: u64 = 0x36;
    pub const EXT_LFB_BASE: u64 = 0x3a;
    pub const VIDEO_TYPE_VLFB: u8 = 0x23;
    pub const VIDEO_TYPE_EFI: u8 = 0x70;
    pub const CAPABILITY_64BIT_BASE: u32 = 1 << 1;
}

/// coreboot's table (src/commonlib/include/commonlib/coreboot_tables.h): tags, and memory range types.
mod lb {
    pub const MEMORY: u32 = 0x01;
    pub const SERIAL: u32 = 0x0f;
    pub const FRAMEBUFFER: u32 = 0x12;
    pub const CBMEM_ENTRY: u32 = 0x31;
    pub const TSC_INFO: u32 = 0x32;
    pub const ACPI_RSDP: u32 = 0x43;
    pub const MEM_RAM: u32 = 1;
    pub const MEM_RESERVED: u32 = 2;
    pub const MEM_UNUSABLE: u32 = 5;
    pub const MEM_TABLE: u32 = 16;
    /// psboot's own, which u-boot.patch knows (E820_UNMAPPED, E820_ACPI_KEPT): RAM that is the OS's alone, and ACPI
    /// tables that stay in the memory map Linux hands on across kexec.
    pub const MEM_UNMAPPED: u32 = 0x7073_0001;
    pub const MEM_ACPI_KEPT: u32 = 0x7073_0003;
    pub const SERIAL_IO_MAPPED: u32 = 1;
    pub const SERIAL_MEMORY_MAPPED: u32 = 2;
    /// A CBMEM_ENTRY's id for the SMBIOS entry point, which U-Boot installs as the SMBIOS table.
    pub const CBMEM_ID_SMBIOS: u32 = 0x534d_4254;
}

pub mod bgrt;
pub mod pci;
pub mod slots;
/// psboot's logo and the word psboot, as a platform draws them on its screen.
pub use psboot_logo as logo;

// Each of the 16-byte slots in SLOTS and on its own (ENV and ENV_LEN share one, 8 bytes each).
const _: () = {
    // Without 1 GiB pages each of Platform::far takes a PD, and the first of 512 GiB a PDPT.
    assert!(Map::pages(LOW_GIB) + pci::FAR as u64 == PT_SIZE / 0x1000);
    assert!(MAPSAVE == 0x84_7000, "psboot-stub reads the magic there");
    assert!(MAPSAVE + size_of::<Saved>() as u64 <= STARTED, "psboot-stub reads STARTED");
    assert!(SLOTS + 0x1000 <= FREE && STACK >= 0x2_0000 && size_of::<E820>() as u64 == bp::E820_ENTRY);
    let s = [
        slots::STAMP,
        slots::HOOK,
        slots::ENV,
        slots::PLATFORM,
        slots::CMDLINE,
        slots::ONESHOT,
        slots::EFI,
        slots::MORE,
        slots::ESP,
    ];
    let mut i = 0;
    while i < s.len() {
        assert!(SLOTS <= s[i] && s[i] + 16 <= SLOTS + 0x1000, "a slot outside SLOTS");
        let mut j = i + 1;
        while j < s.len() {
            assert!(s[i] + 16 <= s[j] || s[j] + 16 <= s[i], "slots overlap");
            j += 1;
        }
        i += 1;
    }
};

#[cfg(not(test))]
core::arch::global_asm!(
    include_str!("head.s"),
    gdt_desc = const GDT_DESC,
    early_pt = const Map::pages(EARLY_GIB) * 0x1000,
    stack = const RESV + RESV_SIZE,
    uboot = const UBOOT,
    options(att_syntax)
);

#[cfg(test)]
static UBOOT_BIN: [u8; 0] = [];
#[cfg(not(test))]
#[unsafe(link_section = ".rodata.uboot")]
static UBOOT_BIN: [u8; include_bytes!(env!("UBOOT_BIN")).len()] = *include_bytes!(env!("UBOOT_BIN"));
// GRUB loads the shim at 16 MiB (setup.S's pref_address), from where main copies U-Boot.
const _: () = assert!(UBOOT + size_of_val(&UBOOT_BIN) as u64 <= 0x100_0000, "U-Boot ends past 16 MiB, in the shim");

/// What the machine needs besides a PC's.
#[derive(Default)]
pub struct Platform {
    /// U-Boot environment, "name=value\n" lines, that preboot imports. preboot.cmd and
    /// bootcmd.cmd read usb=0 (no "usb start") and stall=1 (stop after a bootefi that failed).
    pub env: &'static str,
    /// Called at each step of the boot, by U-Boot's "go" (preboot.cmd, bootcmd.cmd) and by
    /// psboot-stub; from [`hook`], or 0.
    pub hook: u64,
    /// No COM1, whatever its LSR reads.
    pub ram_uart: bool,
    /// The TSC's rate, when U-Boot cannot measure it (no PIT).
    pub tsc_khz: u32,
    /// MMIO to map uncached, each address with the 2 MiB page around it.
    pub uncached: [u64; 2],
    /// Addresses U-Boot uses that may be past the page tables' first TiB, or 0.
    pub far: [u64; pci::FAR],
    /// Start and size of RAM the platform filled with ACPI tables the OS keeps.
    pub acpi: [u64; 2],
}

/// A final crate, a staticlib that build.sh links, names its platform function,
/// which gets boot_params: `uboot_shim::shim!(platform);`
#[macro_export]
macro_rules! shim {
    ($platform:expr) => {
        /// Called by head.s with boot_params; returns the CR3 value for U-Boot.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn shim_main(bp: u64) -> u64 {
            unsafe { $crate::main(bp, $platform) }
        }
    };
}

/// A hook, as U-Boot's "go" calls it: argv[1] is the step, "1" to "7", or "0" when nothing booted.
pub type Hook = unsafe extern "C" fn(argc: i32, argv: *const *const u8) -> i64;

/// Copies the code in .text.hook (shim.ld), all that f runs, to FREE, where
/// U-Boot leaves it; f's address there.
#[cfg(not(test))]
pub unsafe fn hook(f: Hook) -> u64 {
    unsafe extern "C" {
        static hook_start: u8;
        static hook_end: u8;
    }
    let (s, e) = (&raw const hook_start, &raw const hook_end);
    ptr::copy(s, FREE as *mut u8, e as usize - s as usize);
    FREE + (f as usize - s as usize) as u64
}

pub unsafe fn rd<T: Copy>(a: u64) -> T {
    ptr::read_unaligned(a as *const T)
}

pub unsafe fn wr<T>(a: u64, v: T) {
    ptr::write_unaligned(a as *mut T, v)
}

unsafe fn inb(port: u16) -> u8 {
    let v;
    asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack));
    v
}

#[derive(Clone, Copy)]
#[repr(C, packed)]
struct E820 {
    addr: u64,
    size: u64,
    ty: u32,
}

#[repr(C)]
struct Saved {
    magic: [u8; 8],
    n: u32,
    map: [E820; bp::E820_MAX as usize],
    rsdp: u64,
}

/// The coreboot table being written.
struct Table {
    len: u64,
    n: u32,
}

impl Table {
    unsafe fn p32(&mut self, v: u32) {
        wr(CB + self.len, v);
        self.len += 4;
    }
    unsafe fn p64(&mut self, v: u64) {
        wr(CB + self.len, v);
        self.len += 8;
    }
    unsafe fn pb(&mut self, v: u8) {
        wr(CB + self.len, v);
        self.len += 1;
    }
    unsafe fn range(&mut self, (a, e, ty): Range) {
        if a < e {
            self.p64(a);
            self.p64(e - a);
            self.p32(ty);
        }
    }
}

unsafe fn ipsum(a: u64, n: u64) -> u32 {
    let mut s = 0u32;
    for i in (0..n & !1).step_by(2) {
        s += rd::<u16>(a + i) as u32;
    }
    if n & 1 != 0 {
        s += rd::<u8>(a + n - 1) as u32;
    }
    s = (s >> 16) + (s & 0xffff);
    s += s >> 16;
    !s & 0xffff
}

/// The BIOS's segment, 64 KiB.
const BIOS: u64 = 0xf_0000;
/// The BIOS data area's word that holds the EBDA's segment.
const EBDA_SEGMENT: u64 = 0x40e;

/// The RSDP where ACPI has an OS without UEFI look: in the EBDA's first KiB, then in 0xE0000-0xFFFFF; or 0.
unsafe fn find_rsdp() -> u64 {
    let ebda = (rd::<u16>(EBDA_SEGMENT) as u64) << 4;
    let ebda = (ebda > 0x400).then(|| (ebda..ebda + 0x400).step_by(16));
    ebda.into_iter()
        .flatten()
        .chain((0xe0000..0x100000).step_by(16))
        .find(|&a| rd::<[u8; 8]>(a) == *b"RSD PTR ")
        .unwrap_or(0)
}

/// The first GiBs [`main`] maps on a CPU without 1 GiB pages.
const LOW_GIB: u64 = 54;
/// The same of [`early_map`].
const EARLY_GIB: u64 = 4;

/// The initrd's address and size, or zeros.
unsafe fn initrd(bp: u64) -> (u64, u64) {
    let hi = |lo: u64, hi: u64| unsafe { rd::<u32>(bp + lo) as u64 | (rd::<u32>(bp + hi) as u64) << 32 };
    match hi(bp::RAMDISK_SIZE, bp::EXT_RAMDISK_SIZE) {
        0 => (0, 0),
        n => (hi(bp::RAMDISK_IMAGE, bp::EXT_RAMDISK_IMAGE), n),
    }
}

/// What the shim itself has mapped: the first 4 GiB, boot_params, the shim (`at`) and the initrd's ends.
unsafe fn early(bp: u64, at: u64) -> Map {
    let (rda, rdsz) = initrd(bp);
    Map { gib_pages: gib_pages(), low: EARLY_GIB, more: [bp, at, rda, rda.wrapping_add(rdsz.saturating_sub(1))] }
}

/// head.s's: page tables at pt, of Map::pages(EARLY_GIB) pages. Returns the CR3 value to use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn early_map(pt: *mut u64, bp: u64) -> u64 {
    const LEN: usize = Map::pages(EARLY_GIB) as usize * 512;
    cr3(&Tables::new(core::slice::from_raw_parts_mut(pt, LEN), &early(bp, pt as u64)))
}

/// The root of `t` for CR3: its PML5 for kernels running LA57.
unsafe fn cr3(t: &Tables) -> u64 {
    let cr4: u64;
    asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
    let (pml5, pml4) = t.roots();
    if cr4 & 1 << 12 != 0 { pml5 } else { pml4 }
}

#[allow(unused_unsafe)] // __cpuid is safe in newer Rust, unsafe down to 1.92
fn gib_pages() -> bool {
    unsafe { __cpuid(0x8000_0001) }.edx & 1 << 26 != 0
}

/// PAT entry 1 is write-combining, as Linux sets it: for the framebuffer, as Linux maps one. In RAM (a GPU's
/// carve-out) U-Boot's console would otherwise stay in the CPU's caches.
unsafe fn pat1_write_combining() {
    let (lo, hi): (u32, u32);
    asm!("rdmsr", in("ecx") IA32_PAT, out("eax") lo, out("edx") hi, options(nomem, nostack));
    asm!("wrmsr", in("ecx") IA32_PAT, in("eax") lo & !0xff00 | 0x100, in("edx") hi, options(nomem, nostack));
}

/// The loader's command line (cmdline.txt, then the payload's one-shot part) for U-Boot: kernel bootargs (as
/// "bootargs=..." for env import); the last psboot.uefi.entry= also becomes LoaderEntryOneShot. Returns the CRC-32
/// the initrd must have, where the line says one.
unsafe fn cmdline(bp: u64) -> Option<u32> {
    let cl =
        (rd::<u32>(bp + bp::CMD_LINE_PTR) as u64 | (rd::<u32>(bp + bp::EXT_CMD_LINE_PTR) as u64) << 32) as *const u8;
    ptr::copy_nonoverlapping(b"bootargs=".as_ptr(), CMDBUF as *mut u8, 9);
    let cb = (CMDBUF + 9) as *mut u8;
    let mut cn = 0;
    while !cl.is_null() && cn < 2047 && *cl.add(cn) != 0 {
        *cb.add(cn) = *cl.add(cn);
        cn += 1;
    }
    *cb.add(cn) = 0;
    let os = ONESHOT as *mut u16;
    let line = core::slice::from_raw_parts(cb, cn);
    let entry = parse::one_shot(line).unwrap_or_default();
    let on = entry.len().min(255);
    for (i, &c) in entry[..on].iter().enumerate() {
        *os.add(i) = c as u16;
    }
    *os.add(on) = 0;
    wr(slots::CMDLINE, cb as u64);
    wr(slots::CMDLINE + 8, cn as u64);
    wr(slots::ONESHOT, ONESHOT);
    wr(slots::ONESHOT + 8, if on > 0 { (on as u64 + 1) * 2 } else { 0 });
    parse::efi_crc(line)
}

/// shim!'s: boot_params and the platform function; returns the CR3 value for U-Boot.
pub unsafe fn main(bp: u64, platform: unsafe fn(u64) -> Platform) -> u64 {
    wr(STARTED, STARTED_MAGIC);
    wr(STARTED + 8, core::arch::x86_64::_rdtsc());
    ptr::write_bytes(SLOTS as *mut u8, 0, 0x1000);
    let crc = cmdline(bp);
    ptr::copy(UBOOT_BIN.as_ptr(), UBOOT as *mut u8, UBOOT_BIN.len());

    // The map to hand on. A warm reboot through an EFI-booted kernel brings
    // U-Boot's own map ("EL64" = booted via EFI), so reuse the first one seen,
    // also in boot_params for the platform: a block it takes from U-Boot's map
    // can be where U-Boot relocates itself in the first one. Its RSDP too:
    // U-Boot's may lie in the platform's ACPI block, which the first map calls
    // RAM, so the next kernel would find it overwritten.
    let sv = MAPSAVE as *mut Saved;
    if rd::<[u8; 4]>(bp + bp::EFI_LOADER_SIGNATURE) != *b"EL64" || (*sv).magic != MAPSAVE_MAGIC {
        let n = (rd::<u8>(bp + bp::E820_ENTRIES) as usize).min(bp::E820_MAX as usize);
        ptr::write_bytes(sv, 0, 1);
        ptr::copy((bp + bp::E820_TABLE) as *const E820, (*sv).map.as_mut_ptr(), n);
        (*sv).n = n as u32;
        (*sv).rsdp = rd::<u64>(bp + bp::ACPI_RSDP_ADDR);
        (*sv).magic = MAPSAVE_MAGIC;
    } else {
        let n = ((*sv).n as usize).min(bp::E820_MAX as usize);
        ptr::copy((*sv).map.as_ptr(), (bp + bp::E820_TABLE) as *mut E820, n);
        wr(bp + bp::E820_ENTRIES, n as u8);
        if (1..1 << 32).contains(&(*sv).rsdp) && rd::<[u8; 8]>((*sv).rsdp) == *b"RSD PTR " {
            wr(bp + bp::ACPI_RSDP_ADDR, (*sv).rsdp);
        }
    }
    let e820 = &(&(*sv).map)[..((*sv).n as usize).min(bp::E820_MAX as usize)];

    let (rda, rdsz) = initrd(bp);
    let mut map =
        Map { gib_pages: gib_pages(), low: LOW_GIB, more: [0, 0, rda, rda.wrapping_add(rdsz.saturating_sub(1))] };
    // None where U-Boot could not read it.
    let (rda, rdsz) = if map.covers(rda, rdsz) { (rda, rdsz) } else { (0, 0) };
    // The initrd is an EFI application (a UKI, or a kernel with its initramfs
    // after it) or an ESP image; what follows either is the application's
    // initrd or goes after the ESP's initrd.img. A cpio the loader put
    // in front (its files for the OS) goes behind.
    let seen = rdsz != 0 && early(bp, 0).covers(rda, rdsz);
    let b = if seen { core::slice::from_raw_parts_mut(rda as *mut u8, rdsz as usize) } else { &mut [] };
    // Blocks of a disk that are not the file any more: as without an initrd.
    let (b, rda, rdsz) = match crc.is_some_and(|c| c != parse::crc32(b)) {
        true => (&mut [][..], 0, 0),
        false => (b, rda, rdsz),
    };
    let pre = parse::cpio_len(b);
    if pre != 0 && (parse::pe_end(&b[pre..]).is_some() || parse::esp_end(&b[pre..]).is_some()) {
        b.rotate_left(pre);
    }
    let efi = parse::pe_end(b).unwrap_or(0) as u64;
    let end = if efi != 0 { efi } else { parse::esp_end(b).unwrap_or(0) as u64 };
    wr(slots::EFI, if efi != 0 { rda } else { 0 });
    wr(slots::EFI + 8, efi);
    wr(slots::ESP, if efi != 0 { 0 } else { rda });
    wr(slots::ESP + 8, if efi != 0 { 0 } else { rdsz });
    let more = end != 0 && end < rdsz;
    wr(slots::MORE, if more { rda + end } else { 0 });
    wr(slots::MORE + 8, if more { rdsz - end } else { 0 });
    let p = platform(bp);
    wr(slots::HOOK, p.hook);
    wr(slots::STAMP, slots::MAGIC);
    wr(slots::STAMP + 8, rd::<u64>(STARTED + 8));
    let n = p.env.len().min(0xfff);
    ptr::copy(p.env.as_ptr(), ENV as *mut u8, n);
    wr(ENV + n as u64, 0u8);
    wr(slots::ENV, if n != 0 { ENV } else { 0 });
    wr(slots::ENV_LEN, n as u64);
    // Out of U-Boot's RAM, each where the ones before it leave room.
    let esp = ((rda & !0xfff), (rda + rdsz + 0xfff) & !0xfff, lb::MEM_RESERVED);
    let acpi = (p.acpi[0], p.acpi[0] + p.acpi[1], lb::MEM_ACPI_KEPT);
    let mut holes = [(0, 0, 0); HOLES];
    let holes = ram::holes([(RESV, RESV + RESV_SIZE, lb::MEM_TABLE), esp, acpi], &mut holes);
    map.more[..2].copy_from_slice(&p.uncached);

    let mut t = Table { len: 24, n: 0 };
    let rec = t.len;
    t.p32(lb::MEMORY);
    t.p32(0);
    for e in e820 {
        let (a, end) = (e.addr, e.addr.saturating_add(e.size));
        // E820's types up to 5 are coreboot's too.
        match e.ty {
            lb::MEM_RAM => ram::ram(a, end, holes, map.end(), |r| t.range(r)),
            ty @ 0..=lb::MEM_UNUSABLE => t.range((a, end, ty)),
            _ => t.range((a, end, lb::MEM_RESERVED)),
        }
    }
    wr(CB + rec + 4, (t.len - rec) as u32);
    t.n += 1;
    // No COM1: its LSR reads 0xff, which U-Boot takes as a
    // key press that stops autoboot. Give U-Boot a UART in RAM that never has
    // input: LSR (+20) says the transmitter is empty.
    ptr::write_bytes(NOUART as *mut u8, 0, 32);
    wr(NOUART + 20, 0x60u32);
    let (kind, base, width) = match p.ram_uart || inb(COM1_LSR) == 0xff {
        true => (lb::SERIAL_MEMORY_MAPPED, NOUART, 4),
        false => (lb::SERIAL_IO_MAPPED, COM1_LSR as u64 - 5, 1),
    };
    for v in [lb::SERIAL, 32, kind, base as u32, 115200, width, 1843200, 0] {
        t.p32(v);
    }
    t.n += 1;
    let rsdp = match rd::<u64>(bp + bp::ACPI_RSDP_ADDR) {
        0 => find_rsdp(),
        a => a,
    };
    if rsdp != 0 {
        t.p32(lb::ACPI_RSDP);
        t.p32(16);
        t.p64(rsdp);
        t.n += 1;
    }
    if let Some((at, len)) = parse::smbios(core::slice::from_raw_parts(BIOS as *const u8, 0x1_0000)) {
        t.p32(lb::CBMEM_ENTRY);
        t.p32(24);
        t.p64(BIOS + at as u64);
        t.p32(len as u32);
        t.p32(lb::CBMEM_ID_SMBIOS);
        t.n += 1;
    }
    if p.tsc_khz != 0 {
        t.p32(lb::TSC_INFO);
        t.p32(12);
        t.p32(p.tsc_khz);
        t.n += 1;
    }
    // A VESA or EFI GOP framebuffer.
    let mut fb = (0, 0);
    let lfb = matches!(rd::<u8>(bp + si::ORIG_VIDEO_IS_VGA), si::VIDEO_TYPE_VLFB | si::VIDEO_TYPE_EFI);
    if lfb {
        let size = rd::<u16>(bp + si::LFB_LINELENGTH) as u64 * rd::<u16>(bp + si::LFB_HEIGHT) as u64;
        fb = (rd::<u32>(bp + si::LFB_BASE) as u64, size);
        if rd::<u32>(bp + si::CAPABILITIES) & si::CAPABILITY_64BIT_BASE != 0 {
            fb.0 |= (rd::<u32>(bp + si::EXT_LFB_BASE) as u64) << 32;
        }
    }
    // U-Boot keeps these page tables: a framebuffer outside them faults at its first write.
    if lfb && map.covers(fb.0, fb.1) {
        t.p32(lb::FRAMEBUFFER);
        t.p32(40);
        t.p64(fb.0);
        for o in [si::LFB_WIDTH, si::LFB_HEIGHT, si::LFB_LINELENGTH] {
            t.p32(rd::<u16>(bp + o) as u32);
        }
        let (red, green, blue, rsvd) = (si::RED_POS, si::GREEN_POS, si::BLUE_POS, si::RSVD_POS);
        let (r, g, b, x) = (si::RED_SIZE, si::GREEN_SIZE, si::BLUE_SIZE, si::RSVD_SIZE);
        for o in [si::LFB_DEPTH, red, r, green, g, blue, b, rsvd, x] {
            t.pb(rd::<u8>(bp + o));
        }
        for _ in 0..3 {
            t.pb(0);
        }
        t.n += 1;
    }
    wr(CB, *b"LBIO");
    wr(CB + 4, 24u32);
    wr(CB + 12, (t.len - 24) as u32);
    wr(CB + 20, t.n);
    wr(CB + 16, ipsum(CB + 24, t.len - 24));
    wr(CB + 8, 0u32);
    wr(CB + 8, ipsum(CB, 24));

    let mut pt = Tables::new(core::slice::from_raw_parts_mut(RESV as *mut u64, PT_SIZE as usize / 8), &map);
    p.far.into_iter().filter(|&a| a != 0).for_each(|a| _ = pt.reach(a));
    p.uncached.into_iter().filter(|&a| a != 0).for_each(|a| pt.uncached(a));
    if fb.0 != 0 && fb.1 != 0 {
        pt.write_combining(fb.0, fb.1);
        pat1_write_combining();
    }
    let cr3 = cr3(&pt);
    ptr::write_bytes(GDT_DESC as *mut u8, 0, 0x1000);
    let gdt = (GDT_DESC + 0x10) as *mut u64;
    *gdt.add(2) = 0x00cf9b000000ffff;
    *gdt.add(3) = 0x00cf93000000ffff;
    *gdt.add(4) = 0x00cf93000000ffff;
    *gdt.add(9) = 0x00af9b000000ffff;
    wr(GDT_DESC, (12 * 8 - 1) as u16);
    wr(GDT_DESC + 2, gdt as u64);
    cr3
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { asm!("hlt") };
    }
}
