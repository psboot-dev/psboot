//! A [`View`] of a disk as a block device of its own, `/dev/nbdN`, this process answering for it: the table in memory
//! ([`Shown::table`]), the stretch on the disk. Nothing outside the stretch is ever written, whatever writes to the
//! device, nor in a partition there that is not Linux's before the tool deleted it. A partitioning tool takes it for a
//! disk: blivet does not take a loop or device-mapper device for one.
use crate::{Res, ok, wait_for};
use psboot_blk::gpt::{self, Entry};
use psboot_blk::view::{View, linux};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread::JoinHandle;

// linux/nbd.h
const NBD_SET_SOCK: libc::Ioctl = 0xab00;
const NBD_SET_BLKSIZE: libc::Ioctl = 0xab01;
const NBD_DO_IT: libc::Ioctl = 0xab03;
const NBD_CLEAR_SOCK: libc::Ioctl = 0xab04;
const NBD_SET_SIZE_BLOCKS: libc::Ioctl = 0xab07;
const NBD_DISCONNECT: libc::Ioctl = 0xab08;
const NBD_SET_FLAGS: libc::Ioctl = 0xab0a;
/// NBD_FLAG_HAS_FLAGS and NBD_FLAG_SEND_FLUSH.
const FLAGS: libc::c_ulong = 1 | 4;
const REQUEST: u32 = 0x2560_9513;
const REPLY: u32 = 0x6744_6698;
/// More than the kernel asks for at once.
const MOST: usize = 32 << 20;
/// Partitions the kernel gives each device nodes for.
const PARTS: &str = "max_part=31";

/// What answers for the device.
pub struct Shown {
    view: View,
    /// Its partitions that are not Linux's, by its LBAs, and whether each has to stay.
    others: Vec<(Entry, bool)>,
    /// The view's size, holding only its table: what is before and after the stretch.
    table: File,
    disk: File,
    /// A write was refused ([`Shown::closed`]).
    refused: AtomicBool,
    /// The disk failed to write.
    failed: AtomicBool,
}

