//! DeviceTrees from .dtb and .dtbauto sections.
use crate::efi::{self, pages_of};
use core::ffi::c_void;
use core::ptr;
use psboot_formats::fdt::Fdt;
use uefi_raw::table::boot::{BootServices, MemoryType};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Status, guid};

const DT: Guid = guid!("b1b621d5-f19c-41a5-830b-d9152c69aae0");
const FIXUP: Guid = guid!("e617d64c-fe08-46da-f4dc-bbd5870c7300");
const EFI_DT_APPLY_FIXUPS: u32 = 1;
const EFI_DT_RESERVE_MEMORY: u32 = 2;
const FDT_MAGIC: usize = 0xd00d_feed;

#[repr(C)]
struct Fixup {
    revision: u64,
    fixup: unsafe extern "efiapi" fn(*mut Fixup, *mut c_void, *mut usize, u32) -> Status,
}

fn be32(d: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_be_bytes(d.get(i..i + 4)?.try_into().ok()?) as usize)
}

/// The largest DeviceTree file read, as psboot's Linux.
pub const MAX: u64 = 8 << 20;

/// Whether `d` is a tree that reads, and all of it.
pub fn whole(d: &[u8]) -> bool {
    be32(d, 4).is_some_and(|size| size <= d.len()) && Fdt::read(d).is_ok()
}

/// The firmware's DeviceTree.
pub fn firmware(st: &SystemTable) -> Option<&'static [u8]> {
    let t = crate::efi::tables(st);
    let p = t.iter().find(|t| t.vendor_guid == DT)?.vendor_table as *const u8;
    let head = unsafe { core::slice::from_raw_parts(p, 8) };
    (be32(head, 0)? == FDT_MAGIC).then(|| unsafe { core::slice::from_raw_parts(p, be32(head, 4).unwrap()) })
}

/// Its properties, with their nodes' depths (the root's: 1), names and values.
fn props(d: &[u8]) -> impl Iterator<Item = (usize, &[u8], &[u8])> {
    let ok = be32(d, 0) == Some(FDT_MAGIC);
    let strings = be32(d, 12).unwrap_or(0);
    let cstr = move |at: usize| d.get(at..).map(|s| &s[..s.iter().position(|&b| b == 0).unwrap_or(s.len())]);
    let (mut i, mut depth) = (be32(d, 8).unwrap_or(0), 0usize);
    core::iter::from_fn(move || {
        if !ok {
            return None;
        }
        loop {
            let tok = be32(d, i)?;
            i += 4;
            match tok {
                1 => {
                    depth += 1;
                    i = (i + cstr(i)?.len() + 1).next_multiple_of(4);
                }
                2 => depth = depth.checked_sub(1)?,
                3 => {
                    let (len, name) = (be32(d, i)?, be32(d, i + 4)?);
                    let value = d.get(i + 8..i + 8 + len)?;
                    i = (i + 8 + len).next_multiple_of(4);
                    return Some((depth, cstr(strings + name)?, value));
                }
                4 => {}
                _ => return None,
            }
        }
    })
}

fn first(v: &[u8]) -> &[u8] {
    &v[..v.iter().position(|&b| b == 0).unwrap_or(v.len())]
}

/// The first string of the root node's compatible.
pub fn compatible(d: &[u8]) -> Option<&[u8]> {
    props(d).find(|&(depth, name, _)| depth == 1 && name == b"compatible").map(|(_, _, v)| first(v))
}

/// Whether CPUs wait on a spin table: Linux cannot take them back to kexec.
pub fn spin_table(d: &[u8]) -> bool {
    props(d).any(|(_, name, v)| name == b"enable-method" && first(v) == b"spin-table")
}

/// Installs `dtb`, with the firmware's fixups.
pub unsafe fn install(bs: &BootServices, dtb: &[u8]) -> Result<(), Status> {
    unsafe {
        let f = efi::locate::<Fixup>(bs, &FIXUP);
        let mut size = dtb.len();
        loop {
            let buf = pages_of(bs, size, MemoryType::ACPI_RECLAIM)?;
            ptr::copy_nonoverlapping(dtb.as_ptr(), buf, dtb.len());
            let mut room = size.next_multiple_of(efi::PAGE);
            let flags = EFI_DT_APPLY_FIXUPS | EFI_DT_RESERVE_MEMORY;
            let s = match f.map_or(Status::SUCCESS, |f| ((*f).fixup)(f, buf as *mut c_void, &mut room, flags)) {
                Status::SUCCESS => (bs.install_configuration_table)(&DT, buf as *const c_void),
                s => s,
            };
            if s == Status::SUCCESS {
                return Ok(());
            }
            efi::free_pages(bs, buf, size);
            if s != Status::BUFFER_TOO_SMALL || room <= size {
                return Err(s);
            }
            size = room;
        }
    }
}

/// Puts back the firmware's DeviceTree (none: null).
pub unsafe fn restore(bs: &BootServices, old: *const u8) {
    let _ = unsafe { (bs.install_configuration_table)(&DT, old as *const c_void) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_cut_off() {
        let d = Fdt { reserved: vec![], boot_cpu: 0, root: Default::default() }.write();
        assert!(whole(&d) && whole(&[&d[..], &[0; 8]].concat()));
        assert!(!whole(&d[..d.len() - 1]) && !whole(&[]) && !whole(&[0; 64]));
    }

    #[test]
    fn end_of_a_node_never_opened() {
        let mut d = [0u8; 48];
        d[..4].copy_from_slice(&0xd00d_feedu32.to_be_bytes());
        d[8..12].copy_from_slice(&40u32.to_be_bytes());
        d[12..16].copy_from_slice(&48u32.to_be_bytes());
        d[40..44].copy_from_slice(&2u32.to_be_bytes());
        d[44..48].copy_from_slice(&9u32.to_be_bytes());
        assert_eq!(props(&d).count(), 0);
    }
}
