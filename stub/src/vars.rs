//! The boot loader interface's EFI variables, as systemd-stub sets them (and systemd-boot, where no loader did);
//! StubDevicePartMBR, psboot's own (under its vendor GUID), names an MBR partition as Linux's PARTUUID does, where
//! StubDevicePartUUID cannot.
use crate::Role;
use crate::addon::file_path;
use crate::devpath::Node;
use crate::efi::{self, le16, le32};
use crate::file::{File, names};
use crate::security::SHIM_LOCK;
use crate::text::{Path, Text};
use crate::time::Clock;
use crate::{devpath, fwupdate, tpm};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::null_mut;
use psboot_formats::bls::entry_file;
use uefi_raw::protocol::device_path::{DeviceSubType, DeviceType};
use uefi_raw::protocol::file_system::SimpleFileSystemProtocol;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::{RuntimeServices, VariableAttributes, VariableVendor};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Handle, Status, guid};

pub const LOADER: Guid = guid!("4a67b082-0a4c-41cf-b6c7-440b29bb8c4f");
const HII_DATABASE: Guid = guid!("ef9fc172-a1b2-4693-b327-6d32fc416042");
/// EFI_HII_KEYBOARD_LAYOUT's LayoutLength and LayoutDescriptorStringOffset, and its fixed part's size.
const LAYOUT_LENGTH: usize = 0;
const LAYOUT_DESCRIPTIONS: usize = 18;
const LAYOUT_HEADER: usize = 23;

#[repr(C)]
struct HiiDatabase {
    calls: [usize; 8],
    keyboard_layout: unsafe extern "efiapi" fn(*mut HiiDatabase, *const Guid, *mut u16, *mut u8) -> Status,
}

/// The firmware's keyboard layout, as the language tag of its first description (RFC 4646, "de-DE"), as
/// systemd-boot reports it. Many firmwares have none (U-Boot's HII database has no keyboard layouts).
unsafe fn keyboard_layout(bs: &BootServices) -> Option<Text> {
    unsafe {
        let db = efi::locate::<HiiDatabase>(bs, &HII_DATABASE)?;
        let mut len = 0u16;
        let s = ((*db).keyboard_layout)(db, null_mut(), &mut len, null_mut());
        if s != Status::BUFFER_TOO_SMALL || (len as usize) < LAYOUT_HEADER {
            return None;
        }
        let buf = crate::efi::pages(bs, len as usize).ok()?;
        let mut got = len;
        if ((*db).keyboard_layout)(db, null_mut(), &mut got, buf) != Status::SUCCESS || got != len {
            return None;
        }
        // At the descriptions: a count, then UCS-2 "<language> <description>".
        let b = core::slice::from_raw_parts(buf, len as usize);
        let off = le32(b, LAYOUT_DESCRIPTIONS)? as usize;
        if le16(b, LAYOUT_LENGTH)? != len || le16(b, off)? == 0 {
            return None;
        }
        let mut t = Text::new();
        for i in 0.. {
            match le16(b, off + 2 + 2 * i)? {
                0x20 if i > 0 => return Some(t),
                0 | 0x20 => return None,
                c => _ = t.push(c),
            }
        }
        None
    }
}

/// The partition on the device's path, as text: a GPT one's GUID, or (true) an MBR one's disk signature and
/// number as Linux's PARTUUID has it.
unsafe fn partition(bs: &BootServices, li: &LoadedImageProtocol) -> Option<(Text, bool)> {
    let hd = devpath::hard_drive(unsafe { node(bs, li, DeviceType::MEDIA, DeviceSubType::MEDIA_HARD_DRIVE) }?)?;
    let (n, g) = (hd.partition_number, hd.partition_signature);
    let be = |r: core::ops::Range<usize>| g[r].iter().fold(0, |v, &b| v << 8 | b as u64);
    let le = |r: core::ops::Range<usize>| g[r].iter().rev().fold(0, |v, &b| v << 8 | b as u64);
    let mut t = Text::new();
    match hd.signature_type {
        devpath::SIGNATURE_GUID => {
            let dash = b'-' as u16;
            t.hex(le(0..4), 8).push(dash).hex(le(4..6), 4).push(dash).hex(le(6..8), 4).push(dash);
            t.hex(be(8..10), 4).push(dash).hex(be(10..16), 12);
            Some((t, false))
        }
        devpath::SIGNATURE_MBR if le(0..4) != 0 && n < 256 => {
            Some((*t.hex(le(0..4), 8).push(b'-' as u16).hex(n as u64, 2), true))
        }
        _ => None,
    }
}

