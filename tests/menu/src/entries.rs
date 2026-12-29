// The menu that psboot-test-menu shows on the firmware and psboot-ui's tests draw on Linux.

pub const SIZE: (usize, usize) = (1280, 800);

/// Its picture there, by [`sum`].
pub const SUM: u64 = 0x1df112b4b15ea8d5;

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

/// Of a picture's pixels in XRGB8888, the unused byte being anything.
pub fn sum(px: &[u32]) -> u64 {
    px.iter().fold(0, |s, p| s.wrapping_mul(31).wrapping_add(u64::from(p & 0xff_ffff)))
}
