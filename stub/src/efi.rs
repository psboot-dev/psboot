//! What the stub's parts share of UEFI.
use core::ffi::c_void;
use core::ptr::{null, null_mut};
use psboot_formats::gpt;
use uefi_raw::protocol::device_path::DevicePathProtocol;
use uefi_raw::protocol::file_system::FileProtocolV1;
use uefi_raw::table::boot::{AllocateType, BootServices, MemoryType};
use uefi_raw::table::configuration::ConfigurationTable;
use uefi_raw::table::runtime::VariableVendor;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Boolean, Guid, Handle, Status, guid};

pub const PAGE: usize = 4096;

/// psboot's vendor GUID, for its own variables (psboot-chain's).
pub const PSBOOT: Guid = Guid::parse_or_panic(psboot_chain::GUID);

pub fn ok(s: Status) -> Result<(), Status> {
    if s == Status::SUCCESS { Ok(()) } else { Err(s) }
}

/// `t`, with its NUL, on the console.
pub fn print(st: &SystemTable, t: &[u16]) {
    if !st.stdout.is_null() {
        let _ = unsafe { ((*st.stdout).output_string)(st.stdout, t.as_ptr()) };
    }
}

/// At least `len` bytes (a page for none) of `ty`.
pub unsafe fn pages_of(bs: &BootServices, len: usize, ty: MemoryType) -> Result<*mut u8, Status> {
    let mut a = 0;
    ok(unsafe { (bs.allocate_pages)(AllocateType::ANY_PAGES, ty, len.div_ceil(PAGE).max(1), &mut a) })?;
    Ok(a as *mut u8)
}

pub unsafe fn pages(bs: &BootServices, len: usize) -> Result<*mut u8, Status> {
    unsafe { pages_of(bs, len, MemoryType::LOADER_DATA) }
}

/// What [`pages`] gave for `len`.
pub unsafe fn free_pages(bs: &BootServices, p: *mut u8, len: usize) {
    let _ = unsafe { (bs.free_pages)(p as u64, len.div_ceil(PAGE).max(1)) };
}

/// [`pages`], freed on drop.
pub struct Pages<'a> {
    bs: &'a BootServices,
    p: *mut u8,
    room: usize,
    len: usize,
}

impl<'a> Pages<'a> {
    pub fn new(bs: &'a BootServices, len: usize) -> Result<Self, Status> {
        Ok(Pages { bs, p: unsafe { pages(bs, len) }?, room: len, len })
    }

    /// Only its first `len` bytes count.
    pub fn truncate(&mut self, len: usize) {
        self.len = self.len.min(len);
    }

    /// All of its memory.
    pub fn whole(&mut self) -> (*mut u8, usize) {
        (self.p, self.room)
    }
}

impl core::ops::Deref for Pages<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.p, self.len) }
    }
}

impl core::ops::DerefMut for Pages<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.p, self.len) }
    }
}

impl Drop for Pages<'_> {
    fn drop(&mut self) {
        unsafe { free_pages(self.bs, self.p, self.room) };
    }
}

/// The protocol `guid`'s first instance.
pub unsafe fn locate<T>(bs: &BootServices, guid: &Guid) -> Option<*mut T> {
    let mut p: *mut c_void = null_mut();
    let s = unsafe { (bs.locate_protocol)(guid, null_mut(), &mut p) };
    (s == Status::SUCCESS && !p.is_null()).then_some(p.cast())
}

/// Handle `h`'s protocol `guid`.
pub unsafe fn protocol<T>(bs: &BootServices, h: Handle, guid: &Guid) -> Option<*mut T> {
    let mut p: *mut c_void = null_mut();
    let s = unsafe { (bs.handle_protocol)(h, guid, &mut p) };
    (s == Status::SUCCESS && !p.is_null()).then_some(p.cast())
}

/// Reads `f` on into `buf`: how much of it there was.
pub unsafe fn fill(f: *mut FileProtocolV1, buf: &mut [u8]) -> Result<usize, Status> {
    let mut got = 0;
    while got < buf.len() {
        // Some firmware fails at more, and at every read after (https://github.com/systemd/systemd/issues/25911).
        let mut n = (buf.len() - got).min(1 << 20);
        ok(unsafe { ((*f).read)(f, &mut n, buf[got..].as_mut_ptr().cast()) })?;
        if n == 0 {
            break;
        }
        got += n;
    }
    Ok(got)
}

/// Handle `h`'s device path, its nodes within bounds.
pub unsafe fn device_path<'a>(bs: &BootServices, h: Handle) -> Option<&'a [u8]> {
    unsafe { crate::devpath::of(protocol::<DevicePathProtocol>(bs, h, &DevicePathProtocol::GUID)?) }
}

/// Whether U-Boot stands in for the firmware.
pub fn uboot(st: &SystemTable) -> bool {
    let v = st.firmware_vendor;
    !v.is_null() && (0..10).all(|i| unsafe { *v.add(i) } == b"Das U-Boot"[i] as u16)
}

