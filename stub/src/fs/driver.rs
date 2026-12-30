//! The firmware's driver of [`Volume`]s, so that the stub and what it starts read them as they read FAT. One of
//! `EFI/systemd/drivers/` that takes a partition goes first.
use super::{Bytes, Kind, Node, Volume, crypt, kind};
use crate::efi::{self, Handles};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use core::mem::offset_of;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use uefi_raw::protocol::block::BlockIoProtocol;
use uefi_raw::protocol::device_path::DevicePathProtocol;
use uefi_raw::protocol::disk::DiskIoProtocol;
use uefi_raw::protocol::driver::DriverBindingProtocol;
use uefi_raw::protocol::file_system::{
    FileAttribute, FileInfo, FileMode, FileProtocolRevision, FileProtocolV1, FileSystemInfo, SimpleFileSystemProtocol,
};
use uefi_raw::table::boot::{BootServices, InterfaceType};
use uefi_raw::{Boolean, Guid, Handle, Status};

#[repr(C)]
struct Driver {
    binding: DriverBindingProtocol,
    bs: *const BootServices,
}

/// The partition it was started on.
pub(super) struct Partition {
    disk: *const DiskIoProtocol,
    media: u32,
    len: u64,
    /// The firmware took it back, with files of it open.
    gone: Cell<bool>,
}