/// The first node of `ty` and `sub` on the path of the device the image came from.
unsafe fn node<'a>(
    bs: &BootServices,
    li: &LoadedImageProtocol,
    ty: DeviceType,
    sub: DeviceSubType,
) -> Option<Node<'a>> {
    if li.device_handle.is_null() {
        return None;
    }
    devpath::nodes(unsafe { efi::device_path(bs, li.device_handle) }?).find(|n| n.is(ty, sub))
}

/// The URL it was loaded from over HTTP: the URI node.
pub unsafe fn uri<'a>(bs: &'a BootServices, li: &LoadedImageProtocol) -> Option<&'a [u8]> {
    let uri = unsafe { node(bs, li, DeviceType::MESSAGING, DeviceSubType::MESSAGING_URI) }?.data;
    (!uri.is_empty()).then_some(uri)
}

/// [`uri`] as UCS-2 with its NUL in `out`. None when there is none, or it does not fit.
unsafe fn url<'a>(bs: &BootServices, li: &LoadedImageProtocol, out: &'a mut [u16; 1024]) -> Option<&'a [u16]> {
    let uri = unsafe { uri(bs, li) }?;
    if uri.len() >= out.len() {
        return None;
    }
    for (o, &c) in out.iter_mut().zip(uri) {
        *o = c as u16;
    }
    out[uri.len()] = 0;
    Some(&out[..=uri.len()])
}

/// The value of `vendor`'s variable `name`.
pub unsafe fn read(st: &SystemTable, vendor: &Guid, name: &str) -> Option<Vec<u8>> {
    Some(unsafe { read_all(st, vendor, name) }?.1)
}

/// The attributes and the value of `vendor`'s variable `name`.
pub unsafe fn read_all(st: &SystemTable, vendor: &Guid, name: &str) -> Option<(VariableAttributes, Vec<u8>)> {
    let name = ucs2(name);
    let rt = unsafe { &*st.runtime_services };
    let (mut v, mut attr) = (vec![], VariableAttributes::empty());
    // Its size, then all of it.
    for _ in 0..2 {
        let mut len = v.len();
        match unsafe { (rt.get_variable)(name.as_ptr(), vendor, &mut attr, &mut len, v.as_mut_ptr()) } {
            Status::BUFFER_TOO_SMALL => v.resize(len, 0),
            Status::SUCCESS => {
                v.truncate(len);
                return Some((attr, v));
            }
            _ => return None,
        }
    }
    None
}

/// The names of `vendor`'s variables.
pub unsafe fn names_of(st: &SystemTable, vendor: &Guid) -> Vec<String> {
    let (mut all, mut name, mut of) = (vec![], vec![0u16; 256], Guid::ZERO);
    loop {
        let mut len = size_of_val(&name[..]);
        match unsafe { ((*st.runtime_services).get_next_variable_name)(&mut len, name.as_mut_ptr(), &mut of) } {
            Status::SUCCESS if of == *vendor => {
                all.extend(String::from_utf16(name.split(|&c| c == 0).next().unwrap_or_default()));
            }
            Status::SUCCESS => {}
            Status::BUFFER_TOO_SMALL if len > size_of_val(&name[..]) => name.resize(len.div_ceil(2), 0),
            _ => return all,
        }
    }
}

/// A text variable of the loader's, up to its NUL.
pub unsafe fn text(st: &SystemTable, name: &str) -> Option<String> {
    let v = unsafe { read(st, &LOADER, name) }?;
    let v: Vec<u16> = v.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    String::from_utf16(&v).ok()
}

