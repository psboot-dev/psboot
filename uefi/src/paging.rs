//! The page tables: an identity map, first for the shim itself, then the one U-Boot keeps.

const GIB: u64 = 1 << 30;
const HUGE: u64 = 1 << 21;
/// What the first two PDPTs reach.
const GIBS: u64 = 1024;
const PRESENT: u64 = 1;
/// Present, writable, a 2 MiB or 1 GiB page.
const PAGE: u64 = 0x83;
const LARGE: u64 = 0x80;
/// PWT and PCD: PAT entry 3, uncached.
const UNCACHED: u64 = 0x18;
/// PWT: PAT entry 1, which main makes write-combining.
const PAT1: u64 = 0x08;
const ENTRIES: usize = 512;
/// PML5, PML4, 2 PDPTs; the PDs follow, and the PDPTs of [`Tables::reach`].
const PDPT: usize = 2;
const PDS: usize = 4;
/// Addresses above these are not the lower half's.
const LOWER_HALF: u64 = 1 << 47;

/// What a map has: the first 1 TiB in 1 GiB pages; on a CPU without them the first `low` GiB and those of `more`,
/// in 2 MiB pages.
#[derive(Clone, Copy)]
pub struct Map {
    pub gib_pages: bool,
    pub low: u64,
    /// Addresses: 0 for none.
    pub more: [u64; 4],
}

impl Map {
    /// The pages [`Tables::new`] needs.
    pub const fn pages(low: u64) -> u64 {
        PDS as u64 + low + 4
    }

    fn has(&self, gib: u64) -> bool {
        gib < GIBS && (self.gib_pages || gib < self.low || self.more.iter().any(|&a| a / GIB == gib))
    }

    /// Whether all of [a, a + n) is mapped.
    pub fn covers(&self, a: u64, n: u64) -> bool {
        a.checked_add(n.saturating_sub(1)).is_some_and(|last| (a / GIB..=last / GIB).all(|g| self.has(g)))
    }

    /// Where the first address that is not mapped may be.
    pub fn end(&self) -> u64 {
        GIB * if self.gib_pages { GIBS } else { self.low }
    }
}

/// Page tables, at the address they are used at.
pub struct Tables<'a> {
    pt: &'a mut [u64],
    gib_pages: bool,
    /// The next page not in use.
    spare: usize,
}

impl<'a> Tables<'a> {
    pub fn new(pt: &'a mut [u64], map: &Map) -> Self {
        pt.fill(0);
        let mut t = Tables { pt, gib_pages: map.gib_pages, spare: PDS * ENTRIES };
        let at = |i: usize| t.pt.as_ptr().wrapping_add(i * ENTRIES) as u64 | 3;
        let (pml4, pdpts) = (at(1), [at(PDPT), at(PDPT + 1)]);
        t.pt[0] = pml4;
        t.pt[ENTRIES..ENTRIES + 2].copy_from_slice(&pdpts);
        for g in (0..GIBS).filter(|&g| map.has(g)) {
            t.pt[PDPT * ENTRIES + g as usize] = g * GIB | PAGE;
            if !map.gib_pages {
                t.split(g);
            }
        }
        t
    }

    /// Its PML5's address, and its PML4's.
    pub fn roots(&self) -> (u64, u64) {
        (self.pt.as_ptr() as u64, self.pt[ENTRIES..].as_ptr() as u64)
    }

    /// A page not in use, zeroed: its index, and an entry that points to it.
    fn page(&mut self) -> Option<(usize, u64)> {
        let at = self.spare;
        let e = self.pt.get(at..at + ENTRIES)?.as_ptr() as u64 | 3;
        self.spare += ENTRIES;
        Some((at, e))
    }

    /// The index of the table that entry `e` points to, if it does.
    fn table(&self, e: u64) -> Option<usize> {
        (e & PRESENT != 0).then(|| (e as usize & !0xfff).wrapping_sub(self.pt.as_ptr() as usize) / 8)
    }

    /// GiB `g`'s entry in its PDPT, if there is one.
    fn gib(&self, g: u64) -> Option<usize> {
        let pml4e = Some(g).filter(|&g| g < LOWER_HALF / GIB)? as usize / ENTRIES;
        Some(self.table(self.pt[ENTRIES + pml4e])? + g as usize % ENTRIES)
    }

    /// Maps the GiB of `a` too, with 1 GiB pages the 512 GiB around it, while there are pages for that.
    pub fn reach(&mut self, a: u64) -> Option<()> {
        let g = Some(a / GIB).filter(|&g| g < LOWER_HALF / GIB)?;
        if self.gib(g).is_none() {
            let (at, e) = self.page()?;
            self.pt[ENTRIES + g as usize / ENTRIES] = e;
            if self.gib_pages {
                let first = g - g % ENTRIES as u64;
                (first..).zip(&mut self.pt[at..at + ENTRIES]).for_each(|(g, p)| *p = g * GIB | PAGE);
            }
        }
        let at = self.gib(g)?;
        if self.pt[at] & PRESENT == 0 {
            self.pt[at] = g * GIB | PAGE;
            self.split(g)?;
        }
        Some(())
    }

    /// GiB `g`, if mapped, in 2 MiB pages, with the caching it had: its PD's index.
    fn split(&mut self, g: u64) -> Option<usize> {
        let at = self.gib(g)?;
        let e = self.pt[at];
        if e & LARGE == 0 {
            return self.table(e);
        }
        let (pd, to) = self.page()?;
        for (i, p) in self.pt[pd..pd + ENTRIES].iter_mut().enumerate() {
            *p = e + i as u64 * HUGE;
        }
        self.pt[at] = to;
        Some(pd)
    }

