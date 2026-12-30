//! ext4 (ext2 and ext3 too), btrfs and xfs, read as a firmware's driver reads FAT ([`driver`]). Nothing is written: a
//! journal or log that is still to be replayed is so in memory, but for btrfs' and an ext4's fast commits, of which the
//! last whole commit is what it shows, as GRUB does: only what was synced in the seconds before a crash is not in it.
pub mod crypt;
pub mod driver;
mod journal;

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use ext4_view::{Ext4, Ext4Error, Ext4Read};
use lambutter::Btrfs;
use lamxfs::Xfs;
use uefi_raw::Status;

/// Bytes of a partition.
pub trait Bytes {
    /// How many there are.
    fn len(&self) -> u64;
    /// Fills `buf` from `at`.
    fn read(&self, at: u64, buf: &mut [u8]) -> Result<(), Status>;
}

/// What is read of a disk at once at least, and at most ahead of what is read in order.
const LINE: usize = 64 << 10;
const AHEAD: usize = 16;
/// How many lines are kept.
const LINES: usize = 48;

/// [`Bytes`] with the last ones read kept: the readers go to the disk for each block.
struct Cached {
    from: Rc<dyn Bytes>,
    /// Lines by their number, the last used last.
    lines: Vec<(u64, Vec<u8>)>,
    /// The line after the last ones read.
    next: u64,
}

impl Cached {
    fn new(from: Rc<dyn Bytes>) -> Self {
        Cached { from, lines: vec![], next: u64::MAX }
    }

    fn line(&mut self, n: u64) -> Result<&[u8], Status> {
        match self.lines.iter().position(|(l, _)| *l == n) {
            Some(at) => {
                let line = self.lines.remove(at);
                self.lines.push(line);
            }
            None => {
                let at = n * LINE as u64;
                let left = self.from.len().checked_sub(at).filter(|&l| l > 0).ok_or(Status::VOLUME_CORRUPTED)?;
                let len = LINE * if n == self.next { AHEAD } else { 1 };
                let mut b = vec![0; left.min(len as u64) as usize];
                self.from.read(at, &mut b)?;
                let read: Vec<_> = (n..).zip(b.chunks(LINE).map(<[u8]>::to_vec)).collect();
                self.next = n + read.len() as u64;
                self.lines.retain(|(l, _)| !(n..self.next).contains(l));
                self.lines.extend(read.into_iter().rev());
                self.lines.drain(..self.lines.len().saturating_sub(LINES));
            }
        }
        Ok(self.lines.last().map_or(&[], |(_, b)| b))
    }

    fn read_at(&mut self, mut at: u64, mut buf: &mut [u8]) -> Result<(), Status> {
        if buf.len() >= LINE {
            return self.from.read(at, buf);
        }
        while !buf.is_empty() {
            let skip = (at % LINE as u64) as usize;
            let line = self.line(at / LINE as u64)?;
            let b = line.get(skip..).filter(|b| !b.is_empty()).ok_or(Status::VOLUME_CORRUPTED)?;
            let n = b.len().min(buf.len());
            buf[..n].copy_from_slice(&b[..n]);
            at += n as u64;
            buf = &mut buf[n..];
        }
        Ok(())
    }
}

impl Ext4Read for Cached {
    fn read(&mut self, at: u64, buf: &mut [u8]) -> Result<(), Box<dyn core::error::Error + Send + Sync>> {
        self.read_at(at, buf).map_err(|s| format!("{s:?}").into())
    }
}

impl lambutter::BlockRead for Cached {
    type Error = Status;

    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<(), Status> {
        self.read_at(at, buf)
    }
}