/// `s` with its NUL.
pub fn ucs2(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Sets `name` (with its NUL) to `value` for this boot; unless `always`, only when it is not set. Whether
/// it did.
unsafe fn set<T>(rt: &RuntimeServices, name: &[u16], value: &[T], always: bool) -> bool {
    unsafe { set_in(rt, &LOADER, name, value, always) }
}

/// [`set`], under `vendor`.
unsafe fn set_in<T>(rt: &RuntimeServices, vendor: &Guid, name: &[u16], value: &[T], always: bool) -> bool {
    unsafe {
        let (mut n, mut attr) = (0, VariableAttributes::empty());
        if always || (rt.get_variable)(name.as_ptr(), vendor, &mut attr, &mut n, null_mut()) == Status::NOT_FOUND {
            let attr = VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS;
            return (rt.set_variable)(name.as_ptr(), vendor, attr, size_of_val(value), value.as_ptr().cast())
                == Status::SUCCESS;
        }
        false
    }
}

/// Removes `name` (with its NUL), whatever its attributes, when it is there.
unsafe fn unset(rt: &RuntimeServices, name: &[u16]) {
    unsafe {
        let (mut n, mut attr) = (0, VariableAttributes::empty());
        if (rt.get_variable)(name.as_ptr(), &LOADER, &mut attr, &mut n, null_mut()) == Status::BUFFER_TOO_SMALL {
            let _ = (rt.set_variable)(name.as_ptr(), &LOADER, VariableAttributes::empty(), 0, null_mut());
        }
    }
}

/// Removes `vendor`'s variable `name`, by the attributes it has, as some firmwares want.
#[cfg_attr(not(target_os = "uefi"), allow(dead_code))]
pub unsafe fn erase(st: &SystemTable, vendor: &Guid, name: &str) {
    if let Some((attr, _)) = unsafe { read_all(st, vendor, name) } {
        let _ = unsafe { set_as(st, vendor, name, attr, &[]) };
    }
}

/// Removes what psboot sets from Linux and systemd-boot for one boot only, when an earlier boot with psboot as the
/// loader left it non-volatile: another loader cannot set its volatile one over it. A volatile one it just set
/// stays.
pub unsafe fn forget_earlier(st: &SystemTable, bs: &BootServices) {
    unsafe {
        let rt = &*st.runtime_services;
        unset_non_volatile(rt, bs, &b"LoaderEntries\0".map(u16::from));
        unset_non_volatile(rt, bs, &b"LoaderEntrySelected\0".map(u16::from));
        unset_non_volatile(rt, bs, &b"LoaderBootCountPath\0".map(u16::from));
    }
}

/// Removes `name` (with its NUL) when it is non-volatile.
unsafe fn unset_non_volatile(rt: &RuntimeServices, bs: &BootServices, name: &[u16]) {
    unsafe {
        if attributes(rt, bs, name).is_ok_and(|a| a.contains(VariableAttributes::NON_VOLATILE)) {
            let _ = (rt.set_variable)(name.as_ptr(), &LOADER, VariableAttributes::empty(), 0, null_mut());
        }
    }
}

/// The attributes of `name` (with its NUL), as a whole read of it reports.
unsafe fn attributes(rt: &RuntimeServices, bs: &BootServices, name: &[u16]) -> Result<VariableAttributes, Status> {
    unsafe {
        let (mut n, mut attr) = (0, VariableAttributes::empty());
        match (rt.get_variable)(name.as_ptr(), &LOADER, &mut attr, &mut n, null_mut()) {
            Status::BUFFER_TOO_SMALL => {}
            s => return Err(s),
        }
        let len = n;
        let buf = efi::pages(bs, len)?;
        let read = (rt.get_variable)(name.as_ptr(), &LOADER, &mut attr, &mut n, buf.cast());
        efi::free_pages(bs, buf, len);
        efi::ok(read).map(|()| attr)
    }
}

/// Whether this stub is the boot loader, from a read of LoaderInfo: no loader set it this boot. A non-volatile one
/// is left from an earlier boot or by an OS, and is to be removed (true).
fn role(info: Result<VariableAttributes, Status>) -> (Role, bool) {
    match info {
        Err(Status::NOT_FOUND) => (Role::Loader, false),
        Ok(a) if a.contains(VariableAttributes::NON_VOLATILE) => (Role::Loader, true),
        _ => (Role::Stub, false),
    }
}

/// What LoaderTimeInitUSec was counted by, as the boot loader.
static mut CLOCK: Option<Clock> = None;

/// When psboot's kernel starts, as LoaderTimeInitUSec counts, under psboot's vendor GUID: psboot adds its own
/// time to it for LoaderTimeExecUSec.
pub unsafe fn starting(st: &SystemTable) {
    if let Some(c) = unsafe { CLOCK } {
        let at = *Text::new().num(c.usec(None), 1);
        unsafe { set_in(&*st.runtime_services, &efi::PSBOOT, &b"StubTimeExecUSec\0".map(u16::from), at.get(), true) };
    }
}

/// What the OS that boots from here is told, as systemd-boot tells it: the `entries`, the one `selected`, the file
/// `counted` whose name counts this boot, and when the OS starts. For this boot only.
pub unsafe fn direct(st: &SystemTable, bs: &BootServices, entries: &[String], selected: &str, counted: Option<&str>) {
    unsafe {
        let rt = &*st.runtime_services;
        forget_earlier(st, bs);
        let list: Vec<u16> = entries.iter().flat_map(|e| ucs2(e)).collect();
        set(rt, &ucs2("LoaderEntries"), &list, true);
        set(rt, &ucs2("LoaderEntrySelected"), &ucs2(selected), true);
        if let Some(path) = counted {
            set(rt, &ucs2("LoaderBootCountPath"), &ucs2(path), true);
        }
        if let Some(c) = CLOCK {
            set(rt, &ucs2("LoaderTimeExecUSec"), Text::new().num(c.usec(None), 1).get(), true);
        }
    }
}

/// Removes what [`direct`] set: the OS did not start, and psboot's Linux does.
pub unsafe fn undo_direct(st: &SystemTable) {
    for name in ["LoaderEntries", "LoaderEntrySelected", "LoaderBootCountPath", "LoaderTimeExecUSec"] {
        unsafe { unset(&*st.runtime_services, &ucs2(name)) };
    }
}

/// The menu for the next boot only.
pub const MENU_ONCE: &str = "LoaderConfigTimeoutOneShot";

/// LoaderEntryOneShot was taken.
pub unsafe fn forget_one_shot(st: &SystemTable) {
    unsafe { unset(&*st.runtime_services, &ucs2("LoaderEntryOneShot")) };
}

/// For a boot loader that starts from here: it boots its own `entry`, without its menu. For this boot only.
pub unsafe fn one_shot(st: &SystemTable, entry: &str) {
    for (name, text) in [("LoaderEntryOneShot", entry), (MENU_ONCE, "menu-disabled")] {
        // One that is there may be non-volatile, and is not to be set as another.
        unsafe {
            let _ = keep(st, name, None);
            set(&*st.runtime_services, &ucs2(name), &ucs2(text), true);
        }
    }
}

/// LoaderEntryLastBooted, which outlives this boot.
pub unsafe fn save_last(st: &SystemTable, id: &str) {
    let _ = unsafe { keep(st, "LoaderEntryLastBooted", Some(id)) };
}

/// A variable's that outlives this boot.
const KEPT: VariableAttributes = VariableAttributes::NON_VOLATILE
    .union(VariableAttributes::BOOTSERVICE_ACCESS)
    .union(VariableAttributes::RUNTIME_ACCESS);

/// Sets the loader's `name`, which outlives this boot, or without a `text` removes it if it is there.
pub unsafe fn keep(st: &SystemTable, name: &str, text: Option<&str>) -> Result<(), Status> {
    let (name, text) = (ucs2(name), text.map(ucs2).unwrap_or_default());
    let attr = match text.is_empty() {
        true => VariableAttributes::empty(),
        false => KEPT,
    };
    let set = unsafe { (*st.runtime_services).set_variable };
    match unsafe { set(name.as_ptr(), &LOADER, attr, size_of_val(&text[..]), text.as_ptr().cast()) } {
        Status::NOT_FOUND if text.is_empty() => Ok(()),
        s => efi::ok(s),
    }
}

/// Sets `vendor`'s variable `name`.
#[cfg_attr(not(target_os = "uefi"), allow(dead_code))]
pub unsafe fn set_as(
    st: &SystemTable,
    vendor: &Guid,
    name: &str,
    attr: VariableAttributes,
    data: &[u8],
) -> Result<(), Status> {
    let set = unsafe { (*st.runtime_services).set_variable };
    efi::ok(unsafe { set(ucs2(name).as_ptr(), vendor, attr, data.len(), data.as_ptr()) })
}

/// Sets the firmware's variable `name`, which outlives this boot.
#[cfg_attr(not(target_os = "uefi"), allow(dead_code))]
pub unsafe fn set_firmware(st: &SystemTable, name: &str, data: &[u8]) -> Result<(), Status> {
    unsafe { set_as(st, &VariableVendor::GLOBAL_VARIABLE.0, name, KEPT, data) }
}

/// The next start goes into the firmware's setup, once.
#[cfg_attr(not(target_os = "uefi"), allow(dead_code))]
pub unsafe fn to_setup(st: &SystemTable) -> Result<(), Status> {
    const INDICATIONS: &str = "OsIndications";
    let global = VariableVendor::GLOBAL_VARIABLE.0;
    let now = unsafe { read(st, &global, INDICATIONS) }.and_then(|v| Some(u64::from_le_bytes(v.try_into().ok()?)));
    unsafe { set_firmware(st, INDICATIONS, &(now.unwrap_or(0) | 1).to_le_bytes()) }
}

/// Why this stub left the boot to psboot's Linux but for `psboot.direct=0`: StubNotDirect under psboot's
/// vendor GUID, for psboot's log.
pub unsafe fn not_direct(st: &SystemTable, why: &str) {
    unsafe { set_in(&*st.runtime_services, &efi::PSBOOT, &ucs2("StubNotDirect"), &ucs2(why), true) };
}

/// The words this stub added to the kernel's arguments, for psboot not to pass on: StubOptionsAdded under psboot's
/// vendor GUID, removed first whatever its attributes. Whether it was set.
pub unsafe fn added(st: &SystemTable, words: Option<&[u8]>) -> bool {
    unsafe {
        let rt = &*st.runtime_services;
        let name = b"StubOptionsAdded\0".map(u16::from);
        let _ = (rt.set_variable)(name.as_ptr(), &efi::PSBOOT, VariableAttributes::empty(), 0, null_mut());
        words.is_some_and(|w| set_in(rt, &efi::PSBOOT, &name, Text::new().ascii(w).get(), true))
    }
}

/// systemd's efivars.h. The loader's are psboot's, for LoaderFeatures when this stub is the boot loader; of the
/// stub's, credentials, extensions and the SMBIOS command line are psboot's (crates/loader/psboot-core/src/extras.rs).
mod feature {
    pub const LOADER_CONFIG_TIMEOUT: u64 = 1 << 0;
    pub const LOADER_CONFIG_TIMEOUT_ONE_SHOT: u64 = 1 << 1;
    pub const LOADER_ENTRY_DEFAULT: u64 = 1 << 2;
    pub const LOADER_ENTRY_ONESHOT: u64 = 1 << 3;
    pub const LOADER_BOOT_COUNTING: u64 = 1 << 4;
    pub const LOADER_XBOOTLDR: u64 = 1 << 5;
    pub const LOADER_RANDOM_SEED: u64 = 1 << 6;
    pub const LOADER_LOAD_DRIVER: u64 = 1 << 7;
    pub const LOADER_SORT_KEY: u64 = 1 << 8;
    pub const LOADER_SAVED_ENTRY: u64 = 1 << 9;
    pub const LOADER_DEVICETREE: u64 = 1 << 10;
    pub const LOADER_SECUREBOOT_ENROLL: u64 = 1 << 11;
    pub const LOADER_RETAIN_SHIM: u64 = 1 << 12;
    pub const LOADER_MENU_DISABLE: u64 = 1 << 13;
    pub const LOADER_MULTI_PROFILE_UKI: u64 = 1 << 14;
    pub const LOADER_REPORT_URL: u64 = 1 << 15;
    pub const LOADER_TYPE1_UKI: u64 = 1 << 16;
    pub const LOADER_TYPE1_UKI_URL: u64 = 1 << 17;
    pub const LOADER_TPM2_ACTIVE_PCR_BANKS: u64 = 1 << 18;
    pub const LOADER_ENTRY_PREFERRED: u64 = 1 << 19;
    pub const LOADER_KEYBOARD_LAYOUT: u64 = 1 << 20;
    pub const LOADER_SMBIOS_MEASURED: u64 = 1 << 21;
    pub const LOADER_FACTORY_RESET_VARIABLES: u64 = 1 << 22;
    pub const LOADER_FIRMWARE_UPDATE: u64 = 1 << 23;
    pub const LOADER_ENTRY_ADDONS: u64 = 1 << 24;
    pub const LOADER_TYPE1_EFI_NEXT_BOOT: u64 = 1 << 25;

    pub const STUB_REPORT_BOOT_PARTITION: u64 = 1 << 0;
    pub const STUB_PICK_UP_CREDENTIALS: u64 = 1 << 1;
    pub const STUB_PICK_UP_SYSEXTS: u64 = 1 << 2;
    pub const STUB_THREE_PCRS: u64 = 1 << 3;
    pub const STUB_RANDOM_SEED: u64 = 1 << 4;
    pub const STUB_CMDLINE_ADDONS: u64 = 1 << 5;
    pub const STUB_CMDLINE_SMBIOS: u64 = 1 << 6;
    pub const STUB_DEVICETREE_ADDONS: u64 = 1 << 7;
    pub const STUB_PICK_UP_CONFEXTS: u64 = 1 << 8;
    pub const STUB_MULTI_PROFILE_UKI: u64 = 1 << 9;
    pub const STUB_REPORT_STUB_PARTITION: u64 = 1 << 10;
    pub const STUB_REPORT_URL: u64 = 1 << 11;
    pub const STUB_SMBIOS_MEASURED: u64 = 1 << 12;
    pub const STUB_ENTRY_ADDONS: u64 = 1 << 13;
}

use feature::*;

const LOADER_FEATURES: u64 = LOADER_CONFIG_TIMEOUT
    | LOADER_CONFIG_TIMEOUT_ONE_SHOT
    | LOADER_ENTRY_DEFAULT
    | LOADER_ENTRY_ONESHOT
    | LOADER_BOOT_COUNTING
    | LOADER_XBOOTLDR
    | LOADER_RANDOM_SEED
    | LOADER_LOAD_DRIVER
    | LOADER_SORT_KEY
    | LOADER_SAVED_ENTRY
    // psboot installs a DeviceTree on arm64 only (crates/loader/psboot-core/src/devicetree.rs).
    | if cfg!(target_arch = "aarch64") { LOADER_DEVICETREE } else { 0 }
    | LOADER_SECUREBOOT_ENROLL
    | LOADER_RETAIN_SHIM
    | LOADER_MENU_DISABLE
    | LOADER_MULTI_PROFILE_UKI
    | LOADER_REPORT_URL
    | LOADER_TYPE1_UKI
    | LOADER_TYPE1_UKI_URL
    | LOADER_TPM2_ACTIVE_PCR_BANKS
    | LOADER_ENTRY_PREFERRED
    | LOADER_KEYBOARD_LAYOUT
    | LOADER_SMBIOS_MEASURED
    | LOADER_ENTRY_ADDONS
    | LOADER_TYPE1_EFI_NEXT_BOOT;

const STUB_FEATURES: u64 = STUB_REPORT_BOOT_PARTITION
    | STUB_PICK_UP_CREDENTIALS
    | STUB_PICK_UP_SYSEXTS
    | STUB_THREE_PCRS
    | STUB_RANDOM_SEED
    | STUB_CMDLINE_ADDONS
    | STUB_CMDLINE_SMBIOS
    | STUB_DEVICETREE_ADDONS
    | STUB_PICK_UP_CONFEXTS
    | STUB_MULTI_PROFILE_UKI
    | STUB_REPORT_STUB_PARTITION
    | STUB_REPORT_URL
    | STUB_SMBIOS_MEASURED
    | STUB_ENTRY_ADDONS;

const ESRT: Guid = guid!("b122a263-3661-4f68-9929-78f8b0d62180");
/// EFI_SYSTEM_RESOURCE_TABLE's header, an entry, and in it FwType (1: the system's firmware) and
/// LastAttemptStatus (0: it went well).
const ESRT_HEADER: usize = 16;
const ESRT_ENTRY: usize = 40;
const ESRT_TYPE: usize = 16;
const ESRT_STATUS: usize = 36;

/// Whether the last update of the system's firmware failed, as systemd-boot reads it from the ESRT.
fn firmware_update_failed(st: &SystemTable) -> bool {
    let t = crate::efi::tables(st);
    let Some(p) = t.iter().find(|t| t.vendor_guid == ESRT).map(|t| t.vendor_table as *const u8) else { return false };
    let count = le32(unsafe { core::slice::from_raw_parts(p, ESRT_HEADER) }, 0).unwrap_or(0) as usize;
    let entries = unsafe { core::slice::from_raw_parts(p.add(ESRT_HEADER), count.min(64) * ESRT_ENTRY) };
    let system = entries.chunks_exact(ESRT_ENTRY).find(|e| le32(e, ESRT_TYPE) == Some(1));
    system.is_some_and(|e| le32(e, ESRT_STATUS) != Some(0))
}

/// `psboot.dir=` for the partition of the image `li`, as the variables name it, for a Linux that cannot read
/// those: of printable ASCII without spaces, else none.
pub unsafe fn dir_option(bs: &BootServices, li: &LoadedImageProtocol) -> Option<&'static [u8]> {
    let (part, _) = unsafe { partition(bs, li) }?;
    let chars = b"psboot.dir=PARTUUID=".iter().map(|&b| b as u16).chain(part.chars().iter().copied());
    let len = chars.clone().count();
    if !chars.clone().all(|c| (0x21..0x7f).contains(&c)) {
        return None;
    }
    let b = unsafe { core::slice::from_raw_parts_mut(efi::pages(bs, len).ok()?, len) };
    b.iter_mut().zip(chars).for_each(|(b, c)| *b = c as u8);
    Some(b)
}