    fn set(&mut self, a: u64, n: u64, bits: u64) {
        for m in (a & !(HUGE - 1)..a.saturating_add(n)).step_by(HUGE as usize) {
            if let Some(pd) = self.split(m / GIB) {
                self.pt[pd + (m / HUGE) as usize % ENTRIES] |= bits;
            }
        }
    }

    /// The 2 MiB page of `a` uncached, for MMIO.
    pub fn uncached(&mut self, a: u64) {
        self.set(a, 1, UNCACHED);
    }

    /// [a, a + n) by PAT entry 1; what is uncached stays so.
    pub fn write_combining(&mut self, a: u64, n: u64) {
        self.set(a, n, PAT1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pages for a map, not zeroed, and where they start.
    fn memory(low: u64) -> (Vec<u64>, core::ops::Range<usize>) {
        let n = Map::pages(low) as usize * ENTRIES;
        let v = vec![7; n + ENTRIES];
        let at = v.as_ptr().align_offset(ENTRIES * 8);
        (v, at..at + n)
    }

    /// The entry the CPU finds for `a`, and the size of its page.
    fn walk(t: &Tables, a: u64) -> Option<(u64, u64)> {
        let at = |table: u64, i: u64| unsafe { *((table & !0xfff) as *const u64).add(i as usize % ENTRIES) };
        assert_eq!(at(t.roots().0, 0), t.roots().1 | 3);
        let e = Some(at(t.roots().1, a >> 39)).filter(|e| e & 1 != 0)?;
        let e = Some(at(e, a >> 30)).filter(|e| e & 1 != 0)?;
        if e & LARGE != 0 {
            return Some((e, GIB));
        }
        Some((at(e, a >> 21), HUGE)).filter(|(e, _)| e & 1 != 0)
    }

    const FLAGS: u64 = 0xfff;

    #[test]
    fn one_to_one() {
        for gib_pages in [true, false] {
            let map = Map { gib_pages, low: 4, more: [9 * GIB + 5, 0, 11 * GIB - 1, 1 << 40] };
            let (mut m, at) = memory(4);
            let t = Tables::new(&mut m[at], &map);
            for a in (0..14 * GIB).step_by(HUGE as usize * 37).chain([600 * GIB, (1 << 40) - 1]) {
                let found = walk(&t, a);
                assert_eq!(found.is_some(), map.covers(a, 1), "{a:#x}");
                let Some((e, size)) = found else { continue };
                assert_eq!((e & !FLAGS, e & FLAGS), (a & !(size - 1), PAGE));
            }
        }
    }

    #[test]
    fn what_is_mapped() {
        let mut map = Map { gib_pages: false, low: 4, more: [9 * GIB, 0, 0, 0] };
        assert!(map.covers(0, 4 * GIB) && map.covers(9 * GIB + 7, GIB - 7));
        assert!(!map.covers(3 * GIB, GIB + 1) && !map.covers(9 * GIB + 7, GIB) && !map.covers(u64::MAX, 2));
        assert_eq!(map.end(), 4 * GIB);
        map.gib_pages = true;
        assert!(map.covers(1000 * GIB, 24 * GIB) && !map.covers(1000 * GIB, 24 * GIB + 1));
        assert_eq!(map.end(), 1 << 40);
    }

    #[test]
    fn far_devices_are_reached() {
        const FAR: u64 = 0x3800_0000_0000;
        for gib_pages in [true, false] {
            let (mut m, at) = memory(4);
            let mut t = Tables::new(&mut m[at], &Map { gib_pages, low: 4, more: [0; 4] });
            assert_eq!(walk(&t, FAR), None);
            for a in [FAR + 0x4000, FAR + 5, 3 * GIB, FAR + GIB] {
                assert_eq!(t.reach(a), Some(()));
                let (e, size) = walk(&t, a).unwrap();
                assert_eq!((e, size), (a & !(size - 1) | PAGE, if gib_pages { GIB } else { HUGE }));
            }
            assert_eq!(walk(&t, FAR + 2 * GIB).is_some(), gib_pages);
            t.uncached(FAR + HUGE);
            assert_eq!(walk(&t, FAR + HUGE).unwrap(), (FAR + HUGE | PAGE | UNCACHED, HUGE));
            // No pages left, and no such address.
            assert_eq!((1..9).filter_map(|i| t.reach(FAR - (i << 39))).count(), if gib_pages { 6 } else { 0 });
            assert_eq!(t.reach(1 << 47), None);
            assert_eq!(t.reach(u64::MAX), None);
        }
    }

    #[test]
    fn the_caching_of_a_split_gib_is_kept() {
        for gib_pages in [true, false] {
            let (mut m, at) = memory(4);
            let mut t = Tables::new(&mut m[at], &Map { gib_pages, low: 4, more: [0; 4] });
            // MMIO in a GiB of RAM, before and after a framebuffer there that covers it in part.
            t.uncached(GIB + 3 * HUGE + 5);
            t.write_combining(GIB + 2 * HUGE + 1, 2 * HUGE);
            t.uncached(GIB + 9 * HUGE);
            let flags = |i: u64| walk(&t, GIB + i * HUGE).unwrap().0 & FLAGS;
            let got: Vec<u64> = (0..11).map(flags).collect();
            let (uc, wc) = (PAGE | UNCACHED, PAGE | PAT1);
            assert_eq!(got, [PAGE, PAGE, wc, uc, wc, PAGE, PAGE, PAGE, PAGE, uc, PAGE]);
            assert_eq!(walk(&t, 2 * GIB).unwrap(), (2 * GIB | PAGE, if gib_pages { GIB } else { HUGE }));
            // Not mapped: nothing.
            t.uncached(1 << 40);
            t.write_combining(u64::MAX - 5, 9);
        }
    }
}
