//! LUKS volumes: with its passphrase one is read as if what is in it were on its partition. Keys and passphrases are
//! wiped as the firmware ends.
use super::Bytes;
use super::driver::{self, Partition};
use crate::efi::{self, Handles, Pages};
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::{format, vec};
use core::cell::RefCell;
use core::ffi::c_void;
use core::ptr::{null, null_mut};
use psboot_luks::{Disk, Error, Header, MAGIC, Secret, Try, Xts, salt, unique};
use uefi_raw::protocol::block::BlockIoProtocol;
use uefi_raw::protocol::disk::DiskIoProtocol;
use uefi_raw::table::boot::{BootServices, EventType, Tpl};
use uefi_raw::{Boolean, Event, Handle, Status};

/// What decrypts a volume, until it is wiped.
type Key = Rc<RefCell<Option<Xts>>>;

/// An open volume.
struct Open {
    dev: Handle,
    uuid: String,
    name: String,
    key: Key,
    /// Where on `dev` its data is.
    start: u64,
    len: u64,
    pass: Secret,
    salt: Secret,
}

/// For one processor, as all of the firmware.
struct Global<T>(RefCell<T>);

unsafe impl<T> Sync for Global<T> {}

static OPEN: Global<Vec<Open>> = Global(RefCell::new(vec![]));

/// What has [`at_the_end`] run, once a volume was open.
static EVENT: Global<Option<Event>> = Global(RefCell::new(None));

/// The initrd that has passphrases.
static INITRD: Global<Option<(*mut u8, usize)>> = Global(RefCell::new(None));

fn wipe((p, len): (*mut u8, usize)) {
    (0..len).for_each(|i| unsafe { p.add(i).write_volatile(0) });
}

/// Nothing is freed here: the memory map is the OS's already.
unsafe extern "efiapi" fn at_the_end(_: Event, _: *mut c_void) {
    for o in OPEN.0.try_borrow_mut().iter_mut().flat_map(|all| all.iter_mut()) {
        if let Ok(mut k) = o.key.try_borrow_mut() {
            *k = None;
        }
        for s in [&mut o.pass, &mut o.salt] {
            wipe((s.as_mut_ptr(), s.len()));
        }
    }
    INITRD.0.try_borrow_mut().ok().and_then(|mut i| i.take()).map(wipe);
}

/// While this is there the initrd with passphrases is, which is wiped with it.
pub struct Keyed(());

impl Keyed {
    pub fn new(initrd: &mut Pages) -> Self {
        *INITRD.0.borrow_mut() = Some(initrd.whole());
        Keyed(())
    }
}

impl Drop for Keyed {
    fn drop(&mut self) {
        INITRD.0.borrow_mut().take().map(wipe);
    }
}

impl Disk for Partition {
    fn read_at(&self, at: u64, buf: &mut [u8]) -> psboot_luks::Result<()> {
        match at.checked_add(buf.len() as u64) {
            Some(end) if end <= Bytes::len(self) => self.read(at, buf),
            _ => Err(Status::END_OF_FILE),
        }
        .map_err(|s| Error::Other(format!("it does not read ({:#x})", s.0)))
    }
}

/// The data of an open volume.
struct Inside<T> {
    on: Rc<T>,
    key: Key,
    start: u64,
    len: u64,
}

impl<T: Bytes> Inside<T> {
    /// Whole sectors.
    fn sectors(&self, xts: &Xts, at: u64, buf: &mut [u8]) -> Result<(), Status> {
        self.on.read(self.start + at, buf)?;
        xts.decrypt(at, buf);
        Ok(())
    }
}

impl<T: Bytes> Bytes for Inside<T> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read(&self, mut at: u64, mut buf: &mut [u8]) -> Result<(), Status> {
        if at.checked_add(buf.len() as u64).is_none_or(|end| end > self.len) {
            return Err(Status::END_OF_FILE);
        }
        let key = self.key.borrow();
        let xts = key.as_ref().ok_or(Status::NO_MEDIA)?;
        let size = xts.sector();
        while !buf.is_empty() {
            let skip = (at % size as u64) as usize;
            let n = if skip == 0 && buf.len() >= size {
                let n = buf.len() / size * size;
                self.sectors(xts, at, &mut buf[..n])?;
                n
            } else {
                let mut one = vec![0; size];
                self.sectors(xts, at - skip as u64, &mut one)?;
                let n = (size - skip).min(buf.len());
                buf[..n].copy_from_slice(&one[skip..skip + n]);
                n
            };
            at += n as u64;
            buf = &mut buf[n..];
        }
        Ok(())
    }
}

/// What is in the volume on `on`, the partition `dev`, if it is open.
pub(super) fn inside(dev: Handle, on: &Rc<Partition>) -> Option<Rc<dyn Bytes>> {
    let open = OPEN.0.borrow();
    let o = open.iter().find(|o| o.dev == dev)?;
    // Another drive may have the handle by now.
    Header::read(&**on).filter(|h| h.uuid == o.uuid)?;
    Some(Rc::new(Inside { on: on.clone(), key: o.key.clone(), start: o.start, len: o.len }))
}

unsafe fn device(bs: &BootServices, h: Handle) -> Option<Partition> {
    unsafe { driver::device(bs, h, efi::protocol(bs, h, &DiskIoProtocol::GUID)?) }
}

