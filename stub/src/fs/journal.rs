//! An ext4 that was not unmounted, as it is once its journal (jbd2's) is replayed, and with none: ext4-view's own replay
//! ends where the journal starts over, and takes blocks that were given up since.
use super::Bytes;
use crate::efi::{le16, le32};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use crc::{Algorithm, CRC_32_ISCSI, Crc};
use uefi_raw::Status;

/// As ext4 has it: not inverted.
const CRC: Crc<u32> = Crc::<u32>::new(&Algorithm { xorout: 0, ..CRC_32_ISCSI });

fn crc(parts: &[&[u8]]) -> u32 {
    let mut d = CRC.digest();
    parts.iter().for_each(|p| d.update(p));
    d.finalize()
}

const BAD: Status = Status::VOLUME_CORRUPTED;

fn be32(b: &[u8], at: usize) -> Result<u32, Status> {
    le32(b, at).map(u32::swap_bytes).ok_or(BAD)
}

/// Where an ext4's superblock is, and its length.
const SUPER: u64 = 1024;
const SUPER_LEN: usize = 1024;

pub struct Replayed {
    from: Rc<dyn Bytes>,
    block: u64,
    /// What is elsewhere, in the journal, by its block; and whether it starts with jbd2's magic, which it lacks there.
    blocks: BTreeMap<u64, (u64, bool)>,
    /// The superblock.
    sb: Vec<u8>,
}

impl Bytes for Replayed {
    fn len(&self) -> u64 {
        self.from.len()
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> Result<(), Status> {
        self.from.read(at, buf)?;
        let end = at + buf.len() as u64;
        // Puts what of `b`, from `from` on, is asked for in its place.
        let mut put = |from: u64, b: &[u8]| {
            let (start, end) = (from.max(at), end.min(from + b.len() as u64));
            if start < end {
                buf[(start - at) as usize..(end - at) as usize]
                    .copy_from_slice(&b[(start - from) as usize..(end - from) as usize]);
            }
        };
        let mut b = vec![0; self.block as usize];
        for (n, &(to, magic)) in self.blocks.range(at / self.block..end.div_ceil(self.block)) {
            self.from.read(to * self.block, &mut b)?;
            if magic {
                b[..4].copy_from_slice(&MAGIC.to_be_bytes());
            }
            put(n * self.block, &b);
        }
        if !self.sb.is_empty() {
            put(SUPER, &self.sb);
        }
        Ok(())
    }
}

/// `from`, an ext4, replayed if it is to be.
pub fn replayed(from: Rc<dyn Bytes>) -> Result<Rc<dyn Bytes>, Status> {
    const HAS_JOURNAL: u32 = 4;
    const RECOVER: u32 = 4;
    const METADATA_CSUM: u32 = 0x400;
    let mut sb = vec![0; SUPER_LEN];
    from.read(SUPER, &mut sb)?;
    let field = |sb: &[u8], at| le32(sb, at).unwrap_or_default();
    if field(&sb, 0x60) & RECOVER == 0 {
        return Ok(from);
    }
    let block = 1024u64 << field(&sb, 0x18).min(6);
    let mut r = Replayed { from, block, blocks: BTreeMap::new(), sb: vec![] };
    // The superblock has a copy of where the journal's inode is.
    let journal = sb.get(0x10c..0x10c + 60).filter(|_| sb[0xfd] == 1).ok_or(Status::UNSUPPORTED)?;
    r.replay(&r.places(journal)?)?;
    r.read(SUPER, &mut sb)?;
    for (at, flag) in [(0x5c, HAS_JOURNAL), (0x60, RECOVER)] {
        let left = field(&sb, at) & !flag;
        sb[at..at + 4].copy_from_slice(&left.to_le_bytes());
    }
    if field(&sb, 0x64) & METADATA_CSUM != 0 {
        let sum = crc(&[&sb[..SUPER_LEN - 4]]);
        sb[SUPER_LEN - 4..].copy_from_slice(&sum.to_le_bytes());
    }
    r.sb = sb;
    Ok(Rc::new(r))
}

/// Blocks of a file in one piece: the first one's number in it, where that is, and how many.
type Piece = (u64, u64, u64);

/// The most blocks of a journal, as mke2fs has it.
const BLOCKS: u64 = 10_240_000;
/// The most bytes that say where they are, four for each and as many again, and the pieces they are in, about: a drive
/// may have them go round for ever.
const MAPS: u64 = 8 * BLOCKS;
const PIECES: usize = 1 << 16;

/// Where a file is, and the bytes read to know it.
#[derive(Default)]
struct Places {
    pieces: Vec<Piece>,
    read: u64,
}

const MAGIC: u32 = 0xc03b_3998;
const DESCRIPTOR: u32 = 1;
const COMMIT: u32 = 2;
const REVOKE: u32 = 5;

impl Replayed {
    fn block(&self, n: u64) -> Result<Vec<u8>, Status> {
        let mut b = vec![0; self.block as usize];
        self.from.read(n.checked_mul(self.block).ok_or(BAD)?, &mut b)?;
        Ok(b)
    }