impl lamxfs::BlockRead for Cached {
    type Error = Status;

    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<(), Status> {
        self.read_at(at, buf)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Dir,
    File,
    Link,
    /// A device, say.
    Other,
}

/// A file or directory, open.
pub struct Node {
    pub kind: Kind,
    pub len: u64,
    at: At,
}

enum At {
    /// Its path, and it open once it was read.
    Ext4(String, Option<ext4_view::File>),
    Btrfs(lambutter::Inode),
    Xfs(lamxfs::Inode),
}

enum Fs {
    Ext4(Ext4),
    Btrfs(Btrfs<Cached>),
    Xfs(Xfs<Cached>),
}

pub struct Volume {
    fs: Fs,
    from: Rc<dyn Bytes>,
    /// The btrfs subvolume it shows, by its name at the top, if it is there.
    subvolume: Option<String>,
}

/// Where a btrfs has its mark.
pub const BTRFS: (u64, &[u8]) = (0x10040, b"_BHRfS_M");
/// How one is known, from the start of a partition: ext4's, btrfs' and xfs' magic.
const MAGIC: [(u64, &[u8]); 3] = [(1024 + 0x38, b"\x53\xef"), BTRFS, (0, b"XFSB")];

/// Which of [`MAGIC`] is in `from`.
fn kind(from: &dyn Bytes) -> Option<usize> {
    MAGIC.iter().position(|&(at, magic)| {
        let mut b = vec![0; magic.len()];
        at + b.len() as u64 <= from.len() && from.read(at, &mut b).is_ok() && b == magic
    })
}

/// btrfs' top level, and the directory each subvolume starts with.
const TOP: u64 = 5;
const SUBVOLUME: u64 = 256;

/// Links that may lead to a file.
const LINKS: usize = 40;

impl Volume {
    /// The file system in `from`.
    pub fn open(from: Rc<dyn Bytes>) -> Result<Volume, Status> {
        let disk = Cached::new(from.clone());
        let fs = match kind(&*from) {
            Some(0) => {
                let disk = Cached::new(journal::replayed(from.clone())?);
                Fs::Ext4(Ext4::load(Box::new(disk)).map_err(ext4)?)
            }
            Some(1) => Fs::Btrfs(Btrfs::open(disk, from.len()).map_err(btrfs)?),
            Some(_) => Fs::Xfs(Xfs::open(disk, from.len()).map_err(xfs)?),
            None => return Err(Status::UNSUPPORTED),
        };
        let mut v = Volume { fs, from, subvolume: None };
        v.subvolume = v.shown();
        Ok(v)
    }

    /// The bytes it is in.
    pub fn size(&self) -> u64 {
        self.from.len()
    }

    /// The names of the btrfs subvolumes at its top.
    pub fn subvolumes(&self) -> Vec<String> {
        let mut names: Vec<String> = self.at_top().into_iter().map(|(_, name)| name).collect();
        names.sort();
        names
    }

    /// The name there of the one it shows.
    fn shown(&self) -> Option<String> {
        let Fs::Btrfs(fs) = &self.fs else { return None };
        self.at_top().into_iter().find(|(id, _)| *id == fs.subvolume()).map(|(_, name)| name)
    }

    /// The subvolumes at its top, by their ids.
    fn at_top(&self) -> Vec<(u64, String)> {
        if !matches!(self.fs, Fs::Btrfs(_)) {
            return vec![];
        }
        let top = Btrfs::open_subvol_id(Cached::new(self.from.clone()), self.from.len(), TOP);
        let all = top.and_then(|mut fs| fs.read_dir("/".into())).unwrap_or_default();
        let subvolume = |e: &lambutter::DirEntry| e.inode.subvolume() != TOP && e.inode.objectid() == SUBVOLUME;
        let named = |e: lambutter::DirEntry| Some((e.inode.subvolume(), String::from_utf8(e.name).ok()?));
        all.into_iter().filter(subvolume).filter_map(named).collect()
    }

    /// Shows the subvolume `name`, or the default one.
    pub fn enter(&mut self, name: Option<&str>) -> Result<(), Status> {
        let Fs::Btrfs(fs) = &mut self.fs else { return Err(Status::UNSUPPORTED) };
        let disk = Cached::new(self.from.clone());
        *fs = match name {
            Some(n) => Btrfs::open_subvol_path(disk, self.from.len(), format!("/{n}").as_str().into()),
            None => Btrfs::open(disk, self.from.len()),
        }
        .map_err(btrfs)?;
        self.subvolume = self.shown();
        Ok(())
    }