/// The LUKS volumes there are, but for those the driver reads.
pub fn locked(bs: &BootServices) -> Vec<(Handle, Header)> {
    let header = |h| unsafe {
        let p = device(bs, h).filter(|_| driver::volume(bs, h).is_none())?;
        let mut b = [0; MAGIC.len()];
        p.read_at(0, &mut b).ok().filter(|()| b == MAGIC)?;
        Some((h, Header::read(&p)?))
    };
    let all = Handles::new(bs, Some(&BlockIoProtocol::GUID)).iter().filter_map(header).collect();
    unique(all, |(_, h)| &h.uuid)
}

/// What a passphrase did.
#[derive(PartialEq)]
pub enum Came {
    Wrong,
    Open,
    /// It is the right one, and the driver does not read what is in there: LVM, say.
    Unread,
}

/// Tries `pass` on the volume `header` of `dev`.
pub unsafe fn unlock(bs: &BootServices, dev: Handle, header: &Header, pass: &[u8]) -> Result<Came, String> {
    let on = unsafe { device(bs, dev) }.ok_or("it is gone")?;
    let how = Try { memory: u64::MAX, stop: &|| false };
    let Some(s) = header.unlock(&on, pass, Bytes::len(&on) / 512, &how).map_err(|e| e.to_string())? else {
        return Ok(Came::Wrong);
    };
    let bytes = |sectors: u64| sectors.checked_mul(512).ok_or("its size");
    let (start, len) = (bytes(s.offset)?, bytes(s.len)?);
    let open = Open {
        dev,
        uuid: header.uuid.clone(),
        name: header.name(),
        key: Rc::new(RefCell::new(Some(s.xts().map_err(|e| e.to_string())?))),
        start,
        len: len.min(Bytes::len(&on).saturating_sub(start)),
        pass: Secret::new(pass.to_vec()),
        salt: salt(&s.key),
    };
    lock(bs, |d| d == dev);
    OPEN.0.borrow_mut().push(open);
    EVENT.0.borrow_mut().get_or_insert_with(|| {
        let mut event = null_mut();
        let ty = EventType::SIGNAL_EXIT_BOOT_SERVICES;
        let _ = unsafe { (bs.create_event)(ty, Tpl::NOTIFY, Some(at_the_end), null_mut(), &mut event) };
        event
    });
    let _ = unsafe { (bs.connect_controller)(dev, null_mut(), null(), Boolean(0)) };
    if unsafe { driver::volume(bs, dev) }.is_some() {
        return Ok(Came::Open);
    }
    lock(bs, |d| d == dev);
    Ok(Came::Unread)
}

/// Locks the open volumes that `which` takes again: nothing reads them any more, and their keys and passphrases are wiped.
pub fn lock(bs: &BootServices, which: impl Fn(Handle) -> bool) {
    let all: Vec<Open> = OPEN.0.borrow_mut().extract_if(.., |o| which(o.dev)).collect();
    for o in all {
        unsafe { driver::leave(bs, o.dev) };
        // In its place: what still has a file open there has this too.
        *o.key.borrow_mut() = None;
    }
}

/// What an entry on `dev` gets in its initrd, whose kernel arguments are `args`: the passphrase of the volume that is
/// open there, if one is.
pub fn keys(dev: Handle, args: &str) -> Option<Secret> {
    let open = OPEN.0.borrow();
    let o = open.iter().find(|o| o.dev == dev)?;
    psboot_luks::archive(&[(psboot_luks::named(args.split_whitespace(), &o.uuid, &o.name), &o.pass, &o.salt)])
}

/// Nothing of the volumes that were open is left, nor would the firmware call [`at_the_end`].
pub(super) fn close(bs: &BootServices) {
    lock(bs, |_| true);
    if let Some(event) = EVENT.0.borrow_mut().take() {
        let _ = unsafe { (bs.close_event)(event) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Bytes for Vec<u8> {
        fn len(&self) -> u64 {
            self.len() as u64
        }

        fn read(&self, at: u64, buf: &mut [u8]) -> Result<(), Status> {
            buf.copy_from_slice(&self[at as usize..][..buf.len()]);
            Ok(())
        }
    }

    /// Any part of the data is that part of the whole.
    #[test]
    fn parts_of_sectors() {
        for size in [512, 4096] {
            let cipher = "aes-xts-plain64".into();
            let key = Secret::new((0..64).collect());
            let s = psboot_luks::Segment { cipher, key, tweak: 0, offset: 8, len: 40, sector: size };
            let on = Rc::new((0..100u32 * 256).flat_map(u32::to_le_bytes).collect::<Vec<u8>>());
            let key = Rc::new(RefCell::new(s.xts().ok()));
            let inside = Inside { on, key, start: s.offset * 512, len: s.len * 512 };
            let mut all = vec![0; 40 * 512];
            inside.read(0, &mut all).unwrap();
            for (at, len) in [(0, 1), (1, 511), (511, 2), (512, 512), (100, 9000), (4096, 8193), (40 * 512 - 3, 3)] {
                let mut b = vec![0; len];
                inside.read(at, &mut b).unwrap();
                assert!(b == all[at as usize..][..len], "{size}: {len} at {at}");
            }
            assert_eq!(inside.read(40 * 512 - 3, &mut [0; 4]), Err(Status::END_OF_FILE));
            *inside.key.borrow_mut() = None;
            assert_eq!(inside.read(0, &mut [0; 4]), Err(Status::NO_MEDIA));
        }
    }
}