    /// Block `n`, which says where more of a file is.
    fn map(&self, n: u64, to: &mut Places) -> Result<Vec<u8>, Status> {
        to.read += self.block;
        if to.read > MAPS || to.pieces.len() > PIECES { Err(BAD) } else { self.block(n) }
    }

    /// Where the file of an inode's `i_block` is.
    fn places(&self, i_block: &[u8]) -> Result<Vec<Piece>, Status> {
        let mut to = Places::default();
        if le16(i_block, 0) == Some(EXTENTS) {
            self.extents(i_block, 5, &mut to)?;
            return Ok(to.pieces);
        }
        for (i, b) in i_block.chunks_exact(4).enumerate() {
            self.mapped(le32(b, 0).unwrap_or_default(), i.saturating_sub(11), &mut to)?;
        }
        Ok(to.pieces)
    }

    fn extents(&self, b: &[u8], depth: u16, to: &mut Places) -> Result<(), Status> {
        let at = le16(b, 6).filter(|&d| le16(b, 0) == Some(EXTENTS) && d < depth).ok_or(BAD)?;
        let of = |hi: usize, lo: usize| Some(u64::from(le16(b, hi)?) << 32 | u64::from(le32(b, lo)?));
        for e in (1..=usize::from(le16(b, 2).ok_or(BAD)?)).map(|n| n * 12) {
            if at > 0 {
                self.extents(&self.map(of(e + 8, e + 4).ok_or(BAD)?, to)?, at, to)?;
            } else {
                let (first, len) = le32(b, e).zip(le16(b, e + 4)).ok_or(BAD)?;
                to.pieces.push((first.into(), of(e + 6, e + 8).ok_or(BAD)?, len.into()));
            }
        }
        Ok(())
    }

    /// The next blocks of a file, `at` itself or those that the block there names, as ext3 has them.
    fn mapped(&self, at: u32, level: usize, to: &mut Places) -> Result<(), Status> {
        if at == 0 {
            return Ok(());
        }
        if level > 0 {
            return self
                .map(at.into(), to)?
                .chunks_exact(4)
                .try_for_each(|b| self.mapped(le32(b, 0).unwrap_or_default(), level - 1, to));
        }
        match to.pieces.last_mut() {
            Some((_, start, n)) if *start + *n == u64::from(at) => *n += 1,
            last => {
                let first = last.map_or(0, |(first, _, n)| *first + *n);
                to.pieces.push((first, at.into(), 1));
            }
        }
        Ok(())
    }

