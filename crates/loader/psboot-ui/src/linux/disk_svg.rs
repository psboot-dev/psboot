//! An entry's SVG icon from the disk it boots from, drawn as a PNG by a child process with a time and memory
//! budget: usvg and resvg have none of their own (a few hundred bytes of filters took minutes to draw), and psboot
//! must neither stall nor run out of memory on a drive's file. The menu and the picture to the kexec then draw the
//! PNG as any other.
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The PNG's longest side.
#[cfg(feature = "svg")]
const SIDE: usize = 512;
/// How long the child may draw one, and all of them together: a drive may have many.
const TIME: Duration = Duration::from_secs(2);
const ALL_TIME: Duration = Duration::from_secs(3);
/// How much more data memory the child may have than psboot had.
const MEMORY: u64 = 256 << 20;
/// The most read back: a PNG [`SIDE`] px square, uncompressed.
#[cfg(feature = "svg")]
const PNG_MAX: usize = SIDE * SIDE * 4 + (64 << 10);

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

/// Draws `b` in a child that may have `memory` bytes more data than this process, killed after `time`.
#[cfg(feature = "svg")]
fn draw(b: &[u8], time: Duration, memory: u64) -> Option<Vec<u8>> {
    let limit = mapped()?.saturating_add(memory);
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return None;
    }
    let (r, w) = (fds[0], fds[1]);
    // SAFETY: the child is this thread alone; it draws, writes to the pipe and leaves by _exit, never returning
    // here and running no exit handler (psboot's give the console back).
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe { libc::close(r) };
        // Nothing of the child's on psboot's console: not the message of a panic or of memory it was refused, nor
        // psboot's panic hook, which would take the screen.
        std::panic::set_hook(Box::new(|_| {}));
        let null = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY) };
        if null >= 0 {
            unsafe { libc::dup2(null, 1) };
            unsafe { libc::dup2(null, 2) };
        }
        let rl = libc::rlimit { rlim_cur: limit, rlim_max: limit };
        let ok = unsafe { libc::setrlimit(libc::RLIMIT_DATA, &rl) } == 0
            && crate::icons::decode(b, SIDE).and_then(|s| encode(&s)).is_some_and(|p| write_all(w, &p));
        unsafe { libc::_exit(if ok { 0 } else { 1 }) }
    }
    unsafe { libc::close(w) };
    if pid < 0 {
        unsafe { libc::close(r) };
        return None;
    }
    let out = read_until(r, time);
    unsafe { libc::close(r) };
    let mut st = 0;
    if out.is_none() {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    unsafe { libc::waitpid(pid, &mut st, 0) };
    out.filter(|p| libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0 && p.starts_with(b"\x89PNG"))
}

/// The bytes of this process's data (/proc/self/statm's): what RLIMIT_DATA counts, private writable memory. Not
/// its whole address space: a thread's malloc arena reserves 64 MiB that it fills without mapping more.
#[cfg(feature = "svg")]
fn mapped() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(5)?.parse().ok()?;
    Some(pages * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64)
}

#[cfg(feature = "svg")]
fn write_all(fd: i32, mut b: &[u8]) -> bool {
    while !b.is_empty() {
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        if n <= 0 {
            return false;
        }
        b = &b[n as usize..];
    }
    true
}

/// What the pipe brings until its end, [`PNG_MAX`] at most; none when it is not over by `time`.
#[cfg(feature = "svg")]
fn read_until(fd: i32, time: Duration) -> Option<Vec<u8>> {
    let end = std::time::Instant::now() + time;
    let (mut out, mut buf) = (vec![], [0u8; 1 << 16]);
    loop {
        let left = end.saturating_duration_since(std::time::Instant::now());
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        match unsafe { libc::poll(&mut p, 1, left.as_millis().max(1) as i32) } {
            0 => return None,
            n if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => continue,
            n if n < 0 => return None,
            _ => {}
        }
        match unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } {
            0 => return Some(out),
            n if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
            n if n < 0 => return None,
            n => {
                out.extend_from_slice(&buf[..n as usize]);
                if out.len() > PNG_MAX {
                    return None;
                }
            }
        }
        if std::time::Instant::now() >= end {
            return None;
        }
    }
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
mod tests {
    use super::*;

    const BLUE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20"><rect width="10" height="20" fill="#0000ff"/></svg>"##;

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

    #[test]
    fn an_svg_that_takes_too_long_is_none() {
        // Turbulence over a filter region 2000 times the picture: over a second to draw in release.
        let slow = br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><filter id="f" x="-1000" y="-1000" width="2000" height="2000"><feTurbulence baseFrequency="0.9" numOctaves="1000000000"/></filter><rect width="64" height="64" filter="url(#f)"/></svg>"#;
        let t = std::time::Instant::now();
        assert!(draw(slow, Duration::from_millis(200), MEMORY).is_none());
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_svg_that_needs_too_much_memory_is_none() {
        let rects: String =
            (0..20_000).map(|i| format!(r#"<rect x="{}" y="{}" width="1" height="1"/>"#, i % 100, i / 200)).collect();
        let big = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">{rects}</svg>"#);
        assert!(draw(big.as_bytes(), Duration::from_secs(60), 1 << 20).is_none());
        assert!(draw(big.as_bytes(), Duration::from_secs(60), MEMORY).is_some());
        assert!(draw(BLUE, TIME, MEMORY).is_some());
    }
}