/// Whether the firmware enforces Secure Boot: SecureBoot is 1, or there but does not read, and SetupMode is not 1.
pub fn enforced(st: &SystemTable) -> bool {
    enforcing(byte(st, &b"SecureBoot\0".map(u16::from)), byte(st, &b"SetupMode\0".map(u16::from)))
}

/// Whether the firmware takes new Secure Boot keys.
pub fn setup_mode(st: &SystemTable) -> bool {
    byte(st, &b"SetupMode\0".map(u16::from)) == Ok(1) || byte(st, &b"AuditMode\0".map(u16::from)) == Ok(1)
}

fn enforcing(secure_boot: Result<u8, Status>, setup_mode: Result<u8, Status>) -> bool {
    let on = match secure_boot {
        Ok(v) => v == 1,
        Err(s) => s != Status::NOT_FOUND,
    };
    on && setup_mode != Ok(1)
}

/// The global variable `name` (with its NUL), one byte.
fn byte(st: &SystemTable, name: &[u16]) -> Result<u8, Status> {
    let (mut v, mut n, mut attr) = (0u8, 1, Default::default());
    let rt = unsafe { &*st.runtime_services };
    let s = unsafe { (rt.get_variable)(name.as_ptr(), &VariableVendor::GLOBAL_VARIABLE.0, &mut attr, &mut n, &mut v) };
    ok(s).map(|()| v)
}

/// LocateHandleBuffer's, freed on drop.
pub struct Handles<'a> {
    bs: &'a BootServices,
    list: *mut Handle,
    n: usize,
}

impl<'a> Handles<'a> {
    /// Every handle, or those with `proto`.
    pub fn new(bs: &'a BootServices, proto: Option<&Guid>) -> Self {
        const ALL_HANDLES: i32 = 0;
        const BY_PROTOCOL: i32 = 2;
        let (ty, proto) = proto.map_or((ALL_HANDLES, null()), |g| (BY_PROTOCOL, g as *const Guid));
        let (mut n, mut list) = (0, null_mut());
        if unsafe { (bs.locate_handle_buffer)(ty, proto, null(), &mut n, &mut list) } != Status::SUCCESS {
            (n, list) = (0, null_mut());
        }
        Handles { bs, list, n }
    }

    pub fn iter(&self) -> impl Iterator<Item = Handle> + '_ {
        (0..self.n).map(|i| unsafe { *self.list.add(i) })
    }
}

impl Drop for Handles<'_> {
    fn drop(&mut self) {
        if !self.list.is_null() {
            let _ = unsafe { (self.bs.free_pool)(self.list.cast()) };
        }
    }
}

/// Connects every controller, recursively: drivers started since, or disks a fast boot left alone, take effect.
pub fn connect_all(bs: &BootServices) {
    for h in Handles::new(bs, None).iter() {
        let _ = unsafe { (bs.connect_controller)(h, null_mut(), null(), Boolean(1)) };
    }
}

/// The firmware's configuration tables.
pub fn tables(st: &SystemTable) -> &[ConfigurationTable] {
    if st.configuration_table.is_null() {
        return &[];
    }
    unsafe { core::slice::from_raw_parts(st.configuration_table, st.number_of_configuration_table_entries) }
}

const SMBIOS: Guid = guid!("eb9d2d31-2d88-11d3-9a16-0090273fc14d");
const SMBIOS3: Guid = guid!("f2fd1544-9794-4a2c-992e-e5bbcf20e394");

/// The firmware's SMBIOS table.
pub fn smbios(st: &SystemTable) -> Option<&'static [u8]> {
    // The entry point's size, and in it the table's size and address, each with its own size.
    let entry = |g, size, (len, len_n), (at, at_n)| {
        let p = tables(st).iter().find(|t| t.vendor_guid == g)?.vendor_table as *const u8;
        let e = unsafe { core::slice::from_raw_parts(p, size) };
        Some((gpt::le(e, at, at_n) as *const u8, gpt::le(e, len, len_n) as usize))
    };
    let table = entry(SMBIOS3, 0x18, (0x0c, 4), (0x10, 8)).or_else(|| entry(SMBIOS, 0x1f, (0x16, 2), (0x18, 4)));
    table.filter(|(p, _)| !p.is_null()).map(|(p, len)| unsafe { core::slice::from_raw_parts(p, len) })
}

pub fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

pub fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secure_boot_enforced() {
        assert!(enforcing(Ok(1), Ok(0)) && enforcing(Ok(1), Err(Status::NOT_FOUND)));
        assert!(!enforcing(Ok(1), Ok(1)), "setup mode");
        assert!(!enforcing(Ok(0), Ok(0)) && !enforcing(Err(Status::NOT_FOUND), Ok(0)));
        // There but not read: on, so a given command line does not replace .cmdline, a loader's initrd is left out
        // and uboot-shim's hook is not called.
        assert!(enforcing(Err(Status::DEVICE_ERROR), Ok(0)) && enforcing(Err(Status::BUFFER_TOO_SMALL), Ok(0)));
    }

    #[test]
    fn no_configuration_tables() {
        let st = SystemTable { number_of_configuration_table_entries: 3, ..Default::default() };
        assert!(tables(&st).is_empty());
    }
}
