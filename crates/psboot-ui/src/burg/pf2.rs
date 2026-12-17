//! GRUB's PFF2 bitmap fonts, as BURG's font/font.c reads them: big-endian sections `FILE` ("PFF2"), `NAME`,
//! `FAMI`, `WEIG`, `SLAN`, `PTSZ`, `MAXW`, `MAXH`, `ASCE`, `DESC`, `CHIX` (code point, storage flags, offset) and
//! `DATA`. A glyph is its width, height, x and y offset and advance, then its pixels one bit each, rows packed
//! without padding. Glyphs are read when first drawn.
//!
//! A theme names a font `Family Style Size`. [`Faces::find`] takes the font whose NAME is that, as
//! `grub_font_get` does, else the nearest size of that family; with none, the caller keeps the built-in font.
use psboot_core::log;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The most font files read for a theme.
pub const FILES_MAX: usize = 64;
/// The most bytes of one font file.
pub const FILE_MAX: u64 = 8 << 20;
/// The most bytes of all a theme's font files.
const BYTES_MAX: u64 = 32 << 20;
/// The widest or highest glyph drawn.
const SIDE_MAX: usize = 512;
/// Glyphs kept for each font before the kept ones are dropped.
const KEPT_MAX: usize = 4096;

/// The name BURG's graphics font has unless `gfxfont` says otherwise: text without a font, and glyph fills.
pub const DEFAULT: &str = "Unifont Regular 16";

/// One character's picture: `w`×`h` bits, its top left `x` right of the pen and `y` up from the baseline to its
/// bottom, and how far the pen moves.
#[derive(Debug, PartialEq, Eq)]
pub struct Glyph {
    pub w: usize,
    pub h: usize,
    pub x: i32,
    pub y: i32,
    pub advance: i32,
    bits: Vec<u8>,
}

impl Glyph {
    /// Whether the pixel (x, y) from the glyph's top left is set.
    pub fn on(&self, x: usize, y: usize) -> bool {
        let i = y * self.w + x;
        x < self.w && y < self.h && self.bits.get(i / 8).is_some_and(|b| b & (0x80 >> (i % 8)) != 0)
    }
}

/// A font file read.
pub struct Face {
    pub name: String,
    pub family: Option<String>,
    pub bold: bool,
    pub size: i32,
    pub ascent: i32,
    pub descent: i32,
    /// Code points in rising order, with where their glyph is in the file.
    index: Vec<(u32, u32)>,
    data: Vec<u8>,
    kept: Mutex<HashMap<u32, Option<Arc<Glyph>>>>,
}

impl std::fmt::Debug for Face {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Face({:?}, {} glyphs)", self.name, self.index.len())
    }
}

fn be16(b: &[u8], at: usize) -> Option<i32> {
    Some(i16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?) as i32)
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

impl Face {
    /// A PFF2 file; `None` where it is not one or lacks what BURG requires (a size, ascent, descent and glyphs).
    pub fn parse(data: Vec<u8>) -> Option<Face> {
        if data.get(..12)? != b"FILE\0\0\0\x04PFF2" {
            return None;
        }
        let (mut name, mut family, mut bold, mut size) = (None, None, false, 0);
        let (mut maxw, mut maxh, mut ascent, mut descent) = (0, 0, 0, 0);
        let mut index = vec![];
        let mut at = 12usize;
        while let (Some(tag), Some(len)) = (data.get(at..at + 4), be32(&data, at + 4)) {
            let start = at + 8;
            if tag == b"DATA" {
                break;
            }
            let end = start.checked_add(len as usize).filter(|&e| e <= data.len())?;
            let body = &data[start..end];
            let text = || String::from_utf8_lossy(body.split(|&b| b == 0).next().unwrap_or_default()).into_owned();
            let short = || (len == 2).then(|| be16(body, 0)).flatten();
            match tag {
                b"NAME" => name = Some(text()),
                b"FAMI" => family = Some(text()),
                b"WEIG" => bold = text() == "bold",
                b"PTSZ" => size = short()?,
                b"MAXW" => maxw = short()?,
                b"MAXH" => maxh = short()?,
                b"ASCE" => ascent = short()?,
                b"DESC" => descent = short()?,
                b"CHIX" => {
                    if len % 9 != 0 {
                        return None;
                    }
                    index = Vec::with_capacity(body.len() / 9);
                    for e in body.as_chunks::<9>().0 {
                        let code = be32(e, 0)?;
                        if index.last().is_some_and(|&(last, _)| code <= last) {
                            return None;
                        }
                        index.push((code, be32(e, 5)?));
                    }
                }
                _ => {}
            }
            at = end;
        }
        if maxw == 0 || maxh == 0 || index.is_empty() || ascent == 0 || descent == 0 {
            return None;
        }
        let name = name.unwrap_or_else(|| "Unknown".into());
        Some(Face { name, family, bold, size, ascent, descent, index, data, kept: Mutex::default() })
    }