    /// What is at `path`, a link itself.
    fn node(&mut self, path: &str) -> Result<Node, Status> {
        let kind = |[dir, file, link]: [bool; 3]| match () {
            _ if dir => Kind::Dir,
            _ if file => Kind::File,
            _ if link => Kind::Link,
            _ => Kind::Other,
        };
        Ok(match &mut self.fs {
            Fs::Ext4(fs) => {
                let m = fs.symlink_metadata(path).map_err(ext4)?;
                let is = [m.is_dir(), m.file_type().is_regular_file(), m.is_symlink()];
                Node { kind: kind(is), len: m.len(), at: At::Ext4(path.into(), None) }
            }
            Fs::Btrfs(fs) => {
                let i = fs.resolve(path.into()).map_err(btrfs)?;
                let m = fs.metadata(&i).map_err(btrfs)?;
                Node { kind: kind([m.is_dir(), m.is_file(), m.is_symlink()]), len: m.size, at: At::Btrfs(i) }
            }
            Fs::Xfs(fs) => {
                let i = fs.resolve(lamxfs::Path::new(path.as_bytes())).map_err(xfs)?;
                let m = fs.metadata(&i).map_err(xfs)?;
                Node { kind: kind([m.is_dir(), m.is_file(), m.is_symlink()]), len: m.size(), at: At::Xfs(i) }
            }
        })
    }

    fn link(&mut self, path: &str) -> Result<String, Status> {
        let to = match &mut self.fs {
            Fs::Ext4(fs) => {
                fs.read_link(path).map_err(ext4)?.to_str().map(|t| t.as_bytes().to_vec()).unwrap_or_default()
            }
            Fs::Btrfs(fs) => fs.read_link(path.into()).map_err(btrfs)?,
            Fs::Xfs(fs) => fs.read_link(lamxfs::Path::new(path.as_bytes())).map_err(xfs)?,
        };
        String::from_utf8(to).map_err(|_| Status::NOT_FOUND)
    }

    /// Where the link at `path` leads, as it says so.
    pub fn leads(&mut self, path: &str) -> Option<String> {
        let (dir, name) = path.rsplit_once('/')?;
        let (dir, _) = self.find(dir).ok()?;
        self.link(&format!("{dir}/{name}")).ok()
    }

    /// What is at `path`, from the top, and its own path: links are followed, none out of the volume.
    pub fn find(&mut self, path: &str) -> Result<(String, Node), Status> {
        match self.follow(path) {
            // From btrfs' top level, as some entries name their files.
            Err(Status::NOT_FOUND) => {
                let name = self.subvolume.clone().ok_or(Status::NOT_FOUND)?;
                let inside = path.trim_start_matches('/').strip_prefix(&name).filter(|p| p.starts_with('/'));
                self.follow(inside.ok_or(Status::NOT_FOUND)?)
            }
            r => r,
        }
    }

    fn follow(&mut self, path: &str) -> Result<(String, Node), Status> {
        let parts = |p: &str| p.split('/').rev().filter(|c| !["", "."].contains(c)).map(String::from).collect();
        let (mut at, mut left, mut links): (String, Vec<String>, _) = (String::new(), parts(path), 0);
        let mut node = self.node("/")?;
        while let Some(part) = left.pop() {
            if node.kind != Kind::Dir {
                return Err(Status::NOT_FOUND);
            }
            if part == ".." {
                at.truncate(at.rfind('/').unwrap_or(0));
                node = self.node(if at.is_empty() { "/" } else { &at })?;
                continue;
            }
            let below = format!("{at}/{part}");
            let found = self.node(&below)?;
            if found.kind != Kind::Link {
                (at, node) = (below, found);
                continue;
            }
            links += 1;
            let to = self.link(&below)?;
            if links > LINKS || to.is_empty() {
                return Err(Status::NOT_FOUND);
            }
            if to.starts_with('/') {
                at.clear();
                node = self.node("/")?;
            }
            left.append(&mut parts(&to));
        }
        Ok((if at.is_empty() { "/".to_string() } else { at }, node))
    }

    /// The names in the directory at `path`, one that [`Volume::find`] gave.
    pub fn names(&mut self, path: &str) -> Result<Vec<String>, Status> {
        let names: Vec<Vec<u8>> = match &mut self.fs {
            Fs::Ext4(fs) => {
                let all = fs.read_dir(path).map_err(ext4)?;
                let all = all.map(|e| e.map(|e| e.file_name().as_ref().to_vec()));
                all.collect::<Result<_, _>>().map_err(ext4)?
            }
            Fs::Btrfs(fs) => fs.read_dir(path.into()).map_err(btrfs)?.into_iter().map(|e| e.name).collect(),
            Fs::Xfs(fs) => {
                let all = fs.read_dir(lamxfs::Path::new(path.as_bytes())).map_err(xfs)?;
                all.into_iter().map(|e| e.name).collect()
            }
        };
        let names = names.into_iter().filter(|n| ![&b"."[..], b".."].contains(&&n[..]));
        Ok(names.map(|n| String::from_utf8_lossy(&n).into_owned()).collect())
    }