    /// Takes the blocks of every transaction in the `journal` that was committed.
    fn replay(&mut self, journal: &[Piece]) -> Result<(), Status> {
        const WIDE: u32 = 2;
        const CSUM: [u32; 2] = [8, 0x10];
        const FAST: u32 = 0x20;
        let place = |n: u64| {
            let is = |&&(first, _, len): &&Piece| (first..first + len).contains(&n);
            journal.iter().find(is).map(|(first, start, _)| start + (n - first)).ok_or(BAD)
        };
        let sb = self.block(place(0)?)?;
        let field = |at| be32(&sb, at);
        let (features, start) = (field(0x28)?, u64::from(field(0x1c)?));
        if field(0)? != MAGIC || u64::from(field(0xc)?) != self.block {
            return Err(BAD);
        }
        let fast = if features & FAST == 0 { 0 } else { Some(field(0x54)?).filter(|&n| n > 0).unwrap_or(256) };
        let (first, end) = (u64::from(field(0x14)?), u64::from(field(0x10)?.saturating_sub(fast)));
        if start == 0 {
            return Ok(());
        }
        if !(first..end).contains(&start) || end > BLOCKS {
            return Err(BAD);
        }
        let (wide, summed) = (features & WIDE != 0, features & (CSUM[0] | CSUM[1]) != 0);
        // Whether `b` has its checksum at `at`.
        let whole = |b: &[u8], at: usize| {
            !summed || be32(b, at) == Ok(crc(&[&sb[0x30..0x40], &b[..at], &[0; 4], &b[at + 4..]]))
        };
        let (mut at, mut left, mut sequence) = (start, end - first, field(0x18)?);
        // In the journal's order, which goes round.
        let mut next = || -> Result<u64, Status> {
            left = left.checked_sub(1).ok_or(BAD)?;
            let n = at;
            at = if at + 1 == end { first } else { at + 1 };
            place(n)
        };
        let tail = self.block as usize - 4;
        let (mut taken, mut revoked) = (BTreeMap::new(), BTreeSet::new());
        while let Ok(n) = next() {
            let b = self.block(n)?;
            if be32(&b, 0)? != MAGIC || be32(&b, 8)? != sequence {
                break;
            }
            match be32(&b, 4)? {
                DESCRIPTOR if whole(&b, tail) => {
                    let end = if summed { tail } else { tail + 4 };
                    let Ok(tags) = tags(&b[..end], features & CSUM[1] != 0, features & CSUM[0] != 0, wide) else {
                        break;
                    };
                    for (block, escaped) in tags {
                        let Ok(from) = next() else { return Ok(()) };
                        taken.insert(block, (from, escaped));
                    }
                }
                REVOKE if whole(&b, tail) => {
                    let len = be32(&b, 12)? as usize;
                    let of = |c: &[u8]| c.iter().fold(0, |n, &b| n << 8 | u64::from(b));
                    revoked.extend(b.get(16..len).ok_or(BAD)?.chunks_exact(if wide { 8 } else { 4 }).map(of));
                }
                COMMIT if whole(&b, 16) => {
                    self.blocks.append(&mut taken);
                    for n in core::mem::take(&mut revoked) {
                        self.blocks.remove(&n);
                    }
                    sequence = sequence.wrapping_add(1);
                }
                _ => break,
            }
        }
        Ok(())
    }
}

const EXTENTS: u16 = 0xf30a;

/// The blocks that a descriptor `b` says follow it, and whether each lacks its magic.
fn tags(b: &[u8], v3: bool, v2: bool, wide: bool) -> Result<Vec<(u64, bool)>, Status> {
    const ESCAPED: u32 = 1;
    const SAME_UUID: u32 = 2;
    const LAST: u32 = 8;
    let (mut at, mut all) = (12, vec![]);
    loop {
        let (low, flags) = (be32(b, at)?, be32(b, at + 4)?);
        // The older ones have 16 bits of them, after as many of a checksum.
        let flags = if v3 { flags } else { flags & 0xffff };
        let high = if wide { be32(b, at + 8)? } else { 0 };
        all.push((u64::from(high) << 32 | u64::from(low), flags & ESCAPED != 0));
        at += if v3 { 16 } else { 8 + if wide { 4 } else { 0 } + if v2 { 2 } else { 0 } };
        at += if flags & SAME_UUID == 0 { 16 } else { 0 };
        if flags & LAST != 0 {
            return Ok(all);
        }
    }
}
