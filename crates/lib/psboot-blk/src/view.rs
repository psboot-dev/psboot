//! Stretches of a disk that a partitioning tool may change, each shown to it as a whole disk with a GPT of its own
//! ([`View`]), and what it left there put back in the disk's own table ([`merged`]). A stretch is free space and
//! Linux's partitions; every other partition (a Mac's iBoot system container, macOS, its recovery, an ESP, Windows)
//! ends it, and is not on the disk the tool sees. Nothing here writes.
use crate::free::{ALIGN, Slots, checked, kind_name};
use crate::gpt::{Entry, LINUX_DATA, Layout, NO_AUTO, ROOT_AARCH64, ROOT_X86_64, XBOOTLDR};

/// The partition types a person may change here: Linux's own, of the Discoverable Partitions Specification and
/// before it.
const LINUX: [&str; 12] = [
    LINUX_DATA,
    ROOT_X86_64,
    ROOT_AARCH64,
    XBOOTLDR,
    "933ac7e1-2eb4-4f13-b844-0e14e2aef915", // /home
    "3b8f8425-20e0-4f3b-907f-1a25a76f98e8", // /srv
    "4d21b016-b534-45c2-a9fb-5c16e091fd2d", // /var
    "7ec6f557-3bc5-4aca-b293-16ef5df639d1", // /var/tmp
    "0657fd6d-a4ab-43c4-84e5-0933c84b4f4f", // swap
    "ca7d7ccb-63ed-4c53-861c-1742536059cc", // LUKS
    "e6d6d379-f507-44c2-a23c-238f2a3df928", // LVM
    "a19d880f-05fc-4d3b-a006-743f0f84911e", // RAID
];

/// Free space shorter than this, without a Linux partition beside it, is not worth showing.
const LEAST: u64 = 1 << 30;

/// Whether partitions of `kind` are Linux's, which a person may change.
pub fn linux(kind: &str) -> bool {
    LINUX.iter().any(|k| k.eq_ignore_ascii_case(kind))
}

/// A stretch of a disk as a disk of its own: a MiB for its table, the disk's LBAs from `first` to `last`, then its
/// backup table. The table is not the disk's: only the LBAs between are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub sector: u64,
    /// On a MiB of the disk, so that what a tool aligns is aligned on the disk too.
    pub first: u64,
    pub last: u64,
}

impl View {
    /// The LBAs before the stretch.
    pub fn head(&self) -> u64 {
        ALIGN / self.sector
    }

    /// The LBA after the stretch.
    pub fn tail(&self) -> u64 {
        self.head() + self.last + 1 - self.first
    }

    /// Its size in LBAs.
    pub fn sectors(&self) -> u64 {
        self.layout("").backup + 1
    }

    /// Its table, which lets partitions use the stretch and nothing else.
    pub fn layout(&self, disk_guid: &str) -> Layout {
        let mut l = Layout::new(self.sector, 0, 0, 128, disk_guid);
        l.backup = self.tail() + l.first_usable - 2;
        l.first_usable = self.head();
        l.last_usable = self.tail() - 1;
        l
    }

    /// Whether `e`, one of the disk's, is in the stretch.
    pub fn holds(&self, e: &Entry) -> bool {
        (self.first..=self.last).contains(&e.first_lba) && e.last_lba <= self.last
    }

    /// The disk's `entries` that are in the stretch, as this disk's, numbered in their order on it.
    pub fn entries(&self, entries: &[Entry]) -> Vec<Entry> {
        let mut v: Vec<Entry> = entries.iter().filter(|e| self.holds(e)).cloned().collect();
        v.sort_by_key(|e| e.first_lba);
        for (e, n) in v.iter_mut().zip(1..) {
            e.n = n;
            e.first_lba = e.first_lba - self.first + self.head();
            e.last_lba = e.last_lba - self.first + self.head();
        }
        v
    }

    /// `now`, the entries a tool left in this disk's table, by the disk's LBAs.
    fn back(&self, now: &[Entry]) -> Result<Vec<Entry>, String> {
        let on = |e: &Entry| {
            if e.first_lba < self.head() || e.first_lba > e.last_lba || e.last_lba >= self.tail() {
                return Err(format!("new partition {} is outside the space it may use", e.n));
            }
            let (first_lba, last_lba) = (e.first_lba - self.head() + self.first, e.last_lba - self.head() + self.first);
            Ok(Entry { first_lba, last_lba, ..e.clone() })
        };
        now.iter().map(on).collect()
    }
}