impl Bytes for Partition {
    fn len(&self) -> u64 {
        self.len
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> Result<(), Status> {
        if self.gone.get() {
            return Err(Status::NO_MEDIA);
        }
        efi::ok(unsafe { ((*self.disk).read_disk)(self.disk, self.media, at, buf.len(), buf.as_mut_ptr().cast()) })
    }
}

/// A volume, and the files open of it.
pub type Shared = Rc<RefCell<Volume>>;

#[repr(C)]
struct Mount {
    fs: SimpleFileSystemProtocol,
    on: Rc<Partition>,
    /// Its bytes, or those of the LUKS volume in it.
    bytes: Rc<dyn Bytes>,
    /// Read when it is first asked for.
    volume: RefCell<Option<Result<Shared, Status>>>,
}

impl Mount {
    fn volume(&self) -> Result<Shared, Status> {
        let open = || Volume::open(self.bytes.clone()).map(|v| Rc::new(RefCell::new(v)));
        self.volume.borrow_mut().get_or_insert_with(open).clone()
    }
}

#[repr(C)]
struct Open {
    file: FileProtocolV1,
    volume: Shared,
    path: String,
    node: Node,
    at: u64,
    /// Of a directory, once it is read.
    names: Option<Vec<String>>,
}

/// The one that was started.
static STARTED: AtomicPtr<Driver> = AtomicPtr::new(null_mut());

/// Starts the driver, on the partitions there are; those that come later get it from the firmware. [`end`] is to end it
/// before this program does.
pub unsafe fn begin(bs: &BootServices, image: Handle) {
    // The lowest version: after others.
    let binding =
        DriverBindingProtocol { supported, start, stop, version: 0, image_handle: image, driver_binding_handle: image };
    let driver = Box::into_raw(Box::new(Driver { binding, bs }));
    let (mut h, id) = (image, &DriverBindingProtocol::GUID);
    if unsafe { (bs.install_protocol_interface)(&mut h, id, InterfaceType::NATIVE_INTERFACE, driver.cast()) }
        != Status::SUCCESS
    {
        drop(unsafe { Box::from_raw(driver) });
        return;
    }
    STARTED.store(driver, Relaxed);
    let logical = |&h: &Handle| unsafe {
        efi::protocol::<BlockIoProtocol>(bs, h, &BlockIoProtocol::GUID)
            .is_some_and(|io| (*(*io).media).logical_partition.is_true())
    };
    for h in Handles::new(bs, Some(&BlockIoProtocol::GUID)).iter().filter(logical) {
        let _ = unsafe { (bs.connect_controller)(h, null_mut(), null(), Boolean(0)) };
    }
}

pub unsafe fn end() {
    let driver = STARTED.load(Relaxed);
    if driver.is_null() {
        return;
    }
    let (bs, image) = unsafe { (&*(*driver).bs, (*driver).binding.image_handle) };
    crypt::close(bs);
    for h in Handles::new(bs, Some(&SimpleFileSystemProtocol::GUID)).iter() {
        unsafe { leave(bs, h) };
    }
    STARTED.store(null_mut(), Relaxed);
    let _ = unsafe { (bs.uninstall_protocol_interface)(image, &DriverBindingProtocol::GUID, driver.cast()) };
}

/// Takes the driver off `h`, if it reads that.
pub(super) unsafe fn leave(bs: &BootServices, h: Handle) {
    let driver = STARTED.load(Relaxed);
    if !driver.is_null() && unsafe { mount(bs, h) }.is_some() {
        let _ = unsafe { (bs.disconnect_controller)(h, (*driver).binding.image_handle, null_mut()) };
    }
}

/// The [`Mount`] on `h`, if this driver reads it.
unsafe fn mount(bs: &BootServices, h: Handle) -> Option<*mut Mount> {
    let fs = unsafe { efi::protocol::<SimpleFileSystemProtocol>(bs, h, &SimpleFileSystemProtocol::GUID) }?;
    (unsafe { (*fs).open_volume } as usize == open_volume as *const () as usize).then_some(fs.cast())
}

/// The volume on `h`, if this driver reads it.
pub unsafe fn volume(bs: &BootServices, h: Handle) -> Option<Shared> {
    unsafe { (*mount(bs, h)?).volume().ok() }
}

/// The first `len` bytes of what is on `h`, if this driver reads it.
pub unsafe fn start_of(bs: &BootServices, h: Handle, len: usize) -> Option<Vec<u8>> {
    let mut b = vec![0; len];
    unsafe { (*mount(bs, h)?).bytes.read(0, &mut b).ok() }.map(|()| b)
}

/// The device `h` behind `disk`.
pub(super) unsafe fn device(bs: &BootServices, h: Handle, disk: *const DiskIoProtocol) -> Option<Partition> {
    let io = unsafe { efi::protocol::<BlockIoProtocol>(bs, h, &BlockIoProtocol::GUID) }?;
    let media = unsafe { &*(*io).media };
    let len = (media.last_block + 1).checked_mul(media.block_size.into()).filter(|_| media.media_present.is_true())?;
    Some(Partition { disk, media: media.media_id, len, gone: Cell::new(false) })
}

/// The partition `h` behind `disk`, and its bytes or those of the LUKS volume in it, if a [`Volume`] may be there.
unsafe fn partition(
    bs: &BootServices,
    h: Handle,
    disk: *const DiskIoProtocol,
) -> Option<(Rc<Partition>, Rc<dyn Bytes>)> {
    let p = Rc::new(unsafe { device(bs, h, disk) }?);
    let bytes = crypt::inside(h, &p).unwrap_or_else(|| p.clone());
    kind(&*bytes).map(|_| (p, bytes))
}

const BY_DRIVER: u32 = 0x10;

/// Runs `f` with the partition `h`, which stays this driver's where that and `keep` say so.
unsafe fn with(
    this: *const DriverBindingProtocol,
    h: Handle,
    keep: bool,
    f: impl FnOnce(&BootServices, (Rc<Partition>, Rc<dyn Bytes>)) -> Status,
) -> Status {
    let (bs, me) = unsafe { (&*(*this.cast::<Driver>()).bs, (*this).driver_binding_handle) };
    let (mut disk, id) = (null_mut(), &DiskIoProtocol::GUID);
    let s = unsafe { (bs.open_protocol)(h, id, &mut disk, me, h, BY_DRIVER) };
    if s != Status::SUCCESS {
        return s;
    }
    let s = unsafe { partition(bs, h, disk.cast()) }.map_or(Status::UNSUPPORTED, |p| f(bs, p));
    if s != Status::SUCCESS || !keep {
        let _ = unsafe { (bs.close_protocol)(h, id, me, h) };
    }
    s
}

unsafe extern "efiapi" fn supported(
    this: *const DriverBindingProtocol,
    h: Handle,
    _: *const DevicePathProtocol,
) -> Status {
    unsafe { with(this, h, false, |_, _| Status::SUCCESS) }
}

unsafe extern "efiapi" fn start(this: *const DriverBindingProtocol, h: Handle, _: *const DevicePathProtocol) -> Status {
    let install = |bs: &BootServices, (on, bytes)| {
        let fs = SimpleFileSystemProtocol { revision: 0x1_0000, open_volume };
        let m = Box::into_raw(Box::new(Mount { fs, on, bytes, volume: RefCell::default() }));
        let (mut h, id) = (h, &SimpleFileSystemProtocol::GUID);
        let s = unsafe { (bs.install_protocol_interface)(&mut h, id, InterfaceType::NATIVE_INTERFACE, m.cast()) };
        if s != Status::SUCCESS {
            drop(unsafe { Box::from_raw(m) });
        }
        s
    };
    unsafe { with(this, h, true, install) }
}

unsafe extern "efiapi" fn stop(this: *const DriverBindingProtocol, h: Handle, _: usize, _: *const Handle) -> Status {
    unsafe {
        let (bs, me) = (&*(*this.cast::<Driver>()).bs, (*this).driver_binding_handle);
        let Some(m) = mount(bs, h) else { return Status::DEVICE_ERROR };
        let s = (bs.uninstall_protocol_interface)(h, &SimpleFileSystemProtocol::GUID, m.cast());
        if s != Status::SUCCESS {
            return s;
        }
        (&*m).on.gone.set(true);
        let _ = (bs.close_protocol)(h, &DiskIoProtocol::GUID, me, h);
        drop(Box::from_raw(m));
    }
    Status::SUCCESS
}

fn status(r: Result<(), Status>) -> Status {
    r.err().unwrap_or(Status::SUCCESS)
}

unsafe fn opened(volume: Shared, path: &str, to: *mut *mut FileProtocolV1) -> Result<(), Status> {
    let (path, node) = volume.borrow_mut().find(path)?;
    let file = FileProtocolV1 {
        revision: FileProtocolRevision::REVISION_1,
        open,
        close,
        delete,
        read,
        write,
        get_position,
        set_position,
        get_info,
        set_info,
        flush,
    };
    unsafe { *to = Box::into_raw(Box::new(Open { file, volume, path, node, at: 0, names: None })).cast() };
    Ok(())
}

unsafe extern "efiapi" fn open_volume(this: *mut SimpleFileSystemProtocol, to: *mut *mut FileProtocolV1) -> Status {
    let mount = unsafe { &*this.cast::<Mount>() };
    status(mount.volume().and_then(|v| unsafe { opened(v, "/", to) }))
}

unsafe extern "efiapi" fn open(
    this: *mut FileProtocolV1,
    to: *mut *mut FileProtocolV1,
    name: *const u16,
    mode: FileMode,
    _: FileAttribute,
) -> Status {
    let f = unsafe { &*this.cast::<Open>() };
    if mode != FileMode::READ {
        return Status::WRITE_PROTECTED;
    }
    let len = (0..).take_while(|&i| unsafe { *name.add(i) } != 0).count();
    let name = String::from_utf16_lossy(unsafe { core::slice::from_raw_parts(name, len) }).replace('\\', "/");
    let path = if name.starts_with('/') { name } else { format!("{}/{name}", f.path) };
    status(unsafe { opened(f.volume.clone(), &path, to) })
}

unsafe extern "efiapi" fn close(this: *mut FileProtocolV1) -> Status {
    drop(unsafe { Box::from_raw(this.cast::<Open>()) });
    Status::SUCCESS
}

unsafe extern "efiapi" fn delete(this: *mut FileProtocolV1) -> Status {
    let _ = unsafe { close(this) };
    Status::WARN_DELETE_FAILURE
}

unsafe extern "efiapi" fn read(this: *mut FileProtocolV1, len: *mut usize, to: *mut c_void) -> Status {
    let (f, len) = unsafe { (&mut *this.cast::<Open>(), &mut *len) };
    let mut volume = f.volume.borrow_mut();
    if f.node.kind != Kind::Dir {
        let Some(left) = f.node.len.checked_sub(f.at) else { return Status::DEVICE_ERROR };
        *len = (*len).min(left.try_into().unwrap_or(usize::MAX));
        if *len > 0 {
            let to = unsafe { core::slice::from_raw_parts_mut(to.cast::<u8>(), *len) };
            if let Err(s) = volume.read(&mut f.node, f.at, to) {
                return s;
            }
        }
        f.at += *len as u64;
        return Status::SUCCESS;
    }
    if f.names.is_none() {
        match volume.names(&f.path) {
            Ok(names) => f.names = Some(names),
            Err(s) => return s,
        }
    }
    let Some(name) = f.names.as_ref().and_then(|n| n.get(f.at as usize)) else {
        *len = 0;
        return Status::SUCCESS;
    };
    // A link that leads nowhere is an empty file.
    let of = volume.find(&format!("{}/{name}", f.path)).map_or((Kind::Other, 0), |(_, n)| (n.kind, n.len));
    let s = unsafe { answer(&info(name, of), len, to) };
    f.at += u64::from(s == Status::SUCCESS);
    s
}

unsafe extern "efiapi" fn write(_: *mut FileProtocolV1, _: *mut usize, _: *const c_void) -> Status {
    Status::WRITE_PROTECTED
}

unsafe extern "efiapi" fn get_position(this: *const FileProtocolV1, at: *mut u64) -> Status {
    let f = unsafe { &*this.cast::<Open>() };
    if f.node.kind == Kind::Dir {
        return Status::UNSUPPORTED;
    }
    unsafe { *at = f.at };
    Status::SUCCESS
}

unsafe extern "efiapi" fn set_position(this: *mut FileProtocolV1, at: u64) -> Status {
    let f = unsafe { &mut *this.cast::<Open>() };
    if f.node.kind == Kind::Dir && at != 0 {
        return Status::UNSUPPORTED;
    }
    f.at = if at == u64::MAX { f.node.len } else { at };
    Status::SUCCESS
}

unsafe extern "efiapi" fn get_info(
    this: *mut FileProtocolV1,
    id: *const Guid,
    len: *mut usize,
    to: *mut c_void,
) -> Status {
    let f = unsafe { &*this.cast::<Open>() };
    let b = match unsafe { *id } {
        FileInfo::ID => info(f.path.rsplit('/').next().unwrap_or_default(), (f.node.kind, f.node.len)),
        FileSystemInfo::ID => {
            // No label.
            let mut b = vec![0; offset_of!(FileSystemInfo, volume_label) + 2];
            let len = b.len() as u64;
            put(&mut b, offset_of!(FileSystemInfo, size), len);
            b[offset_of!(FileSystemInfo, read_only)] = 1;
            put(&mut b, offset_of!(FileSystemInfo, volume_size), f.volume.borrow().size());
            b[offset_of!(FileSystemInfo, block_size)..][..4].copy_from_slice(&512u32.to_le_bytes());
            b
        }
        _ => return Status::UNSUPPORTED,
    };
    unsafe { answer(&b, &mut *len, to) }
}

unsafe extern "efiapi" fn set_info(_: *mut FileProtocolV1, _: *const Guid, _: usize, _: *const c_void) -> Status {
    Status::WRITE_PROTECTED
}

unsafe extern "efiapi" fn flush(_: *mut FileProtocolV1) -> Status {
    Status::SUCCESS
}

fn put(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// An EFI_FILE_INFO, its times unknown. None is read-only by itself, which is how an entry says not to count its boots.
fn info(name: &str, (kind, len): (Kind, u64)) -> Vec<u8> {
    let name: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let (dir, len) = if kind == Kind::Dir { (FileAttribute::DIRECTORY, 0) } else { (FileAttribute::empty(), len) };
    let mut b = vec![0; offset_of!(FileInfo, file_name)];
    let size = (b.len() + name.len()) as u64;
    put(&mut b, offset_of!(FileInfo, size), size);
    put(&mut b, offset_of!(FileInfo, file_size), len);
    put(&mut b, offset_of!(FileInfo, physical_size), len);
    put(&mut b, offset_of!(FileInfo, attribute), dir.bits());
    b.extend(name);
    b
}

/// Gives `b` to who asked for it, with `len` bytes at `to`.
unsafe fn answer(b: &[u8], len: &mut usize, to: *mut c_void) -> Status {
    if core::mem::replace(len, b.len()) < b.len() {
        return Status::BUFFER_TOO_SMALL;
    }
    unsafe { to.cast::<u8>().copy_from_nonoverlapping(b.as_ptr(), b.len()) };
    Status::SUCCESS
}