impl Shown {
    /// `view` of `disk`, its table with those of the disk's `entries` that are in it; `stay` are those (their numbers
    /// on the disk) that are never written, whatever becomes of them in the view's table.
    pub fn new(disk: File, view: View, entries: &[Entry], stay: &[u32], guid: &str) -> Res<Shown> {
        let stays = |e: &Entry| entries.iter().any(|x| x.uuid == e.uuid && stay.contains(&x.n));
        let shown = view.entries(entries);
        let others = shown.iter().filter(|e| !linux(&e.kind)).map(|e| (e.clone(), stays(e))).collect();
        let name = CString::new("psboot-view").expect("no NUL");
        let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!("memfd: {}", io::Error::last_os_error()));
        }
        let table = unsafe { File::from_raw_fd(fd) };
        table
            .set_len(view.sectors() * view.sector)
            .and_then(|()| gpt::write(&table, &view.layout(guid), &shown))
            .map_err(|e| format!("the view's table: {e}"))?;
        Ok(Shown { view, others, table, disk, refused: false.into(), failed: false.into() })
    }

    /// The used entries of the view's table now.
    pub fn table(&self) -> Res<Vec<Entry>> {
        gpt::both(&self.table, self.view.sector).map(|(_, t)| t)
    }

    /// The bytes of the stretch not to write: the partitions there that are not Linux's, each until the view's table
    /// has it no more, and what that table gives a new one of such a type, which the disk's does not take. None while
    /// a tool is half way through writing the table.
    fn closed(&self) -> Option<Vec<Range<u64>>> {
        let bytes = |e: &Entry| {
            let (first, end) = (e.first_lba.max(self.view.head()), e.last_lba.saturating_add(1).min(self.view.tail()));
            first * self.view.sector..end * self.view.sector
        };
        let now = self.table().ok()?;
        let there = |x: &Entry| now.iter().any(|e| e.uuid.eq_ignore_ascii_case(&x.uuid));
        let others = self.others.iter().filter(|(x, stays)| *stays || there(x)).map(|(x, _)| x);
        Some(others.chain(now.iter().filter(|e| !linux(&e.kind))).map(bytes).collect())
    }

    /// An error of the disk's own, which the error of a refused write does not stand for.
    fn own(&self, r: io::Result<()>) -> io::Result<()> {
        r.inspect_err(|_| self.failed.store(true, Relaxed))
    }

    /// Where the `len` bytes at `at` are, a part at a time: the file, where in it, and how many of them.
    fn at(&self, at: u64, len: usize) -> (&File, u64, usize) {
        let (head, tail) = (self.view.head() * self.view.sector, self.view.tail() * self.view.sector);
        let (file, there, room) = match at {
            _ if at < head => (&self.table, at, head - at),
            _ if at < tail => (&self.disk, at - head + self.view.first * self.view.sector, tail - at),
            _ => (&self.table, at, u64::MAX),
        };
        (file, there, len.min(room.min(MOST as u64) as usize))
    }

    fn each(&self, at: u64, len: usize, mut f: impl FnMut(&File, u64, Range<usize>) -> io::Result<()>) -> i32 {
        let size = self.view.sectors() * self.view.sector;
        if at.checked_add(len as u64).is_none_or(|end| end > size) {
            return libc::EINVAL;
        }
        let mut done = 0;
        while done < len {
            let (file, there, n) = self.at(at + done as u64, len - done);
            if let Err(e) = f(file, there, done..done + n) {
                return e.raw_os_error().unwrap_or(libc::EIO);
            }
            done += n;
        }
        0
    }

    /// The kernel's requests on `s` answered until it disconnects. A write in what is [`Shown::closed`] fails: a tool
    /// cannot format a partition that the disk will not have.
    fn serve(&self, mut s: impl Read + Write) -> io::Result<()> {
        let stretch = self.view.head() * self.view.sector..self.view.tail() * self.view.sector;
        let mut closed = self.closed().ok_or(io::ErrorKind::InvalidData)?;
        let mut buf = vec![];
        loop {
            let mut r = [0; 28];
            s.read_exact(&mut r)?;
            let be = |at: usize, n: usize| r[at..at + n].iter().fold(0u64, |v, b| v << 8 | *b as u64);
            let (kind, at, len) = (be(4, 4) & 0xffff, be(16, 8), be(24, 4) as usize);
            if be(0, 4) as u32 != REQUEST || len > MOST {
                return Err(io::ErrorKind::InvalidData.into());
            }
            buf.resize(if kind < 2 { len } else { 0 }, 0);
            let error = match kind {
                0 => self.each(at, len, |f, there, part| f.read_exact_at(&mut buf[part], there)),
                1 => {
                    s.read_exact(&mut buf)?;
                    let end = at.saturating_add(len as u64);
                    if closed.iter().any(|c: &Range<u64>| at < c.end && end > c.start) {
                        self.refused.store(true, Relaxed);
                        libc::EPERM
                    } else {
                        let error = self.each(at, len, |f, there, part| self.own(f.write_all_at(&buf[part], there)));
                        if at < stretch.start || end > stretch.end {
                            closed = self.closed().unwrap_or(closed);
                        }
                        error
                    }
                }
                2 => return self.disk.sync_data(),
                3 => self.own(self.disk.sync_data()).err().map_or(0, |e| e.raw_os_error().unwrap_or(libc::EIO)),
                _ => libc::EINVAL,
            };
            let mut reply = [0; 16];
            reply[..4].copy_from_slice(&REPLY.to_be_bytes());
            reply[4..8].copy_from_slice(&error.to_be_bytes());
            reply[8..].copy_from_slice(&r[8..16]);
            s.write_all(&reply)?;
            if kind == 0 && error == 0 {
                s.write_all(&buf)?;
            }
        }
    }
}