    /// The distance between two lines' baselines, as `grub_font_get_height` gives it: ascent, descent and a
    /// leading of 1.
    pub fn height(&self) -> i32 {
        self.ascent.saturating_add(self.descent).saturating_add(1)
    }

    /// The glyph of `code`; `None` when the font has none or its record is broken.
    pub fn glyph(&self, code: u32) -> Option<Arc<Glyph>> {
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(g) = kept.get(&code) {
            return g.clone();
        }
        let g = self.read(code).map(Arc::new);
        if kept.len() >= KEPT_MAX {
            kept.clear();
        }
        kept.insert(code, g.clone());
        g
    }

    fn read(&self, code: u32) -> Option<Glyph> {
        let i = self.index.binary_search_by_key(&code, |e| e.0).ok()?;
        let at = self.index[i].1 as usize;
        let d = &self.data;
        let (w, h) = (be16(d, at)? as u16 as usize, be16(d, at + 2)? as u16 as usize);
        if w > SIDE_MAX || h > SIDE_MAX {
            return None;
        }
        let len = (w * h).div_ceil(8);
        let bits = d.get(at + 10..(at + 10).checked_add(len)?)?.to_vec();
        Some(Glyph { w, h, x: be16(d, at + 4)?, y: be16(d, at + 6)?, advance: be16(d, at + 8)?, bits })
    }
}

/// `Family Style Size` cut into its family, whether the style is bold, and its size.
fn words(name: &str) -> Option<(String, bool, i32)> {
    let w: Vec<&str> = name.split_whitespace().collect();
    let (size, rest) = w.split_last()?;
    let size: i32 = size.parse().ok()?;
    let (style, family) = rest.split_last()?;
    (!family.is_empty()).then(|| (family.join(" "), style.contains("Bold"), size))
}

/// The fonts a theme may name.
#[derive(Debug, Default)]
pub struct Faces {
    faces: Vec<Face>,
}

impl Faces {
    #[cfg(test)]
    pub fn new(faces: Vec<Face>) -> Faces {
        Faces { faces }
    }

