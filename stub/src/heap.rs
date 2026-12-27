//! The heap: the firmware's pool, until the kernel leaves its boot services.
use crate::SYSTEM;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;
use uefi_raw::Status;
use uefi_raw::table::boot::{BootServices, MemoryType};

struct Pool;

#[global_allocator]
static POOL: Pool = Pool;

/// What the firmware aligns a pool's memory to.
const ALIGN: usize = 8;

fn services() -> Option<&'static BootServices> {
    unsafe { SYSTEM.as_ref().and_then(|st| st.boot_services.as_ref()) }
}

unsafe impl GlobalAlloc for Pool {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let mut p = null_mut();
        // Nothing the stub keeps on the heap is aligned to more.
        let Some(bs) = services().filter(|_| l.align() <= ALIGN) else { return p };
        match unsafe { (bs.allocate_pool)(MemoryType::LOADER_DATA, l.size(), &mut p) } {
            Status::SUCCESS => p,
            _ => null_mut(),
        }
    }

    unsafe fn dealloc(&self, p: *mut u8, _: Layout) {
        if let Some(bs) = services() {
            let _ = unsafe { (bs.free_pool)(p) };
        }
    }
}