/// `psboot.disk_first` for an image `li` from a disk whose drivers psboot knows by their kind alone: NVMe, SATA, SCSI
/// or ATA, and not over USB.
pub unsafe fn disk_first(bs: &BootServices, li: &LoadedImageProtocol) -> Option<&'static [u8]> {
    let handle = Some(li.device_handle).filter(|h| !h.is_null())?;
    disk_first_on(unsafe { efi::device_path(bs, handle) }?)
}

fn disk_first_on(path: &[u8]) -> Option<&'static [u8]> {
    use DeviceSubType as S;
    let has = |subs: &[S]| devpath::nodes(path).any(|n| subs.iter().any(|&s| n.is(DeviceType::MESSAGING, s)));
    if devpath::on_usb(path) {
        None
    } else if has(&[S::MESSAGING_NVME_NAMESPACE]) {
        Some(b"psboot.disk_first=nvme")
    } else {
        has(&[S::MESSAGING_SATA, S::MESSAGING_SCSI, S::MESSAGING_ATAPI]).then_some(b"psboot.disk_first=1")
    }
}

/// Whether the entries are GRUB's: it has its configuration on psboot's partition, and no file system the firmware
/// reads on that disk has any where systemd-boot looks. bootc's composefs backend goes by LoaderInfo for where it keeps
/// its own: on the ESP with a name that has "systemd-boot" in it, else in the root's /boot.
unsafe fn for_grub(bs: &BootServices, li: &LoadedImageProtocol) -> bool {
    let grub = |esp: File| {
        let dirs = names(bs, &esp, "\\EFI", |_, is_dir| is_dir).unwrap_or_default();
        dirs.iter().any(|d| esp.has(&format!("\\EFI\\{d}\\grub.cfg")))
    };
    let entries = |root: File| {
        let conf = |n: &str, is_dir: bool| !is_dir && entry_file(&n.to_lowercase(), "conf");
        names(bs, &root, "\\loader\\entries", conf).is_none_or(|v| !v.is_empty())
    };
    let root = |h| unsafe { File::root(bs, h) };
    let disk = |h| unsafe { efi::device_path(bs, h) }.map(devpath::disk);
    let own = disk(li.device_handle);
    let here = |&h: &Handle| disk(h) == own;
    root(li.device_handle).is_some_and(grub)
        && !efi::Handles::new(bs, Some(&SimpleFileSystemProtocol::GUID))
            .iter()
            .filter(here)
            .filter_map(root)
            .any(entries)
}

