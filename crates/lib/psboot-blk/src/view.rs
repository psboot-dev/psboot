//! A disk as a partitioning tool sees it, with a GPT of its own ([`View`]), and what the tool left there put back in the
//! disk's own table ([`merged`]). On an Apple Silicon disk it is what lies between the iBoot system container and the
//! recovery, on any other all that partitions may use. Partitions that are not Linux's (macOS, an ESP, Windows) can
//! only be deleted there. Nothing here writes.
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

/// A disk with no free space longer than this and no Linux partition is not worth showing.
const LEAST: u64 = 1 << 30;

/// Whether partitions of `kind` are Linux's, which a person may change.
pub fn linux(kind: &str) -> bool {
    LINUX.iter().any(|k| k.eq_ignore_ascii_case(kind))
}

/// The disk's LBAs from `first` to `last` as a disk of its own, room for its table before them and for the backup
/// after. The table is not the disk's: only the LBAs between are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub sector: u64,
    pub first: u64,
    pub last: u64,
}

impl View {
    /// The LBAs before the stretch: a MiB, and what aligns on the disk what a tool aligns here.
    pub fn head(&self) -> u64 {
        let mib = ALIGN / self.sector;
        mib + self.first % mib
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

/// What a person may divide of a disk with sectors of `sector` bytes whose GPT lets partitions use LBAs `usable` and
/// has the used `entries`, in the disk's order: on an Apple Silicon disk only what is between its first partition and
/// its last. None without a Linux partition or free space worth it there. Refused: a table [`checked`] refuses.
pub fn view(sector: u64, usable: (u64, u64), entries: &[Entry], order: Slots) -> Result<Option<View>, String> {
    checked(usable, entries, order)?;
    let mut by_lba: Vec<&Entry> = entries.iter().collect();
    by_lba.sort_by_key(|e| e.first_lba);
    let (first, end, inside) = match (order, &by_lba[..]) {
        (Slots::Ordered, [iboot, inside @ .., recovery]) => (iboot.last_lba + 1, recovery.first_lba, inside),
        (Slots::Ordered, _) => return Ok(None),
        (Slots::FirstUnused, all) => (usable.0, usable.1 + 1, all),
    };
    let (mut at, mut free) = (first, 0);
    for e in inside {
        free = free.max(e.first_lba - at);
        at = e.last_lba + 1;
    }
    free = free.max(end.saturating_sub(at));
    // New partitions end on a MiB.
    let mib = ALIGN / sector;
    let end = at.max(end / mib * mib);
    let worth = free * sector >= LEAST || inside.iter().any(|e| linux(&e.kind));
    Ok((worth && end > first).then(|| View { sector, first, last: end - 1 }))
}

/// Of a disk's `entries`, the Linux partitions in its [`view`]; None where it has none.
pub fn changeable(sector: u64, usable: (u64, u64), entries: &[Entry]) -> Option<Vec<Entry>> {
    let v = view(sector, usable, entries, Slots::of(entries)).ok()??;
    Some(entries.iter().filter(|e| linux(&e.kind) && v.holds(e)).cloned().collect())
}

/// The table of a disk that had `was`, `slots` slots of it, once a tool left the entries `now` in `view`: every
/// partition not in the view as it was, and those in it that are not Linux's as they were or gone. A partition whose
/// GUID the table had keeps its slot, a new one takes the first unused one; on an Apple Silicon disk the slots are the
/// partitions' order on the disk. Refused: a partition that is not Linux's moved or resized, a new one of such a type
/// (another ESP would be taken for the one that starts this machine), and more partitions than slots.
pub fn merged(was: &[Entry], view: View, now: &[Entry], slots: u32, order: Slots) -> Result<Vec<Entry>, String> {
    let mut now = view.back(now)?;
    let mut all: Vec<Entry> = was.iter().filter(|e| !view.holds(e)).cloned().collect();
    for x in was.iter().filter(|e| view.holds(e) && !linux(&e.kind)) {
        let Some(i) = now.iter().position(|e| e.uuid.eq_ignore_ascii_case(&x.uuid)) else { continue };
        let e = now.swap_remove(i);
        if (e.first_lba, e.last_lba) != (x.first_lba, x.last_lba) {
            return Err(format!("partition {} is not Linux's: it can be deleted, not moved or resized", x.n));
        }
        all.push(x.clone());
    }
    let kept = all.len();
    all.extend(now);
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
    fn a_mac_shows_all_but_iboot_and_the_recovery() {
        let (d, usable) = (mac(), (6, 70_000_000));
        let v = view(4096, usable, &d, Slots::of(&d)).unwrap().unwrap();
        // macOS does not start on a MiB: what a tool aligns is aligned on the disk all the same.
        assert_eq!((v.first, v.last, v.head()), (128_006, 59_999_999, 256 + 6));
        let l = v.layout("x");
        assert_eq!((l.first_usable, l.last_usable), (262, 262 + 59_999_999 - 128_006));
        let shown = v.entries(&d);
        assert_eq!(shown.iter().map(|e| (e.n, e.first_lba)).collect::<Vec<_>>(), {
            [(1, 128_006), (2, 20_000_006), (3, 20_610_366), (4, 20_732_672)].map(|(n, l)| (n, l - 127_744)).to_vec()
        });
        let all = |now: &[Entry]| merged(&d, v, now, 128, Slots::Ordered);
        assert_eq!(all(&shown).unwrap(), d);
        // A root and a /home in the free space: the recovery still last.
        let made = |uuid: &str, first: u64, last: u64| Entry { uuid: uuid.into(), ..e(9, LINUX_DATA, first, last, "") };
        let (home, root) = (made("a", 40_000_000, 50_000_127), made("b", 30_000_128, 39_999_999));
        let more = all(&[&shown[..], &[home, root]].concat()).unwrap();
        assert_eq!(more.iter().map(|e| e.n).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!((&more[..5], &Entry { n: 6, ..more[7].clone() }), (&d[..5], &d[5]));
        assert_eq!((more[5].uuid.as_str(), more[6].uuid.as_str()), ("b", "a"));
        assert_eq!((more[5].first_lba, more[5].attrs), (30_000_128 + 127_744, NO_AUTO));
        assert!(checked(usable, &more, Slots::Ordered).is_ok());
        // Emptied: iBoot, and the recovery moved down.
        let none = all(&[]).unwrap();
        assert_eq!(none, [d[0].clone(), Entry { n: 2, ..d[5].clone() }]);
        // macOS deleted, a root over it.
        let gone = all(&[&shown[1..], &[made("c", 512, 10_000_127)]].concat()).unwrap();
        assert_eq!((gone[1].uuid.as_str(), &gone[2..]), ("c", &d[2..]));
        // Its name or type changed: as it was. Moved or resized: refused.
        let changed = |by: fn(&mut Entry)| {
            let mut now = shown.clone();
            by(&mut now[0]);
            all(&now)
        };
        assert_eq!(changed(|e| e.name = "x".into()).unwrap(), d);
        assert_eq!(changed(|e| e.kind = LINUX_DATA.into()).unwrap(), d);
        assert!(changed(|e| e.last_lba -= 256).unwrap_err().contains("partition 2 is not Linux's"));
    }

    #[test]
    fn free_space_on_both_sides_of_macos() {
        let d = [
            e(1, APPLE_ISC, 6, 128_005, "iBootSystemContainer"),
            e(2, APFS, 30_000_000, 60_000_005, "Container"),
            e(3, APPLE_RECOVERY, 90_000_000, 91_310_714, "RecoveryOSContainer"),
        ];
        let usable = (6, 91_310_714);
        let v = view(4096, usable, &d, Slots::of(&d)).unwrap().unwrap();
        assert_eq!((v.first, v.last), (128_006, 89_999_871));
        let shown = v.entries(&d);
        let made = |uuid: &str, first: u64| Entry { uuid: uuid.into(), ..e(9, LINUX_DATA, first, first + 255, "") };
        let now = [shown[0].clone(), made("home", 70_000_128), made("root", 512)];
        let all = merged(&d, v, &now, 128, Slots::Ordered).unwrap();
        assert!(checked(usable, &all, Slots::Ordered).is_ok());
        assert_eq!(
            all.iter().map(|e| (e.n, e.first_lba)).collect::<Vec<_>>(),
            [(1, 6), (2, 128_256), (3, 30_000_000), (4, 70_127_872), (5, 90_000_000)]
        );
    }

    #[test]
    fn a_pc_keeps_its_numbers() {
        let mib = 2048;
        let windows = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";
        let d = [
            e(1, ESP, mib, 512 * mib - 1, "esp"),
            e(2, LINUX_DATA, 9000 * mib, 9500 * mib + 9, "b"),
            e(3, LINUX_DATA, 512 * mib, 4000 * mib - 1, "a"),
            e(4, windows, 8000 * mib, 9000 * mib - 1, "c"),
        ];
        let usable = (34, 9500 * mib + 2000);
        let v = view(512, usable, &d, Slots::FirstUnused).unwrap().unwrap();
        // It ends with its last partition, which does not end on a MiB.
        assert_eq!((v.first, v.last, v.head()), (34, 9500 * mib + 9, mib + 34));
        let shown = v.entries(&d);
        let all = |now: &[Entry], slots: u32| merged(&d, v, now, slots, Slots::FirstUnused);
        assert_eq!(all(&shown, 128).unwrap(), d);
        // The first Linux one deleted, two made: its slot is free again, then the one after the last.
        let made = |uuid: &str, kind: &str, first: u64| Entry { uuid: uuid.into(), ..e(9, kind, first, first + 9, "") };
        let (y, x) = (made("y", LINUX_DATA, 3001 * mib), made("x", LINUX_DATA, 601 * mib));
        let now = [&shown[..1], &shown[2..], &[y, x]].concat();
        let two = all(&now, 128).unwrap();
        let of = |u: &str| two.iter().find(|e| e.uuid == u).unwrap().n;
        assert_eq!((of("x"), of("y"), two.len()), (3, 5, 5));
        assert!(all(&now, 4).unwrap_err().contains("5 partitions"));
        // No other ESP, and nothing where the tool's own table is.
        let with = |e: Entry| all(&[&shown[..], &[e]].concat(), 128).unwrap_err();
        assert!(with(made("z", ESP, 5000 * mib)).contains("EFI system"));
        assert!(with(made("z", windows, 5000 * mib)).contains("Microsoft basic data"));
        assert!(with(made("z", LINUX_DATA, 34)).contains("outside"));
    }

    #[test]
    fn little_or_nothing_free() {
        let mib = 2048;
        let full = [e(1, ESP, mib, 512 * mib - 1, "esp")];
        let shown = |usable, d: &[Entry]| view(512, usable, d, Slots::FirstUnused).unwrap().is_some();
        assert!(!shown((34, 1000 * mib), &full));
        assert!(shown((34, 2000 * mib), &full));
        assert_eq!(changeable(512, (34, 2000 * mib), &full), Some(vec![]));
        assert!(shown((34, 2000 * mib), &[e(1, LINUX_DATA, mib + 1, 2000 * mib - 1, "a")]));
        assert!(!shown((34, 1000 * mib), &[]));
    }
}
