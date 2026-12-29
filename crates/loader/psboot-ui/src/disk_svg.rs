//! An entry's SVG icon from the disk it boots from, drawn as a PNG apart from psboot, by a child process or
//! on the firmware another core, with a time and memory budget: usvg and resvg have none of their own (a few hundred bytes
//! of filters took minutes to draw), and psboot must neither stall nor run out of memory on a drive's file. The menu and the picture to the kexec then draw the
//! PNG as any other.
use crate::Instant;
#[cfg(feature = "svg")]
use crate::sys::draw_svg::draw;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The PNG's longest side.
#[cfg(feature = "svg")]
const SIDE: usize = 512;
/// How long one may take, and all of them together: a drive may have many.
const TIME: Duration = Duration::from_secs(2);
const ALL_TIME: Duration = Duration::from_secs(3);
/// How much more data memory it may take than psboot had.
pub(crate) const MEMORY: u64 = 256 << 20;
/// The most read back: a PNG [`SIDE`] px square, uncompressed.
#[cfg(feature = "svg")]
pub(crate) const PNG_MAX: usize = SIDE * SIDE * 4 + (64 << 10);

/// What was drawn of the SVGs, by their bytes' hash, none when one could not be; and the time it took.
#[derive(Default)]
struct Drawn {
    made: HashMap<u64, Option<Arc<[u8]>>>,
    spent: Duration,
}

static DRAWN: Mutex<Option<Drawn>> = Mutex::new(None);

impl Drawn {
    /// What `draw` makes for `key` in the time it is given, once; none once [`ALL_TIME`] is spent.
    fn get(&mut self, key: u64, draw: impl FnOnce(Duration) -> Option<Vec<u8>>) -> Option<Arc<[u8]>> {
        if let Some(p) = self.made.get(&key) {
            return p.clone();
        }
        let time = TIME.min(ALL_TIME.saturating_sub(self.spent));
        let start = Instant::now();
        let p = if time.is_zero() { None } else { draw(time).map(Arc::from) };
        self.spent += start.elapsed();
        if p.is_none() {
            psboot_rt::debug!(
                "an SVG icon from a disk was not drawn in {} ms and {} MiB",
                time.as_millis(),
                MEMORY >> 20
            );
        }
        self.made.insert(key, p.clone());
        p
    }
}

/// `b`, an SVG, as a PNG 512 px across at most; none when it is no SVG, or not drawn in [`TIME`],
/// what is left of [`ALL_TIME`] or [`MEMORY`]. Each is drawn once.
pub(crate) fn png(b: &[u8]) -> Option<Arc<[u8]>> {
    if b.starts_with(b"\x89PNG") || b.starts_with(b"icns") || std::str::from_utf8(b).is_err() {
        return None;
    }
    let mut h = DefaultHasher::new();
    b.hash(&mut h);
    let key = h.finish();
    let mut drawn = DRAWN.lock().unwrap_or_else(|e| e.into_inner());
    drawn.get_or_insert_default().get(key, |time| draw(b, time, MEMORY))
}

#[cfg(not(feature = "svg"))]
fn draw(_: &[u8], _: Duration, _: u64) -> Option<Vec<u8>> {
    None
}

/// Without a budget: `b` as a PNG.
#[cfg(feature = "svg")]
pub(crate) fn drawn(b: &[u8]) -> Option<Vec<u8>> {
    encode(&crate::icons::decode(b, SIDE)?)
}

/// A sprite as an RGBA PNG.
#[cfg(feature = "svg")]
fn encode(s: &crate::icons::Sprite) -> Option<Vec<u8>> {
    let data: Vec<u8> =
        s.px.iter()
            .flat_map(|&p| {
                let a = p >> 24;
                // Premultiplied back to straight colour.
                let c = |sh: u32| (((p >> sh) & 0xff) * 255 + a / 2).checked_div(a).unwrap_or(0) as u8;
                [c(16), c(8), c(0), a as u8]
            })
            .collect();
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, s.w as u32, s.h as u32);
    e.set_color(png::ColorType::Rgba);
    e.write_header().ok()?.write_image_data(&data).ok()?;
    Some(out)
}

#[cfg(test)]
#[cfg(feature = "svg")]
pub(crate) mod tests {
    use super::*;

    pub(crate) const BLUE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20"><rect width="10" height="20" fill="#0000ff"/></svg>"##;

    /// A distro logo's kind: a rounded shape filled with a gradient by `url(#…)`, a path over it.
    const LOGO: &[u8] = br##"<svg width="600" height="600" viewBox="0 0 600 600" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M50 150C50 94.8 94.8 50 150 50H300C438 50 550 162 550 300C550 438 438 550 300 550C162 550 50 438 50 300V150Z" fill="url(#g)"/><path d="M200 200H400V400H200Z" fill="white"/><defs><linearGradient id="g" x1="50" y1="50" x2="550" y2="550" gradientUnits="userSpaceOnUse"><stop stop-color="#8f5bd8"/><stop offset="1" stop-color="#3c2b8e"/></linearGradient></defs></svg>"##;

    #[test]
    fn an_svg_is_a_png() {
        let p = png(BLUE).unwrap();
        assert!(crate::icons::raster(&p));
        let s = crate::icons::decode(&p, 40).unwrap();
        assert_eq!((s.w, s.h), (20, 40));
        assert_eq!(s.px[20 * 20 + 10], 0xff0000ff);
        // Kept: the same bytes are not drawn again.
        assert!(Arc::ptr_eq(&p, &png(BLUE).unwrap()));
        // As Bazzite's only picture of its logo (hicolor scalable): drawn whole.
        let s = crate::icons::decode(&png(LOGO).unwrap(), 64).unwrap();
        assert_eq!((s.w, s.h), (64, 64));
        assert_eq!(s.px[0] >> 24, 0);
        assert_eq!(s.px[32 * 64 + 32], 0xffffffff);
        assert_eq!(s.px[12 * 64 + 12] >> 24, 0xff);
        assert!(png(b"not an icon").is_none());
        assert!(png(&crate::icons::tests::png_file(4, 4, [1, 2, 3])).is_none());
    }

    /// Icons that take for ever: the budget of all of them ends, what was drawn before stays.
    #[test]
    fn all_svgs_have_one_budget() {
        let mut d = Drawn::default();
        assert!(d.get(1, |time| (time == TIME).then(|| vec![1])).is_some());
        d.spent = ALL_TIME - Duration::from_millis(500);
        assert!(d.get(2, |time| (time > Duration::from_millis(500)).then(Vec::new)).is_none());
        d.spent = ALL_TIME;
        assert!(d.get(3, |_| panic!("no time left")).is_none());
        assert!(d.get(1, |_| panic!("drawn already")).is_some());
    }
}
