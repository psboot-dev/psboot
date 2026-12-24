//! The RAM handed to U-Boot, without what it has to keep off.
use crate::lb;

/// A range [.0, .1) with its coreboot type.
pub type Range = (u64, u64, u32);

/// The most [`holes`] makes of three: 1 + 2 + 4, each cut by those before it.
pub const HOLES: usize = 7;

/// `parts` as holes in RAM, sorted and apart: each has what the ones before it leave.
pub fn holes(parts: [Range; 3], out: &mut [Range; HOLES]) -> &[Range] {
    let mut n = 0;
    for (s, e, ty) in parts {
        let before = n;
        let mut a = s;
        while a < e {
            if let Some(o) = out[..before].iter().find(|o| (o.0..o.1).contains(&a)) {
                a = o.1;
                continue;
            }
            let b = out[..before].iter().map(|o| o.0).filter(|&b| b > a).fold(e, u64::min);
            out[n] = (a, b, ty);
            n += 1;
            a = b;
        }
    }
    out[..n].sort_unstable_by_key(|h| h.0);
    &out[..n]
}

/// The RAM [a, e) to `put`: the holes in it, and what is left, which is the OS's alone from `mapped` on, where the
/// page tables U-Boot keeps end.
pub fn ram(mut a: u64, e: u64, holes: &[Range], mapped: u64, mut put: impl FnMut(Range)) {
    for &(ha, he, ty) in holes.iter().chain(&[(e, e, 0)]) {
        let (ha, he) = (ha.clamp(a, e), he.clamp(a, e));
        let cut = mapped.clamp(a, ha);
        for r in [(a, cut, lb::MEM_RAM), (cut, ha, lb::MEM_UNMAPPED), (ha, he, ty)] {
            if r.0 < r.1 {
                put(r);
            }
        }
        a = he;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAM: u32 = lb::MEM_RAM;
    const UNMAPPED: u32 = lb::MEM_UNMAPPED;

    fn cut(a: u64, e: u64, holes: &[Range], mapped: u64) -> Vec<Range> {
        let mut v = vec![];
        ram(a, e, holes, mapped, |r| v.push(r));
        v
    }

    #[test]
    fn holes_are_apart() {
        let of = |parts| holes(parts, &mut [(0, 0, 0); HOLES]).to_vec();
        assert_eq!(of([(8, 9, 1), (20, 30, 2), (12, 16, 3)]), [(8, 9, 1), (12, 16, 3), (20, 30, 2)]);
        assert_eq!(of([(8, 9, 1), (0, 0, 2), (0, 0, 3)]), [(8, 9, 1)]);
        // Within an earlier one, over its end, and around it.
        assert_eq!(of([(8, 16, 1), (10, 12, 2), (14, 18, 3)]), [(8, 16, 1), (16, 18, 3)]);
        assert_eq!(of([(8, 9, 1), (4, 12, 2), (2, 14, 3)]), [(2, 4, 3), (4, 8, 2), (8, 9, 1), (9, 12, 2), (12, 14, 3)]);
        // The most there are, for any three.
        for n in 0..1 << 18 {
            let at = |i: u32| (n >> (3 * i) & 7) as u64;
            let v = of([(at(0), at(1), 1), (at(2), at(3), 2), (at(4), at(5), 3)]);
            assert!(v.iter().all(|h| h.0 < h.1) && v.windows(2).all(|w| w[0].1 <= w[1].0), "{v:?}");
        }
    }

    #[test]
    fn ram_without_its_holes() {
        let h = [(2, 4, 16), (8, 9, 2), (12, 20, 3)];
        assert_eq!(cut(0, 16, &h, 99), [(0, 2, RAM), (2, 4, 16), (4, 8, RAM), (8, 9, 2), (9, 12, RAM), (12, 16, 3)]);
        assert_eq!(cut(3, 8, &h, 99), [(3, 4, 16), (4, 8, RAM)]);
        assert_eq!(cut(20, 30, &h, 99), [(20, 30, RAM)]);
        assert_eq!(cut(5, 5, &h, 99), []);
    }

    #[test]
    fn ram_past_the_page_tables_is_the_oss() {
        let h = [(2, 4, 16), (12, 14, 2)];
        assert_eq!(
            cut(0, 16, &h, 10),
            [(0, 2, RAM), (2, 4, 16), (4, 10, RAM), (10, 12, UNMAPPED), (12, 14, 2), (14, 16, UNMAPPED)]
        );
        assert_eq!(cut(0, 16, &h, 13)[3..], [(12, 14, 2), (14, 16, UNMAPPED)]);
        assert_eq!(cut(20, 30, &h, 10), [(20, 30, UNMAPPED)]);
        assert_eq!(cut(4, 10, &h, 10), [(4, 10, RAM)]);
    }
}