fn call(f: &File, what: &str, request: libc::Ioctl, arg: libc::c_ulong) -> Res {
    match unsafe { libc::ioctl(f.as_raw_fd(), request, arg) } {
        0.. => Ok(()),
        _ => Err(format!("nbd: {what}: {}", io::Error::last_os_error())),
    }
}

/// A [`Shown`] as `/dev/nbdN`, until it goes.
pub struct Nbd {
    pub dev: String,
    shown: Arc<Shown>,
    f: File,
    threads: Vec<JoinHandle<()>>,
}

/// The first nbd device nothing answers for, the module loaded when there is none.
fn unused() -> Res<String> {
    let free = |n: u32| {
        let dir = format!("/sys/block/nbd{n}");
        Path::new(&dir).exists().then(|| !Path::new(&format!("{dir}/pid")).exists())
    };
    if free(0).is_none() {
        ok("modprobe", &["nbd", PARTS]);
    }
    let n = (0..).map_while(|n| free(n).map(|f| (n, f))).find(|(_, f)| *f).map(|(n, _)| n);
    let dev = n.map(|n| format!("/dev/nbd{n}")).ok_or("no unused nbd device: the kernel lacks CONFIG_BLK_DEV_NBD")?;
    match wait_for(5, || Path::new(&dev).exists()) {
        true => Ok(dev),
        false => Err(format!("no {dev}")),
    }
}

impl Nbd {
    pub fn new(shown: Shown) -> Res<Nbd> {
        let dev = unused()?;
        let f = OpenOptions::new().read(true).write(true).open(&dev).map_err(|e| format!("{dev}: {e}"))?;
        let (ours, theirs) = UnixStream::pair().map_err(|e| format!("nbd: {e}"))?;
        let v = shown.view;
        call(&f, "block size", NBD_SET_BLKSIZE, v.sector as _)?;
        call(&f, "size", NBD_SET_SIZE_BLOCKS, v.sectors() as _)?;
        call(&f, "flags", NBD_SET_FLAGS, FLAGS)?;
        call(&f, "socket", NBD_SET_SOCK, theirs.as_raw_fd() as _)?;
        let shown = Arc::new(shown);
        let (answers, device) = (shown.clone(), f.try_clone().map_err(|e| format!("{dev}: {e}"))?);
        let threads = vec![
            std::thread::spawn(move || {
                if let Err(e) = answers.serve(ours) {
                    crate::log(&format!("nbd: {e}"));
                }
            }),
            // Returns once disconnected; the kernel keeps its end of the socket until then.
            std::thread::spawn(move || {
                let _ = call(&device, "", NBD_DO_IT, 0);
                drop(theirs);
            }),
        ];
        let nbd = Nbd { dev, shown, f, threads };
        let pid = format!("/sys/block/{}/pid", nbd.dev.trim_start_matches("/dev/"));
        if !wait_for(5, || fs::exists(&pid).unwrap_or(false)) {
            return Err(format!("{}: the kernel did not take it", nbd.dev));
        }
        // Its partitions' nodes.
        unsafe { libc::ioctl(nbd.f.as_raw_fd(), crate::BLKRRPART) };
        ok("udevadm", &["settle", "--timeout=10"]);
        Ok(nbd)
    }

    /// The entries of its table, everything written to it on the disk: once what a tool left open on it, LVM or LUKS
    /// say, is closed, or after 10 s.
    pub fn finish(&self) -> Res<Vec<Entry>> {
        // Fails while a partition is in use.
        if !wait_for(10, || unsafe { libc::ioctl(self.f.as_raw_fd(), crate::BLKRRPART) } == 0) {
            crate::warn(&format!("a partition of {} is still in use", self.dev));
        }
        unsafe { libc::sync() };
        // A refused write that waited in the kernel is this file's error, once; the rest is written all the same.
        let refused = || self.shown.refused.load(Relaxed) && !self.shown.failed.load(Relaxed);
        let synced = self.f.sync_all().or_else(|e| if refused() { self.f.sync_all() } else { Err(e) });
        synced.map_err(|e| format!("{}: {e}", self.dev))?;
        self.shown.table()
    }
}

