//! An SVG drawn by another core of the PC, which the firmware stops when its time is up (EFI_MP_SERVICES_PROTOCOL): its
//! memory is a block of its own, and what is out of it, or panics, waits for that. Where the firmware has no such core
//! there is no picture. On arm64 neither: not every firmware there can stop one, which would run on under the OS.

#[cfg(not(target_arch = "x86_64"))]
pub(crate) fn draw(_: &[u8], _: std::time::Duration, _: u64) -> Option<Vec<u8>> {
    None
}

#[cfg(not(target_arch = "x86_64"))]
#[global_allocator]
static HEAP: psboot_rt::Heap = psboot_rt::Heap;

#[cfg(target_arch = "x86_64")]
pub(crate) use other_core::draw;

#[cfg(target_arch = "x86_64")]
mod other_core {
    use super::super::{handles, protocol, services};
    use crate::disk_svg::{PNG_MAX, drawn};
    use psboot_rt::Heap;
    use std::alloc::{GlobalAlloc, Layout};
    use std::arch::asm;
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use std::sync::Once;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::Duration;
    use uefi_raw::table::boot::{AllocateType, MemoryType};
    use uefi_raw::{Boolean, Guid, Status, guid};

    /// The first functions of the PI specification's protocol.
    #[repr(C)]
    struct MpServices {
        count: unsafe extern "efiapi" fn(*mut MpServices, *mut usize, *mut usize) -> Status,
        info: unsafe extern "efiapi" fn(*mut MpServices, usize, *mut ProcessorInfo) -> Status,
        all: usize,
        start_one: unsafe extern "efiapi" fn(
            *mut MpServices,
            unsafe extern "efiapi" fn(*mut c_void),
            usize,
            *mut c_void,
            usize,
            *mut c_void,
            *mut Boolean,
        ) -> Status,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessorInfo {
        id: u64,
        flags: u32,
        location: [u32; 3],
        /// Later versions have more.
        more: [u32; 16],
    }

    const MP_SERVICES: Guid = guid!("3fdda605-a76e-4f46-ad29-12f4531b3d08");
    /// ProcessorInfo's flags: the boot core, enabled, healthy.
    const BOOT: u32 = 1;
    const FIT: u32 = 6;
    const STACK: usize = 16 << 20;
    const PAGE: usize = 4096;

    /// The other core draws; its memory: where it starts, how much of it, and how much is given out.
    static ON: AtomicBool = AtomicBool::new(false);
    static BASE: AtomicUsize = AtomicUsize::new(0);
    static ROOM: AtomicUsize = AtomicUsize::new(0);
    static USED: AtomicUsize = AtomicUsize::new(0);

    /// Until the firmware stops the core.
    fn stuck() -> ! {
        loop {
            std::hint::spin_loop();
        }
    }

    /// The program's memory, and while the other core draws, that core's: the boot core waits for it then, and the
    /// firmware's own services are not for another core.
    struct Memory;

    #[global_allocator]
    static MEMORY: Memory = Memory;