/// The stretches of a disk with sectors of `sector` bytes whose GPT lets partitions use LBAs `usable` and has the used
/// `entries`, in the disk's order: on an Apple Silicon disk only between its first partition and its last. A Linux
/// partition that does not start on a MiB ends a stretch too. Refused: a table [`checked`] refuses.
pub fn views(sector: u64, usable: (u64, u64), entries: &[Entry], order: Slots) -> Result<Vec<View>, String> {
    checked(usable, entries, order)?;
    let mib = ALIGN / sector;
    let mut by_lba: Vec<&Entry> = entries.iter().collect();
    by_lba.sort_by_key(|e| e.first_lba);
    let mac = order == Slots::Ordered;
    let ends = by_lba.len().saturating_sub(1);
    let open =
        |i: usize, e: &Entry| linux(&e.kind) && e.first_lba.is_multiple_of(mib) && !(mac && (i == 0 || i == ends));
    let mut found = vec![];
    // From the last closed partition's end: where, and the end of the last open one since.
    let (mut from, mut held) = (usable.0, None);
    let mut stretch = |from: u64, held: Option<u64>, to: u64| {
        let first = from.next_multiple_of(mib);
        let end = held.unwrap_or(0).max(to / mib * mib);
        if end > first && (held.is_some() || (end - first) * sector >= LEAST) {
            found.push(View { sector, first, last: end - 1 });
        }
    };
    for (i, e) in by_lba.iter().enumerate() {
        if open(i, e) {
            held = Some(e.last_lba + 1);
            continue;
        }
        if !(mac && i == 0) {
            stretch(from, held, e.first_lba);
        }
        (from, held) = (e.last_lba + 1, None);
    }
    if !mac {
        stretch(from, held, usable.1 + 1);
    }
    Ok(found)
}

/// Of a disk's `entries`, the partitions a person may change ([`views`]); None where there is no stretch to change.
pub fn changeable(sector: u64, usable: (u64, u64), entries: &[Entry]) -> Option<Vec<Entry>> {
    let views = views(sector, usable, entries, Slots::of(entries)).ok().filter(|v| !v.is_empty())?;
    let open = |e: &&Entry| linux(&e.kind) && views.iter().any(|v| v.holds(e));
    Some(entries.iter().filter(open).cloned().collect())
}

