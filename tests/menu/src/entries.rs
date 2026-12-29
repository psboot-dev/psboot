// The menu that psboot-test-menu shows on the firmware and psboot-ui's tests draw on Linux.

pub const SIZE: (usize, usize) = (1280, 800);

/// The themes it is shown in, psboot's own look first, and its picture there by [`sum`].
pub const THEMES: [(Option<&str>, u64); 4] =
    [(None, 0x1df112b4b15ea8d5), (Some("classic"), 0xbf259573ff59c13), (Some("paint"), 0x199924b9bcf48c3), (Some("plain"), 0x3e7b83b5aaaacfd0)];

pub fn entries() -> Vec<Item> {
    let entry = |title: &str, id: &str, color| Item {
        title: title.into(),
        root: "NVMe".into(),
        look: Look::system(id, title, color),
        ..Default::default()
    };
    vec![
        entry("Fedora Linux 45", "fedora", 0x51a2da),
        entry("Windows 11", "windows", 0x0078d4),
        entry("An OS without a logo", "none", 0x2f7d6d),
    ]
}

/// The picture of [`disks`] by [`sum`], and with letters for all of them: on a firmware that lets no other core draw.
pub const DISKS: (u64, u64) = (0x3ced15ecbe1e88c5, 0x587b61f90e0e8b6f);

/// With SVG logos of their disks', `drawn` or not: two good ones, one that resvg panics at, one that takes hours to
/// draw, one that takes gigabytes.
pub fn disks(drawn: bool) -> Vec<Item> {
    let svg = |inside: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">{inside}</svg>"#);
    let logo = |color: &str| {
        svg(&format!(
            r##"<path d="M5 15C5 9 9 5 15 5H30C44 5 55 16 55 30C55 44 44 55 30 55Z" fill="url(#g)"/><defs><linearGradient id="g"><stop stop-color="{color}"/><stop offset="1" stop-color="#3c2b8e"/></linearGradient></defs>"##
        ))
    };
    let broken = r##"<filter id="f" height="1e38"><feTile/></filter><rect width="9" height="9" filter="url(#f)"/>"##;
    let slow = r##"<filter id="f" x="-1000" y="-1000" width="2000" height="2000"><feTurbulence baseFrequency="0.9" numOctaves="1000000000"/></filter><rect width="64" height="64" filter="url(#f)"/>"##;
    let big = r#"<g opacity="0.5"><rect width="64" height="64"/>"#.repeat(900) + &"</g>".repeat(900);
    let entry = |(title, svg): (&str, String)| Item {
        title: title.into(),
        look: Look { name: title.into(), icon: drawn.then(|| svg.into_bytes().into()), own: true, ..Default::default() },
        ..Default::default()
    };
    [
        ("Good", logo("#8f5bd8")),
        ("Better", logo("#d85b5b")),
        ("Broken", svg(broken)),
        ("Slow", svg(slow)),
        ("Big", svg(&big)),
    ]
    .map(entry)
    .into()
}

/// Of a picture's pixels in XRGB8888, the unused byte being anything.
pub fn sum(px: &[u32]) -> u64 {
    px.iter().fold(0, |s, p| s.wrapping_mul(31).wrapping_add(u64::from(p & 0xff_ffff)))
}