    /// Reads the file `node` from `at`: how much of `buf` it had.
    pub fn read(&mut self, node: &mut Node, at: u64, buf: &mut [u8]) -> Result<usize, Status> {
        let len = node.len.saturating_sub(at).min(buf.len() as u64) as usize;
        let buf = &mut buf[..len];
        let mut got = 0;
        while got < len {
            let (at, buf) = (at + got as u64, &mut buf[got..]);
            let n = match (&mut self.fs, &mut node.at) {
                (Fs::Ext4(fs), At::Ext4(path, open)) => {
                    let f = match open {
                        Some(f) => f,
                        None => open.insert(fs.open(path.as_str()).map_err(ext4)?),
                    };
                    if f.position() != at {
                        f.seek_to(at).map_err(ext4)?;
                    }
                    f.read_bytes(buf).map_err(ext4)?
                }
                (Fs::Btrfs(fs), At::Btrfs(i)) => fs.read_file_at(i, at, buf).map_err(btrfs)?,
                (Fs::Xfs(fs), At::Xfs(i)) => fs.read_file_at(i, at, buf).map_err(xfs)?,
                _ => return Err(Status::DEVICE_ERROR),
            };
            if n == 0 {
                return Err(Status::VOLUME_CORRUPTED);
            }
            got += n;
        }
        Ok(got)
    }
}

fn ext4(e: Ext4Error) -> Status {
    match e {
        Ext4Error::NotFound | Ext4Error::NotADirectory => Status::NOT_FOUND,
        Ext4Error::Io(_) => Status::DEVICE_ERROR,
        Ext4Error::Incompatible(_) | Ext4Error::Encrypted => Status::UNSUPPORTED,
        _ => Status::VOLUME_CORRUPTED,
    }
}

fn btrfs(e: lambutter::Error) -> Status {
    use lambutter::Error as E;
    match e {
        E::NotFound | E::NotADirectory => Status::NOT_FOUND,
        E::Io { .. } => Status::DEVICE_ERROR,
        E::UnsupportedFeature(_) | E::UnsupportedProfile(_) | E::UnsupportedChecksum(_) => Status::UNSUPPORTED,
        _ => Status::VOLUME_CORRUPTED,
    }
}

fn xfs(e: lamxfs::Error) -> Status {
    use lamxfs::Error as E;
    match e {
        E::NotFound { .. } => Status::NOT_FOUND,
        E::Io { .. } => Status::DEVICE_ERROR,
        E::UnsupportedFeature(_) => Status::UNSUPPORTED,
        _ => Status::VOLUME_CORRUPTED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{FileExt, symlink};
    use std::path::Path;
    use std::process::Command;
    use std::{env, fs};

    impl Bytes for fs::File {
        fn len(&self) -> u64 {
            self.metadata().unwrap().len()
        }
        fn read(&self, at: u64, buf: &mut [u8]) -> Result<(), Status> {
            self.read_exact_at(buf, at).map_err(|_| Status::DEVICE_ERROR)
        }
    }

    fn run(program: &str, args: &[&str]) {
        let out = Command::new(program).args(args).output().unwrap_or_else(|e| panic!("{program}: {e}"));
        assert!(out.status.success(), "{program}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn text(v: &mut Volume, path: &str) -> Result<String, Status> {
        let (_, mut node) = v.find(path)?;
        let mut b = vec![0; node.len as usize + 1];
        let n = v.read(&mut node, 0, &mut b)?;
        b.truncate(n);
        Ok(String::from_utf8(b).unwrap())
    }

    /// Each as its mkfs makes it, with a boot partition's files.
    #[test]
    fn volumes() {
        let dir = env::temp_dir().join(format!("psboot-stub-fs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let tree = dir.join("tree");
        fs::create_dir_all(tree.join("loader.1/entries")).unwrap();
        let big: Vec<u8> = (0..700_000u32).flat_map(u32::to_le_bytes).collect();
        fs::write(tree.join("vmlinuz"), &big).unwrap();
        fs::write(tree.join("loader.1/entries/a.conf"), "linux /vmlinuz\n").unwrap();
        for (to, at) in [("loader.1", "loader"), (".", "boot"), ("/boot/loader/entries", "abs"), ("loop", "loop")] {
            symlink(to, tree.join(at)).unwrap();
        }
        let text_of = |p: &Path| p.to_str().unwrap().to_string();
        let t = text_of(&tree);
        let proto = format!(
            "/\n0 0\nd--755 0 0\nvmlinuz ---644 0 0 {t}/vmlinuz\nloader l--777 0 0 loader.1\nboot l--777 0 0 .\n\
             abs l--777 0 0 /boot/loader/entries\nloop l--777 0 0 loop\nloader.1 d--755 0 0\nentries d--755 0 0\n\
             a.conf ---644 0 0 {t}/loader.1/entries/a.conf\n$\n$\n$\n"
        );
        fs::write(dir.join("proto"), proto).unwrap();
        let proto = text_of(&dir.join("proto"));
        for (mkfs, args, mib) in [
            ("mkfs.ext4", &["-q", "-d", &t][..], 64),
            ("mkfs.ext2", &["-q", "-b", "1024", "-d", &t], 64),
            ("mkfs.btrfs", &["-q", "--rootdir", &t], 128),
            ("mkfs.xfs", &["-q", "-p", &proto], 300),
        ] {
            let image = dir.join(mkfs);
            fs::File::create(&image).unwrap().set_len(mib << 20).unwrap();
            run(mkfs, &[args, &[&text_of(&image)]].concat());
            let mut v = Volume::open(Rc::new(fs::File::open(&image).unwrap())).map_err(|s| (mkfs, s)).unwrap();
            for at in ["/loader/entries/a.conf", "boot/loader//entries/./a.conf", "/../abs/../entries/a.conf"] {
                assert_eq!(v.find(at).map(|(p, _)| p).as_deref(), Ok("/loader.1/entries/a.conf"), "{mkfs} {at}");
            }
            assert_eq!(text(&mut v, "/abs/a.conf").as_deref(), Ok("linux /vmlinuz\n"), "{mkfs}");
            for at in ["/none", "/loop", "/vmlinuz/x", "/loader/entries/none"] {
                assert_eq!(v.find(at).err(), Some(Status::NOT_FOUND), "{mkfs} {at}");
            }
            let mut names = v.names("/").unwrap();
            names.retain(|n| n != "lost+found");
            names.sort();
            assert_eq!(names, ["abs", "boot", "loader", "loader.1", "loop", "vmlinuz"], "{mkfs}");
            let (_, mut node) = v.find("/vmlinuz").unwrap();
            assert_eq!((node.kind, node.len), (Kind::File, big.len() as u64), "{mkfs}");
            // In pieces, back and forth, and past its end.
            for at in [0, 1 << 20, 4095, big.len() - 3] {
                let mut b = vec![0; 1 << 20];
                let n = v.read(&mut node, at as u64, &mut b).unwrap();
                assert!(b[..n] == big[at..(at + b.len()).min(big.len())], "{mkfs} {at}");
            }
            assert!(v.subvolumes().is_empty(), "{mkfs}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// The files of a btrfs' default subvolume by their paths from its top level, as grub-mkconfig writes them.
    #[test]
    fn a_default_subvolume() {
        let dir = env::temp_dir().join(format!("psboot-stub-btrfs-{}", std::process::id()));
        for (d, file) in [("@/boot", "vmlinuz"), ("@home", "a")] {
            fs::create_dir_all(dir.join("tree").join(d)).unwrap();
            fs::write(dir.join("tree").join(d).join(file), d).unwrap();
        }
        let (tree, disk) = (dir.join("tree"), dir.join("disk"));
        fs::File::create(&disk).unwrap().set_len(128 << 20).unwrap();
        let subvolumes = ["--subvol", "default:@", "--subvol", "@home"];
        run(
            "mkfs.btrfs",
            &[&["-q", "--rootdir", tree.to_str().unwrap()][..], &subvolumes, &[disk.to_str().unwrap()]].concat(),
        );
        let mut v = Volume::open(Rc::new(fs::File::open(&disk).unwrap())).unwrap();
        assert_eq!(v.subvolumes(), ["@", "@home"]);
        for _ in 0..2 {
            for at in ["/boot/vmlinuz", "/@/boot/vmlinuz"] {
                assert_eq!(text(&mut v, at).as_deref(), Ok("@/boot"), "{at}");
            }
            assert_eq!(v.find("/@home/a").err(), Some(Status::NOT_FOUND));
            v.enter(Some("@home")).unwrap();
            assert_eq!(text(&mut v, "/@home/a").as_deref(), Ok("@home"));
            v.enter(None).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// An ext4 whose journal is where a block says that names itself, or the same one again and again: an end to it.
    #[test]
    fn a_journal_that_goes_round() {
        struct Counted(Vec<u8>, core::cell::Cell<u32>);
        impl Bytes for Counted {
            fn len(&self) -> u64 {
                self.0.len() as u64
            }
            fn read(&self, at: u64, buf: &mut [u8]) -> Result<(), Status> {
                self.1.set(self.1.get() + 1);
                assert!(self.1.get() < 100_000, "still reading");
                buf.copy_from_slice(&self.0[at as usize..][..buf.len()]);
                Ok(())
            }
        }
        // An extents' header, and its entries that each name the block `to`, or for a leaf that are one block there.
        let extents = |b: &mut [u8], depth: u16, n: usize, to: u32| {
            b[..8].copy_from_slice(&[0xf30au16, n as u16, n as u16, depth].map(u16::to_le_bytes).concat());
            for e in b[12..].chunks_exact_mut(12).take(n) {
                match depth {
                    0 => (e[4], e[8]) = (1, to as u8),
                    _ => e[4..8].copy_from_slice(&to.to_le_bytes()),
                }
            }
        };
        let ext4 = |journal: &dyn Fn(&mut [u8], &mut [u8])| {
            let mut disk = vec![0; 8 << 12];
            let (sb, blocks) = disk.split_at_mut(1 << 12);
            let sb = &mut sb[1024..];
            // Its magic, blocks of 4 KiB, a journal to replay, and the copy of where that is.
            (sb[0x38], sb[0x39], sb[0x18], sb[0x60], sb[0xfd]) = (0x53, 0xef, 2, 4, 1);
            journal(&mut sb[0x10c..][..60], blocks);
            journal::replayed(Rc::new(Counted(disk, Default::default()))).err()
        };
        // Three levels of blocks by their numbers, all of them block 1.
        let itself = ext4(&|inode, blocks| {
            inode[14 * 4] = 1;
            blocks[..1 << 12].chunks_exact_mut(4).for_each(|b| b[0] = 1);
        });
        // The same, but that the last one is empty.
        let empty = ext4(&|inode, blocks| {
            inode[14 * 4] = 1;
            blocks[..1 << 12].chunks_exact_mut(4).for_each(|b| b[0] = 2);
            blocks[1 << 12..][..1 << 12].chunks_exact_mut(4).for_each(|b| b[0] = 3);
        });
        let of_extents = |last: usize| {
            ext4(&|inode, blocks| {
                extents(inode, 4, 4, 1);
                (0..4).for_each(|n| {
                    extents(&mut blocks[n << 12..], 3 - n as u16, if n == 3 { last } else { 340 }, n as u32 + 2)
                });
            })
        };
        assert_eq!([itself, empty, of_extents(340), of_extents(0)], [Some(Status::VOLUME_CORRUPTED); 4]);
    }

    /// What an ext4's journal holds of a file, which Linux writes to its block when it mounts it.
    #[test]
    fn a_journal() {
        let dir = env::temp_dir().join(format!("psboot-stub-journal-{}", std::process::id()));
        fs::create_dir_all(dir.join("tree")).unwrap();
        fs::write(dir.join("tree/a.conf"), "linux /old\n").unwrap();
        fs::write(dir.join("new"), [&b"linux /new\n"[..], &[0; 4085]].concat()).unwrap();
        let at = |n: &str| dir.join(n).to_str().unwrap().to_string();
        fs::File::create(dir.join("disk")).unwrap().set_len(64 << 20).unwrap();
        run("mkfs.ext4", &["-q", "-b", "4096", "-d", &at("tree"), &at("disk")]);
        let block = Command::new("debugfs").args(["-R", "blocks /a.conf", &at("disk")]).output().unwrap().stdout;
        let block = String::from_utf8(block).unwrap();
        fs::write(dir.join("do"), format!("jo\njw -b {} {}\njc\n", block.trim(), at("new"))).unwrap();
        run("debugfs", &["-w", "-f", &at("do"), &at("disk")]);
        let mut v = Volume::open(Rc::new(fs::File::open(dir.join("disk")).unwrap())).unwrap();
        assert_eq!(text(&mut v, "/a.conf").as_deref(), Ok("linux /new\n"));
        fs::remove_dir_all(dir).unwrap();
    }
}
