//! A [`View`] of a disk as a block device of its own, `/dev/nbdN`, this process answering for it: the table in memory
//! ([`Shown::table`]), the stretch on the disk. Nothing outside the stretch is ever written, whatever writes to the
//! device. A partitioning tool takes it for a disk: blivet does not take a loop or device-mapper device for one.
use crate::{Res, ok, wait_for};
use psboot_blk::gpt::{self, Entry};
use psboot_blk::view::View;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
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
    /// The view's size, holding only its table: what is before and after the stretch.
    table: File,
    disk: File,
}

impl Shown {
    /// `view` of `disk`, its table with those of the disk's `entries` that are in it.
    pub fn new(disk: File, view: View, entries: &[Entry], guid: &str) -> Res<Shown> {
        let name = CString::new("psboot-view").expect("no NUL");
        let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!("memfd: {}", io::Error::last_os_error()));
        }
        let table = unsafe { File::from_raw_fd(fd) };
        table
            .set_len(view.sectors() * view.sector)
            .and_then(|()| gpt::write(&table, &view.layout(guid), &view.entries(entries)))
            .map_err(|e| format!("the view's table: {e}"))?;
        Ok(Shown { view, table, disk })
    }

    /// The used entries of the view's table now.
    pub fn table(&self) -> Res<Vec<Entry>> {
        gpt::both(&self.table, self.view.sector).map(|(_, t)| t)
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

    fn each(
        &self,
        at: u64,
        len: usize,
        mut f: impl FnMut(&File, u64, std::ops::Range<usize>) -> io::Result<()>,
    ) -> i32 {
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

    /// The kernel's requests on `s` answered until it disconnects.
    fn serve(&self, mut s: impl Read + Write) -> io::Result<()> {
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
                    self.each(at, len, |f, there, part| f.write_all_at(&buf[part], there))
                }
                2 => return self.disk.sync_data(),
                3 => self.disk.sync_data().err().map_or(0, |e| e.raw_os_error().unwrap_or(libc::EIO)),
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
        self.f.sync_all().map_err(|e| format!("{}: {e}", self.dev))?;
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
    use psboot_blk::gpt::{ESP, LINUX_DATA};

    const DISK: &str = "01234567-89ab-cdef-0123-456789abcdef";
    const MIB: u64 = 1 << 20;

    fn e(n: u32, kind: &str, first: u64, last: u64) -> Entry {
        let uuid = format!("01234567-89ab-cdef-0123-4567890000{n:02x}");
        Entry { n, kind: kind.into(), uuid, name: String::new(), first_lba: first, last_lba: last, attrs: 0 }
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
            let shown = Shown::new(disk.try_clone().unwrap(), view, &was, DISK).unwrap();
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
