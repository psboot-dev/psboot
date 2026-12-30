//! UCS-2 text with its NUL, made a piece at a time; what does not fit is cut.
#[derive(Clone, Copy)]
pub struct Ucs2<const N: usize> {
    c: [u16; N],
    n: usize,
    cut: bool,
}

pub type Text = Ucs2<128>;
/// A file's path.
pub type Path = Ucs2<256>;

impl<const N: usize> Ucs2<N> {
    pub const fn new() -> Self {
        Ucs2 { c: [0; N], n: 0, cut: false }
    }

    pub fn push(&mut self, c: u16) -> &mut Self {
        if self.n + 1 < N {
            self.c[self.n] = c;
            self.n += 1;
        } else {
            self.cut = true;
        }
        self
    }

    pub fn extend(&mut self, s: impl IntoIterator<Item = u16>) -> &mut Self {
        s.into_iter().for_each(|c| _ = self.push(c));
        self
    }

    pub fn ascii(&mut self, s: &[u8]) -> &mut Self {
        self.extend(s.iter().map(|&c| c as u16))
    }

    /// Up to its NUL.
    pub unsafe fn ucs2(&mut self, s: *const u16) -> &mut Self {
        let mut p = s;
        while !p.is_null() && unsafe { *p } != 0 && self.n + 1 < N {
            self.push(unsafe { *p });
            p = unsafe { p.add(1) };
        }
        self
    }

    /// `v` in decimal, at least `width` digits.
    pub fn num(&mut self, v: u64, width: usize) -> &mut Self {
        let mut d = [0u8; 20];
        let (mut v, mut i) = (v, 0);
        while v > 0 || i < width.max(1) {
            d[i] = b'0' + (v % 10) as u8;
            (v, i) = (v / 10, i + 1);
        }
        d[..i].iter().rev().for_each(|&c| _ = self.push(c as u16));
        self
    }

    /// The low `digits` hex digits of `v`.
    pub fn hex(&mut self, v: u64, digits: usize) -> &mut Self {
        (0..digits).rev().for_each(|i| _ = self.push(b"0123456789abcdef"[(v >> (4 * i)) as usize & 15] as u16));
        self
    }

    /// A version as UEFI packs one: major in the high half, minor in the low one.
    pub fn version(&mut self, v: u32) -> &mut Self {
        self.num((v >> 16) as u64, 1).push(b'.' as u16).num((v & 0xffff) as u64, 2)
    }

    /// Whether nothing was cut.
    pub fn whole(&self) -> bool {
        !self.cut
    }

    pub fn chars(&self) -> &[u16] {
        &self.c[..self.n]
    }

    /// With its NUL.
    pub fn get(&self) -> &[u16] {
        &self.c[..=self.n]
    }
}

/// Kernel arguments in place, as systemd-stub's mangle_stub_cmdline has them: without white space and control
/// characters at the ends, those inside each a space. Returns how many characters are left.
pub fn mangle(w: &mut [u16]) -> usize {
    let space = |c: u16| c <= 0x20 || c == 0x7f;
    let from = w.iter().position(|&c| !space(c)).unwrap_or(w.len());
    let to = w.iter().rposition(|&c| !space(c)).map_or(from, |i| i + 1);
    w.copy_within(from..to, 0);
    w[..to - from].iter_mut().filter(|c| space(**c)).for_each(|c| *c = b' ' as u16);
    to - from
}

/// The kernel arguments of `parts` in `w`, each as [`mangle`] has it, a space between two. Returns how many
/// characters they are, at most those of the parts and one for each.
pub fn join<P: IntoIterator<Item = u16>>(w: &mut [u16], parts: impl Iterator<Item = P>) -> usize {
    let mut n = 0;
    for p in parts {
        if n > 0 {
            w[n] = b' ' as u16;
            n += 1;
        }
        let at = n;
        for c in p {
            w[n] = c;
            n += 1;
        }
        n = at + mangle(&mut w[at..n]);
    }
    mangle(&mut w[..n])
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_formats::ucs2::decode;

    #[test]
    fn arguments_as_systemd_stub_has_them() {
        let join = |parts: &[&[u8]]| {
            let mut w = vec![0xffff; parts.iter().map(|p| p.len() + 1).sum()];
            let n = join(&mut w, parts.iter().map(|p| decode(p)));
            String::from_utf16(&w[..n]).unwrap()
        };
        assert_eq!(join(&[b"quiet rw"]), "quiet rw");
        assert_eq!(join(&[b" \ta=1\nb=\"x\ty\" \x7f\n\0junk"]), "a=1 b=\"x y\"");
        assert_eq!(join(&[b" a \0", b"", b"b\n", b" "]), "a  b");
        assert_eq!(join(&[b"", b" ", "é=한\u{ffff}".as_bytes(), "😺 c".as_bytes()]), "é=한\u{ffff} c");
        assert_eq!(join(&[b"a \xff"]), "a");
        assert_eq!((join(&[]), join(&[b""]), join(&[b" ", b"\0"])), Default::default());
        // As long as they get.
        assert_eq!(join(&[b"ab", b"cd", b"ef"]), "ab cd ef");
    }
}