/// The table of a disk that had `was`, `slots` slots of it, once each view has the entries `now` that a tool left in it:
/// every partition not in a view as it was. A partition whose GUID the table had keeps its slot, a new one takes the
/// first unused one; on an Apple Silicon disk the slots are the partitions' order on the disk. Refused: a new
/// partition of a type that is not Linux's (another ESP would be taken for the one that starts this machine), and more
/// partitions than slots.
pub fn merged(was: &[Entry], now: &[(View, Vec<Entry>)], slots: u32, order: Slots) -> Result<Vec<Entry>, String> {
    let mut all: Vec<Entry> = was.iter().filter(|e| !now.iter().any(|(v, _)| v.holds(e))).cloned().collect();
    let kept = all.len();
    for (v, now) in now {
        all.extend(v.back(now)?);
    }
    let mut new = vec![];
    for (i, e) in all.iter_mut().enumerate().skip(kept) {
        if !linux(&e.kind) {
            let kind = kind_name(&e.kind).unwrap_or("not Linux's");
            return Err(format!("a new partition's type is {kind}: only Linux's can be made here"));
        }
        match was.iter().find(|x| x.uuid.eq_ignore_ascii_case(&e.uuid)) {
            Some(x) => e.n = x.n,
            None => {
                // Another system on the disk that finds its root by type must not take this one.
                e.attrs |= NO_AUTO;
                new.push(i);
            }
        }
    }
    if all.len() > slots as usize {
        return Err(format!("{} partitions, and its table has {slots} slots", all.len()));
    }
    new.sort_by_key(|&i| all[i].first_lba);
    for i in &new {
        all[*i].n = 0;
    }
    for i in new {
        all[i].n = (1..=slots).find(|n| !all.iter().any(|e| e.n == *n)).ok_or("no slot left in its table")?;
    }
    if order == Slots::Ordered {
        all.sort_by_key(|e| e.first_lba);
        all.iter_mut().zip(1..).for_each(|(e, n)| e.n = n);
    }
    all.sort_by_key(|e| e.n);
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::free::{APFS, APPLE_ISC, APPLE_RECOVERY};
    use crate::gpt::ESP;

    fn e(n: u32, kind: &str, first: u64, last: u64, name: &str) -> Entry {
        let uuid = format!("01234567-89ab-cdef-0123-4567890000{n:02x}");
        Entry { n, kind: kind.into(), uuid, name: name.into(), first_lba: first, last_lba: last, attrs: 0 }
    }

    /// In 4096-byte sectors: a MiB is 256.
    fn mac() -> Vec<Entry> {
        vec![
            e(1, APPLE_ISC, 6, 128_005, "iBootSystemContainer"),
            e(2, APFS, 128_006, 20_000_005, "Container"),
            e(3, APFS, 20_000_006, 20_610_365, ""),
            e(4, ESP, 20_610_366, 20_732_485, "EFI - PSBOOT"),
            e(5, LINUX_DATA, 20_732_672, 30_000_127, "psboot:fedora"),
            e(6, APPLE_RECOVERY, 60_000_000, 61_310_714, "RecoveryOSContainer"),
        ]
    }

    #[test]
    fn a_mac_shows_only_what_is_linuxs() {
        let (d, usable) = (mac(), (6, 70_000_000));
        let v = views(4096, usable, &d, Slots::of(&d)).unwrap();
        // Not the free space after the recovery.
        assert_eq!(v, [View { sector: 4096, first: 20_732_672, last: 59_999_999 }]);
        let v = v[0];
        let shown = v.entries(&d);
        assert_eq!(shown.len(), 1);
        assert_eq!((shown[0].n, shown[0].first_lba, shown[0].last_lba), (1, 256, 9_267_711));
        let l = v.layout("x");
        assert_eq!((l.first_usable, l.last_usable, l.backup), (256, 256 + 39_267_327, 256 + 39_267_327 + 5));
        // The tool gave the space to a root and a /home, and kept what was there: the recovery still last.
        let mut now = shown.clone();
        now.push(Entry { uuid: "a".into(), ..e(2, LINUX_DATA, 20_000_000, 30_000_000, "") });
        now.push(Entry { uuid: "b".into(), ..e(3, LINUX_DATA, 9_268_224, 19_999_999, "") });
        let all = merged(&d, &[(v, now)], 128, Slots::Ordered).unwrap();
        assert_eq!(all.iter().map(|e| e.n).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(all[..5], d[..5]);
        assert_eq!(Entry { n: 6, ..all[7].clone() }, d[5]);
        assert_eq!((all[5].uuid.as_str(), all[6].uuid.as_str()), ("b", "a"));
        assert_eq!((all[5].first_lba, all[5].attrs), (20_732_672 - 256 + 9_268_224, NO_AUTO));
        assert!(checked(usable, &all, Slots::Ordered).is_ok());
        // Emptied: the others, the recovery moved down.
        let all = merged(&d, &[(v, vec![])], 128, Slots::Ordered).unwrap();
        assert_eq!((all.len(), all[4].n, all[4].kind.as_str()), (5, 5, APPLE_RECOVERY));
    }

    #[test]
    fn free_space_on_both_sides_of_macos() {
        let d = [
            e(1, APPLE_ISC, 6, 128_005, "iBootSystemContainer"),
            e(2, APFS, 30_000_000, 60_000_005, "Container"),
            e(3, APPLE_RECOVERY, 90_000_000, 91_310_714, "RecoveryOSContainer"),
        ];
        let usable = (6, 91_310_714);
        let v = views(4096, usable, &d, Slots::of(&d)).unwrap();
        assert_eq!(
            v.iter().map(|v| (v.first, v.last)).collect::<Vec<_>>(),
            [(128_256, 29_999_871), (60_000_256, 89_999_871)]
        );
        assert!(v.iter().all(|v| v.entries(&d).is_empty()));
        // A root made in the first, a /home in the second.
        let made = |uuid: &str| vec![Entry { uuid: uuid.into(), ..e(1, LINUX_DATA, 256, 5_000_191, "") }];
        let all = merged(&d, &[(v[0], made("root")), (v[1], made("home"))], 128, Slots::Ordered).unwrap();
        assert!(checked(usable, &all, Slots::Ordered).is_ok());
        assert_eq!(
            all.iter().map(|e| (e.n, e.first_lba)).collect::<Vec<_>>(),
            [(1, 6), (2, 128_256), (3, 30_000_000), (4, 60_000_256), (5, 90_000_000)]
        );
        // Apple's as they were but for their numbers.
        assert_eq!([&all[0], &all[2], &all[4]].map(|e| Entry { n: 0, ..e.clone() }), d.map(|e| Entry { n: 0, ..e }));
    }

    #[test]
    fn a_pc_keeps_its_numbers() {
        let mib = 2048;
        let windows = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";
        let d = [
            e(1, ESP, mib, 512 * mib - 1, "esp"),
            e(3, LINUX_DATA, 512 * mib, 4000 * mib - 1, "a"),
            e(4, windows, 8000 * mib, 9000 * mib - 1, "c"),
            e(2, LINUX_DATA, 9000 * mib, 9500 * mib + 9, "b"),
        ];
        let usable = (34, 9500 * mib + 2000);
        let v = views(512, usable, &d, Slots::FirstUnused).unwrap();
        // The last ends with its partition, which is not on a MiB.
        let want = [(512 * mib, 8000 * mib - 1), (9000 * mib, 9500 * mib + 9)];
        assert_eq!(v.iter().map(|v| (v.first, v.last)).collect::<Vec<_>>(), want);
        let mut now: Vec<(View, Vec<Entry>)> = v.iter().map(|v| (*v, v.entries(&d))).collect();
        assert_eq!(merged(&d, &now, 128, Slots::FirstUnused).unwrap(), {
            let mut same = d.to_vec();
            same.sort_by_key(|e| e.n);
            same
        });
        // The first deleted, two made: its slot is free again, then the one after the last.
        now[0].1 = vec![
            Entry { uuid: "y".into(), ..e(1, LINUX_DATA, 3000 * mib, 4000 * mib, "") },
            Entry { uuid: "x".into(), ..e(2, LINUX_DATA, mib, 2000 * mib, "") },
        ];
        let all = merged(&d, &now, 128, Slots::FirstUnused).unwrap();
        let of = |u: &str| all.iter().find(|e| e.uuid == u).unwrap().n;
        assert_eq!((of("x"), of("y"), all.len()), (3, 5, 5));
        assert!(merged(&d, &now, 4, Slots::FirstUnused).unwrap_err().contains("5 partitions"));
        // No other ESP, and nothing where the tool's own table is.
        now[0].1[0].kind = ESP.into();
        assert!(merged(&d, &now, 128, Slots::FirstUnused).unwrap_err().contains("EFI system"));
        now[0].1[0].kind = windows.into();
        assert!(merged(&d, &now, 128, Slots::FirstUnused).unwrap_err().contains("Microsoft basic data"));
        now[0].1 = vec![e(1, LINUX_DATA, 34, 4000, "")];
        assert!(merged(&d, &now, 128, Slots::FirstUnused).unwrap_err().contains("outside"));
    }

    #[test]
    fn little_or_nothing_free() {
        let mib = 2048;
        let full = [e(1, ESP, mib, 512 * mib - 1, "esp")];
        assert_eq!(views(512, (34, 1000 * mib), &full, Slots::FirstUnused), Ok(vec![]));
        assert_eq!(views(512, (34, 2000 * mib), &full, Slots::FirstUnused).unwrap().len(), 1);
        // A Linux partition not on a MiB is not shown, nor its space.
        let odd = [e(1, LINUX_DATA, mib + 1, 2000 * mib - 1, "a")];
        let v = views(512, (34, 4000 * mib), &odd, Slots::FirstUnused).unwrap();
        assert_eq!(v.iter().map(|v| v.first).collect::<Vec<_>>(), [2000 * mib]);
    }
}