impl Drop for Nbd {
    fn drop(&mut self) {
        let _ = call(&self.f, "disconnect", NBD_DISCONNECT, 0);
        let _ = call(&self.f, "socket", NBD_CLEAR_SOCK, 0);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_blk::free::APFS;
    use psboot_blk::gpt::{ESP, LINUX_DATA};

    const DISK: &str = "01234567-89ab-cdef-0123-456789abcdef";
    const MIB: u64 = 1 << 20;

    fn e(n: u32, kind: &str, first: u64, last: u64) -> Entry {
        let uuid = format!("01234567-89ab-cdef-0123-4567890000{n:02x}");
        Entry { n, kind: kind.into(), uuid, name: String::new(), first_lba: first, last_lba: last, attrs: 0 }
    }

    /// `size` bytes of a file in memory.
    fn in_memory(size: u64) -> File {
        let f = unsafe { File::from_raw_fd(libc::memfd_create(c"psboot-test".as_ptr(), libc::MFD_CLOEXEC)) };
        f.set_len(size).unwrap();
        f
    }

    /// Closed: a partition that is not Linux's while the table has it, whatever its type there; one that stays, always.
    #[test]
    fn others_are_closed_until_deleted() {
        let mib = 256;
        let was =
            [e(1, ESP, mib, 2 * mib - 1), e(2, APFS, 2 * mib, 9 * mib - 1), e(3, LINUX_DATA, 9 * mib, 10 * mib - 1)];
        let view = View { sector: 4096, first: mib, last: 12 * mib - 1 };
        let shown = Shown::new(in_memory(16 * MIB), view, &was, &[1], DISK).unwrap();
        let (esp, macos) = (MIB..2 * MIB, 2 * MIB..9 * MIB);
        let left = |now: &[Entry]| {
            gpt::write(&shown.table, &view.layout(DISK), now).unwrap();
            shown.closed().unwrap().into_iter().map(|r| r.start / MIB..r.end / MIB).collect::<Vec<_>>()
        };
        let mibs = |r: &Range<u64>| r.start / MIB..r.end / MIB;
        let all = view.entries(&was);
        let closed = shown.closed().unwrap();
        assert!(closed.contains(&esp) && closed.contains(&macos) && !closed.iter().any(|r| r.end > macos.end));
        // Smaller, and Linux's.
        let small = Entry { kind: LINUX_DATA.into(), last_lba: 3 * mib - 1, ..all[1].clone() };
        assert!(left(&[all[0].clone(), small]).contains(&mibs(&macos)));
        assert_eq!(left(&[]), [mibs(&esp)]);
        assert_eq!(left(&[e(9, LINUX_DATA, 2 * mib, 9 * mib - 1)]), [mibs(&esp)]);
    }

    #[test]
    fn only_the_stretch_is_written() {
        for sector in [512u64, 4096] {
            let path = std::env::temp_dir().join(format!("psboot-nbd-{}-{sector}.img", std::process::id()));
            let disk = File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
            disk.set_len(16 * MIB).unwrap();
            disk.write_all_at(&vec![7; 16 << 20], 0).unwrap();
            let mib = MIB / sector;
            let was = [e(1, ESP, mib, 4 * mib - 1), e(2, LINUX_DATA, 5 * mib, 8 * mib - 1)];
            let view = View { sector, first: 4 * mib, last: 12 * mib - 1 };
            let shown = Shown::new(disk.try_clone().unwrap(), view, &was, &[], DISK).unwrap();
            assert_eq!(shown.table().unwrap(), view.entries(&was));
            let (mut k, ours) = UnixStream::pair().unwrap();
            let size = view.sectors() * sector;
            std::thread::scope(|s| {
                s.spawn(|| shown.serve(ours).unwrap());
                let mut ask = |kind: u32, at: u64, len: usize, data: &[u8]| {
                    let mut r = [&REQUEST.to_be_bytes()[..], &kind.to_be_bytes(), b"the-tag."].concat();
                    r.extend(at.to_be_bytes());
                    r.extend((len as u32).to_be_bytes());
                    r.extend(data);
                    k.write_all(&r).unwrap();
                    if kind == 2 {
                        return (0, vec![]);
                    }
                    let mut a = [0; 16];
                    k.read_exact(&mut a).unwrap();
                    assert_eq!((&a[..4], &a[8..]), (&REPLY.to_be_bytes()[..], &b"the-tag."[..]));
                    let error = i32::from_be_bytes(a[4..8].try_into().unwrap());
                    let mut d = vec![0; if kind == 0 && error == 0 { len } else { 0 }];
                    k.read_exact(&mut d).unwrap();
                    (error, d)
                };
                // The table, then the disk, in one read; then the end, and past it.
                let (_, d) = ask(0, MIB - sector, 2 * sector as usize, &[]);
                assert!(d[..sector as usize].iter().all(|b| *b == 0) && d[sector as usize..].iter().all(|b| *b == 7));
                assert_eq!(&ask(0, size - sector, 8, &[]).1, gpt::SIGNATURE);
                assert_eq!(ask(0, size, 8, &[]).0, libc::EINVAL);
                assert_eq!(ask(1, size - 4, 8, &[1; 8]).0, libc::EINVAL);
                // Across both ends of the stretch.
                assert_eq!(ask(1, MIB - 512, 1024, &[1; 1024]).0, 0);
                assert_eq!(ask(1, 9 * MIB - 512, 1024, &[2; 1024]).0, 0);
                assert_eq!((ask(3, 0, 0, &[]).0, ask(4, 0, 512, &[]).0), (0, libc::EINVAL));
                assert_eq!(ask(0, MIB - 512, 1024, &[]).1, [1; 1024]);
                // Not in a partition that is an ESP, once the whole table says so, until it is none.
                let table = |kind: &str| {
                    let t = in_memory(size);
                    gpt::write(&t, &view.layout(DISK), &[e(1, kind, 2 * mib, 3 * mib - 1)]).unwrap();
                    let part = |at: u64, len: u64| {
                        let mut b = vec![0; len as usize];
                        t.read_exact_at(&mut b, at).unwrap();
                        (at, b)
                    };
                    [part(0, MIB), part(9 * MIB, size - 9 * MIB)]
                };
                let mib_2 = 2 * MIB;
                for (kind, error) in [(ESP, libc::EPERM), (LINUX_DATA, 0)] {
                    for (at, b) in table(kind) {
                        assert_eq!(ask(1, at, b.len(), &b).0, 0);
                    }
                    assert_eq!(ask(1, mib_2 - 512, 1024, &[7; 1024]).0, error);
                    assert_eq!(ask(1, 3 * MIB - 512, 512, &[7; 512]).0, error);
                    assert_eq!((ask(1, mib_2 - 512, 512, &[7; 512]).0, ask(1, 3 * MIB, 512, &[7; 512]).0), (0, 0));
                }
                assert!(shown.refused.load(Relaxed) && !shown.failed.load(Relaxed));
                ask(2, 0, 0, &[]);
            });
            let now = fs::read(&path).unwrap();
            let changed: Vec<usize> = (0..now.len()).filter(|&i| now[i] != 7).collect();
            let (a, b) = (4 << 20, (12 << 20) - 512);
            assert_eq!(changed, (a..a + 512).chain(b..b + 512).collect::<Vec<_>>());
            fs::remove_file(&path).unwrap();
        }
    }
}