    /// The `*.pf2` files of theme `name` of the tree at `themes_root`: in the theme's own directory, in the
    /// tree's `fonts`, and in the `fonts` beside the tree (BURG's own place), in that order of preference. Regular
    /// files only, no directory or file through a link; at most [`FILES_MAX`] files of [`FILE_MAX`] bytes.
    pub fn load(themes_root: &Path, name: &str) -> Faces {
        let mut dirs = vec![];
        if !name.is_empty() && !name.contains('/') && name != "." && name != ".." {
            dirs.push(themes_root.join(name));
        }
        dirs.push(themes_root.join("fonts"));
        if let Some(up) = themes_root.parent() {
            dirs.push(up.join("fonts"));
        }
        let mut faces = vec![];
        let (mut files, mut bytes) = (0, 0u64);
        for dir in dirs {
            if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let mut names: Vec<PathBuf> = fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "pf2"))
                .collect();
            names.sort();
            for p in names {
                if files >= FILES_MAX || bytes >= BYTES_MAX {
                    log!("theme {name}: too many fonts; the rest are not read");
                    return Faces { faces };
                }
                files += 1;
                let Ok(b) = psboot_core::read_file(&p, FILE_MAX.min(BYTES_MAX - bytes)) else {
                    log!("theme {name}: font {} not read", p.display());
                    continue;
                };
                bytes += b.len() as u64;
                match Face::parse(b) {
                    Some(f) => faces.push(f),
                    None => log!("theme {name}: {} is no PF2 font", p.display()),
                }
            }
        }
        Faces { faces }
    }

    /// The font a theme's `font` value names: the first whose NAME is it; else, of those of its family (FAMI,
    /// else the first words of NAME), the one of the same weight first, then the nearest size, then the smaller.
    pub fn find(&self, name: &str) -> Option<&Face> {
        let name = name.trim();
        if let Some(f) = self.faces.iter().find(|f| f.name == name) {
            return Some(f);
        }
        let (family, bold, size) = words(name)?;
        let of = |f: &Face| f.family.clone().or_else(|| words(&f.name).map(|w| w.0));
        self.faces
            .iter()
            .filter(|f| of(f).is_some_and(|fam| fam.eq_ignore_ascii_case(&family)))
            .min_by_key(|f| (f.bold != bold, (f.size - size).unsigned_abs(), f.size))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::burg::tree::tests::scratch;

    /// One glyph to write: code point, its rows (`#` set), x and y offset, advance.
    pub(crate) struct Draft {
        pub code: u32,
        pub rows: Vec<String>,
        pub x: i16,
        pub y: i16,
        pub advance: i16,
    }

    pub(crate) fn draft<S: AsRef<str>>(code: u32, rows: &[S], x: i16, y: i16, advance: i16) -> Draft {
        let rows = rows.iter().map(|r| r.as_ref().to_string()).collect();
        Draft { code, rows, x, y, advance }
    }

    /// A PFF2 file of `glyphs` (sorted by code point here), with these header values.
    pub(crate) fn write(
        name: &str,
        family: &str,
        bold: bool,
        size: i16,
        ascent: i16,
        descent: i16,
        glyphs: &[Draft],
    ) -> Vec<u8> {
        let mut glyphs: Vec<&Draft> = glyphs.iter().collect();
        glyphs.sort_by_key(|g| g.code);
        let sect = |out: &mut Vec<u8>, tag: &[u8], body: &[u8]| {
            out.extend(tag);
            out.extend((body.len() as u32).to_be_bytes());
            out.extend(body);
        };
        let mut out = vec![];
        sect(&mut out, b"FILE", b"PFF2");
        sect(&mut out, b"NAME", format!("{name}\0").as_bytes());
        sect(&mut out, b"FAMI", format!("{family}\0").as_bytes());
        sect(&mut out, b"WEIG", if bold { b"bold\0" } else { b"normal\0" });
        sect(&mut out, b"SLAN", b"normal\0");
        let maxw = glyphs.iter().map(|g| g.rows.iter().map(|r| r.len()).max().unwrap_or(0)).max().unwrap_or(0);
        let maxh = glyphs.iter().map(|g| g.rows.len()).max().unwrap_or(0);
        for (tag, v) in
            [(b"PTSZ", size), (b"MAXW", maxw as i16), (b"MAXH", maxh as i16), (b"ASCE", ascent), (b"DESC", descent)]
        {
            sect(&mut out, tag, &v.to_be_bytes());
        }
        let data_at = out.len() + 8 + glyphs.len() * 9 + 8;
        let mut data = vec![];
        let mut chix = vec![];
        for g in &glyphs {
            let w = g.rows.iter().map(|r| r.len()).max().unwrap_or(0);
            chix.extend(g.code.to_be_bytes());
            chix.push(0);
            chix.extend(((data_at + data.len()) as u32).to_be_bytes());
            for v in [w as i16, g.rows.len() as i16, g.x, g.y, g.advance] {
                data.extend(v.to_be_bytes());
            }
            let bits: Vec<bool> =
                g.rows.iter().flat_map(|r| (0..w).map(move |i| r.as_bytes().get(i) == Some(&b'#'))).collect();
            data.extend(
                bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |b, (i, &on)| b | (on as u8) << (7 - i))),
            );
        }
        sect(&mut out, b"CHIX", &chix);
        out.extend(b"DATA");
        out.extend(u32::MAX.to_be_bytes());
        out.extend(data);
        out
    }

    /// A small font: 'A' (3×3 with a hole), 'B' (a 2×2 block lifted by one), a space.
    pub(crate) fn small(name: &str, family: &str, bold: bool, size: i16) -> Vec<u8> {
        let glyphs = [
            draft('A' as u32, &["###", "#.#", "###"], 0, 0, 4),
            draft('B' as u32, &["##", "##"], 1, 1, 4),
            draft::<&str>(' ' as u32, &[], 0, 0, 3),
        ];
        write(name, family, bold, size, 3, 1, &glyphs)
    }

    #[test]
    fn a_font_is_read() {
        let f = Face::parse(small("Test Regular 3", "Test", false, 3)).unwrap();
        assert_eq!((f.name.as_str(), f.family.as_deref(), f.bold, f.size), ("Test Regular 3", Some("Test"), false, 3));
        assert_eq!((f.ascent, f.descent, f.height()), (3, 1, 5));
        let a = f.glyph('A' as u32).unwrap();
        assert_eq!((a.w, a.h, a.x, a.y, a.advance), (3, 3, 0, 0, 4));
        let set: Vec<bool> = (0..9).map(|i| a.on(i % 3, i / 3)).collect();
        assert_eq!(set, [true, true, true, true, false, true, true, true, true]);
        assert!(!a.on(3, 0) && !a.on(0, 3));
        let b = f.glyph('B' as u32).unwrap();
        assert_eq!((b.w, b.h, b.x, b.y), (2, 2, 1, 1));
        assert!(b.on(1, 1));
        let space = f.glyph(' ' as u32).unwrap();
        assert_eq!((space.w, space.h, space.advance), (0, 0, 3));
        assert!(f.glyph('C' as u32).is_none());
        // The second time from what is kept.
        assert!(Arc::ptr_eq(&f.glyph('A' as u32).unwrap(), &a));
    }

    #[test]
    fn broken_fonts_are_none_or_lose_a_glyph() {
        let good = small("T Regular 3", "T", false, 3);
        // Cut anywhere before the glyphs: no font, no panic.
        let data = good.windows(4).position(|w| w == b"DATA").unwrap();
        for n in 0..data {
            assert!(Face::parse(good[..n].to_vec()).is_none(), "{n}");
        }
        // Cut in the glyphs: the font, and the glyphs that are whole.
        let f = Face::parse(good[..good.len() - 1].to_vec()).unwrap();
        assert!(f.glyph(' ' as u32).is_some() && f.glyph('B' as u32).is_none());
        // Not PFF2, a section longer than the file, an index out of order or of a broken length.
        let mut b = good.clone();
        b[8..12].copy_from_slice(b"PFF1");
        assert!(Face::parse(b).is_none());
        let name = good.windows(4).position(|w| w == b"NAME").unwrap();
        let mut b = good.clone();
        b[name + 4..name + 8].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(Face::parse(b).is_none());
        let chix = good.windows(4).position(|w| w == b"CHIX").unwrap();
        let mut b = good.clone();
        b.swap(chix + 8 + 3, chix + 8 + 9 + 3);
        assert!(Face::parse(b).is_none());
        let mut b = good.clone();
        b[chix + 7] -= 1;
        assert!(Face::parse(b).is_none());
        // Offsets that lie, sizes that are huge: no glyph, no large allocation.
        for (field, value) in [(5usize, u32::MAX), (5, 0), (5, good.len() as u32 - 3)] {
            let mut b = good.clone();
            let e = chix + 8 + 9; // 'A'
            b[e + field..e + field + 4].copy_from_slice(&value.to_be_bytes());
            let f = Face::parse(b).unwrap();
            assert!(f.glyph('A' as u32).is_none_or(|g| g.w <= SIDE_MAX && g.h <= SIDE_MAX));
        }
        let a_at = be32(&good, chix + 8 + 9 + 5).unwrap() as usize;
        for wh in [[0xff, 0xff, 0xff, 0xff], [0x02, 0x01, 0x00, 0x01], [0x00, 0x01, 0x7f, 0xff]] {
            let mut b = good.clone();
            b[a_at..a_at + 4].copy_from_slice(&wh);
            assert!(Face::parse(b).unwrap().glyph('A' as u32).is_none());
        }
        // Without an ascent BURG refuses the font.
        let asce = good.windows(4).position(|w| w == b"ASCE").unwrap();
        let mut b = good.clone();
        b[asce + 8..asce + 10].copy_from_slice(&[0, 0]);
        assert!(Face::parse(b).is_none());
    }

    #[test]
    fn a_name_finds_its_font_or_its_family() {
        let face = |name, family, bold, size| Face::parse(small(name, family, bold, size)).unwrap();
        let faces = Faces::new(vec![
            face("Helvetica Bold 27", "Helvetica", true, 27),
            face("Helvetica Regular 14", "Helvetica", false, 14),
            face("Helvetica Bold 12", "Helvetica", true, 12),
            face("DejaVu Sans Mono Regular 16", "DejaVu Sans Mono", false, 16),
            face("Odd Name", "Odd", false, 9),
        ]);
        let found = |n: &str| faces.find(n).map(|f| f.name.as_str());
        assert_eq!(found("Helvetica Bold 27"), Some("Helvetica Bold 27"));
        assert_eq!(found("Odd Name"), Some("Odd Name"));
        // The same weight first, then the nearest size, the smaller of two as near.
        assert_eq!(found("Helvetica Bold 22"), Some("Helvetica Bold 27"));
        assert_eq!(found("Helvetica Bold 13"), Some("Helvetica Bold 12"));
        assert_eq!(found("Helvetica Regular 29"), Some("Helvetica Regular 14"));
        assert_eq!(found("helvetica Bold 19"), Some("Helvetica Bold 12"));
        assert_eq!(found("DejaVu Sans Mono Bold 12"), Some("DejaVu Sans Mono Regular 16"));
        // Another family, no size, nothing: none.
        for n in ["Sans Bold 16", "Helvetica Bold", "Helvetica", "", "27"] {
            assert_eq!(found(n), None, "{n}");
        }
    }

    #[test]
    fn fonts_are_found_in_three_places_and_not_through_links() {
        let top = scratch("fonts");
        let root = top.join("themes");
        let put = |rel: &str, b: &[u8]| {
            let p = top.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b).unwrap();
        };
        put("themes/t/own.pf2", &small("Own Regular 3", "Own", false, 3));
        put("themes/fonts/tree.pf2", &small("Tree Regular 3", "Tree", false, 3));
        put("fonts/beside.pf2", &small("Beside Regular 3", "Beside", false, 3));
        put("fonts/beside.txt", &small("Text Regular 3", "Text", false, 3));
        put("fonts/junk.pf2", b"not a font");
        put("themes/other/other.pf2", &small("Other Regular 3", "Other", false, 3));
        put("elsewhere/linked.pf2", &small("Linked Regular 3", "Linked", false, 3));
        std::os::unix::fs::symlink(top.join("elsewhere/linked.pf2"), root.join("fonts/linked.pf2")).unwrap();
        std::os::unix::fs::symlink(top.join("elsewhere"), root.join("t/fonts")).unwrap();
        let faces = Faces::load(&root, "t");
        let names: Vec<&str> = faces.faces.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Own Regular 3", "Tree Regular 3", "Beside Regular 3"]);
        // A linked theme directory is not read.
        std::os::unix::fs::symlink(root.join("other"), root.join("u")).unwrap();
        assert_eq!(Faces::load(&root, "u").faces.len(), 2);
        assert_eq!(Faces::load(&root, "../t").faces.len(), 2);
        // At most FILES_MAX files.
        for i in 0..FILES_MAX + 3 {
            put(&format!("themes/many/{i:03}.pf2"), &small(&format!("M Regular {i}"), "M", false, i as i16));
        }
        assert_eq!(Faces::load(&root, "many").faces.len(), FILES_MAX);
    }
}