/// Sets them; whether this stub is the boot loader, which it is `alone`. `start`: the counter at its start.
pub unsafe fn export(
    st: &SystemTable,
    bs: &BootServices,
    li: &LoadedImageProtocol,
    profile: usize,
    start: u64,
    alone: bool,
) -> Role {
    unsafe {
        let rt = &*st.runtime_services;
        let info = b"LoaderInfo\0".map(u16::from);
        let (role, leftover) = role(attributes(rt, bs, &info));
        let role = if alone { Role::Loader } else { role };
        if leftover {
            unset(rt, &info);
        }
        let loader = role == Role::Loader;
        if loader {
            set(rt, &info, &ucs2(if for_grub(bs, li) { "psboot" } else { "psboot (systemd-boot compatible)" }), true);
            let mut features = LOADER_FEATURES;
            // Asked about first, for which U-Boot misses keyboards.
            if !efi::uboot(st) {
                features |= LOADER_FACTORY_RESET_VARIABLES;
            }
            if fwupdate::disk(st, bs, li).is_some() {
                features |= LOADER_FIRMWARE_UPDATE;
            }
            set(rt, &b"LoaderFeatures\0".map(u16::from), &[features], true);
            // systemd-boot's, at its start. LoaderTimeExecUSec is psboot's (crates/loader/psboot/src/bli.rs): one there
            // now is an earlier boot's, from U-Boot's file.
            if let Some(c) = Clock::new(bs, start) {
                set(rt, &b"LoaderTimeInitUSec\0".map(u16::from), Text::new().num(c.usec(Some(start)), 1).get(), true);
                CLOCK = Some(c);
            }
            unset(rt, &b"LoaderTimeExecUSec\0".map(u16::from));
            // shim keeps its protocol for the addons when this image starts the kernel.
            if efi::locate::<c_void>(bs, &SHIM_LOCK).is_some() {
                let attr = VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS;
                let name = b"ShimRetainProtocol\0".map(u16::from);
                let _ = (rt.set_variable)(name.as_ptr(), &SHIM_LOCK, attr, 1, [1u8].as_ptr().cast());
            }
            // psboot measures what it boots (crates/loader/psboot/src/measure.rs), when these can no longer be set.
            if tpm::find(bs).is_some() {
                measured(st, true, true, true);
            }
            // systemd-boot's text, as it spells it: psboot then starts on LoaderEntrySysFail.
            if firmware_update_failed(st) {
                set(rt, &b"LoaderSysFailReason\0".map(u16::from), &b"firmware-updare-failure\0".map(u16::from), true);
            }
        }
        let banks = *Text::new().ascii(b"0x").hex(tpm::active_banks(bs) as u64, 8);
        set(rt, &b"LoaderTpm2ActivePcrBanks\0".map(u16::from), banks.get(), false);
        if let Some(lang) = keyboard_layout(bs) {
            set(rt, &b"LoaderKeyboardLayout\0".map(u16::from), lang.get(), false);
        }
        let mut buf = [0; 1024];
        if let Some(u) = url(bs, li, &mut buf) {
            set(rt, &b"StubDeviceURL\0".map(u16::from), u, true);
            if loader {
                set(rt, &b"LoaderDeviceURL\0".map(u16::from), u, true);
            }
        }
        let stub = *Text::new().ascii(b"psboot-stub ").ascii(env!("CARGO_PKG_VERSION").as_bytes());
        set(rt, &b"StubInfo\0".map(u16::from), stub.get(), true);
        set(rt, &b"StubFeatures\0".map(u16::from), &[STUB_FEATURES], true);
        set(rt, &b"StubProfile\0".map(u16::from), Text::new().num(profile as u64, 1).get(), true);
        let info = *Text::new().ucs2(st.firmware_vendor).push(b' ' as u16).version(st.firmware_revision);
        set(rt, &b"LoaderFirmwareInfo\0".map(u16::from), info.get(), false);
        let kind = *Text::new().ascii(b"UEFI ").version(st.header.revision.0);
        set(rt, &b"LoaderFirmwareType\0".map(u16::from), kind.get(), false);
        let Some((part, mbr)) = partition(bs, li) else { return role };
        let part = part.get();
        let mut image = Path::new();
        let image = file_path(li.file_path, &mut image).then(|| image.get());
        if mbr {
            set_in(rt, &efi::PSBOOT, &b"StubDevicePartMBR\0".map(u16::from), part, true);
        } else {
            set(rt, &b"StubDevicePartUUID\0".map(u16::from), part, true);
            set(rt, &b"LoaderDevicePartUUID\0".map(u16::from), part, false);
        }
        if let Some(image) = image {
            set(rt, &b"StubImageIdentifier\0".map(u16::from), image, true);
            set(rt, &b"LoaderImageIdentifier\0".map(u16::from), image, false);
        }
        role
    }
}