    unsafe impl GlobalAlloc for Memory {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            if !ON.load(SeqCst) {
                return unsafe { Heap.alloc(l) };
            }
            let base = BASE.load(SeqCst);
            let at = (base + USED.load(SeqCst)).next_multiple_of(l.align()) - base;
            match at.checked_add(l.size()).filter(|&end| end <= ROOM.load(SeqCst)) {
                Some(end) => USED.store(end, SeqCst),
                None => stuck(),
            }
            (base + at) as *mut u8
        }

        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            if !ON.load(SeqCst) {
                return unsafe { Heap.dealloc(p, l) };
            }
            // The last one's is used again; all of it is gone at the end.
            let end = p as usize + l.size() - BASE.load(SeqCst);
            let _ = USED.compare_exchange(end, end - l.size(), SeqCst, SeqCst);
        }
    }

    struct Job {
        svg: *const [u8],
        stack: usize,
        png: Option<(*const u8, usize)>,
        done: bool,
    }

    unsafe extern "efiapi" fn work(job: *mut Job) {
        let job = unsafe { &mut *job };
        job.png = drawn(unsafe { &*job.svg }).map(|png| {
            let png = png.leak();
            (png.as_ptr(), png.len())
        });
        job.done = true;
    }

    /// [`work`] on a stack of its own: the firmware's for another core is a small one.
    unsafe extern "efiapi" fn on_core(job: *mut c_void) {
        unsafe {
            asm!(
                "mov r12, rsp",
                "mov rsp, rdx",
                "sub rsp, 32",
                "call {work}",
                "mov rsp, r12",
                work = sym work,
                in("rcx") job,
                in("rdx") (*job.cast::<Job>()).stack,
                out("r12") _,
                clobber_abi("efiapi"),
            )
        }
    }

    /// A core that may draw.
    fn core(mp: *mut MpServices) -> Option<usize> {
        let (mut all, mut enabled) = (0, 0);
        let s = unsafe { ((*mp).count)(mp, &mut all, &mut enabled) };
        let fit = |&n: &usize| {
            let mut info = ProcessorInfo::default();
            let s = unsafe { ((*mp).info)(mp, n, &mut info) };
            s == Status::SUCCESS && info.flags & (BOOT | FIT) == FIT
        };
        (0..all).filter(|_| s == Status::SUCCESS).find(fit)
    }

    /// Once: the tables that the crates which draw make, not in the other core's memory and not half made when it stops;
    /// and the hook for its panics, one for good, as std never gets back what a stopped core has of it.
    fn prepare() {
        const ALL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><filter id="f"><feGaussianBlur stdDeviation="1"/></filter><rect width="8" height="8" fill="red" filter="url(#f)"/></svg>"##;
        static MADE: Once = Once::new();
        MADE.call_once(|| {
            drop(drawn(ALL));
            let hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |why| if ON.load(SeqCst) { stuck() } else { hook(why) }));
        });
    }

    /// Draws `b` on another core in `memory` bytes, stopped after `time`.
    pub(crate) fn draw(b: &[u8], time: Duration, memory: u64) -> Option<Vec<u8>> {
        let mp: *mut MpServices = protocol(*handles(&MP_SERVICES).first()?, &MP_SERVICES)?;
        let core = core(mp)?;
        prepare();
        let (room, bs) = (memory as usize, services());
        let pages = (room + STACK) / PAGE;
        let mut block = 0;
        let any = AllocateType::ANY_PAGES;
        if unsafe { (bs.allocate_pages)(any, MemoryType::LOADER_DATA, pages, &mut block) } != Status::SUCCESS {
            return None;
        }
        // The stack is above the memory given out, which a deeper one would run into.
        let mut job = Job { svg: b, stack: block as usize + room + STACK - 64, png: None, done: false };
        BASE.store(block as usize, SeqCst);
        ROOM.store(room, SeqCst);
        USED.store(0, SeqCst);
        let (us, arg) = (time.as_micros().max(1) as usize, (&raw mut job).cast());
        ON.store(true, SeqCst);
        let s = unsafe { ((*mp).start_one)(mp, on_core, core, null_mut(), us, arg, null_mut()) };
        ON.store(false, SeqCst);
        // To std, which knows of one core here, a panic there is this one's, still in its hook: the next would abort.
        if std::thread::panicking() {
            std::rt::panic_count::decrease();
        }
        let (done, png) = unsafe { ((&raw const job.done).read_volatile(), (&raw const job.png).read_volatile()) };
        let png = png.filter(|&(_, len)| s == Status::SUCCESS && done && len <= PNG_MAX);
        let png = png.map(|(at, len)| unsafe { std::slice::from_raw_parts(at, len) }.to_vec());
        let _ = unsafe { (bs.free_pages)(block, pages) };
        png
    }
}