/// The PCRs measured into, once they were.
pub unsafe fn measured(st: &SystemTable, image: bool, params: bool, smbios: bool) {
    unsafe {
        let rt = &*st.runtime_services;
        let pcr = |n: u32| *Text::new().num(n as u64, 1);
        if image {
            set(rt, &b"StubPcrKernelImage\0".map(u16::from), pcr(tpm::PCR_KERNEL_IMAGE).get(), true);
        }
        if params {
            set(rt, &b"StubPcrKernelParameters\0".map(u16::from), pcr(tpm::PCR_KERNEL_PARAMETERS).get(), true);
        }
        if smbios {
            set(rt, &b"LoaderPcrSMBIOS\0".map(u16::from), pcr(tpm::PCR_SMBIOS).get(), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_role_follows_the_read_of_loader_info() {
        let volatile = VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS;
        assert!(role(Err(Status::NOT_FOUND)) == (Role::Loader, false));
        assert!(role(Ok(volatile | VariableAttributes::NON_VOLATILE)) == (Role::Loader, true), "left over");
        assert!(role(Ok(volatile)) == (Role::Stub, false), "a loader's");
        assert!(role(Err(Status::DEVICE_ERROR)) == (Role::Stub, false));
    }

    #[test]
    fn a_plain_disk_is_no_usb_one() {
        // Each node: type, subtype, no data; the end.
        let path = |nodes: &[(u8, u8)]| -> Vec<u8> {
            nodes.iter().chain(&[(0x7f, 0xff)]).flat_map(|&(t, s)| [t, s, 4, 0]).collect()
        };
        let (pci, hd) = ((1, 1), (4, 1));
        let first = |nodes: &[(u8, u8)]| disk_first_on(&path(nodes));
        assert_eq!(first(&[pci, (3, 23), hd]), Some(&b"psboot.disk_first=nvme"[..]));
        for disk in [18, 2, 1] {
            assert_eq!(first(&[pci, (3, disk), hd]), Some(&b"psboot.disk_first=1"[..]), "{disk}");
        }
        assert_eq!(first(&[pci, (3, 5), hd]), None, "USB");
        assert_eq!(first(&[pci, (3, 5), (3, 2), hd]), None, "SCSI over USB");
        assert_eq!(first(&[pci, (3, 29), hd]), None, "eMMC");
        assert_eq!(first(&[pci, (3, 11), (3, 24)]), None, "a network's");
    }
}
