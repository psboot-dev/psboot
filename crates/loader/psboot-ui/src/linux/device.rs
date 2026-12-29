//! An event device's ioctls.
use crate::evdev::*;
use crate::pad::Stick;
use crate::pointer::{Axis, Kind};
use std::fs::File;
use std::os::fd::AsRawFd;

pub const EVENT_SIZE: usize = size_of::<libc::input_event>();

/// The events in what a read of an event device brought.
pub fn events(b: &[u8]) -> impl Iterator<Item = Event> + '_ {
    b.chunks_exact(EVENT_SIZE).map(|e| {
        // The time first, whatever its size; then type, code and value.
        let e = &e[EVENT_SIZE - 8..];
        (
            u16::from_ne_bytes([e[0], e[1]]),
            u16::from_ne_bytes([e[2], e[3]]),
            i32::from_ne_bytes([e[4], e[5], e[6], e[7]]),
        )
    })
}

/// _IOC(_IOC_READ, 'E', nr, len).
fn read_ioctl(nr: u64, len: usize) -> libc::Ioctl {
    (0x8000_0000 | (len as u64) << 16 | 0x45 << 8 | nr) as libc::Ioctl
}

/// EVIOCGRAB: the device's events are ours alone, kept from the console underneath.
pub fn grab(f: &File) {
    const EVIOCGRAB: libc::Ioctl = 0x4004_4590;
    unsafe { libc::ioctl(f.as_raw_fd(), EVIOCGRAB, 1) };
}

/// EVIOCGID: bus, vendor, product, version.
pub fn id(f: &File) -> [u16; 4] {
    let mut id = [0u16; 4];
    unsafe { libc::ioctl(f.as_raw_fd(), read_ioctl(0x02, size_of_val(&id)), id.as_mut_ptr()) };
    id
}

/// EVIOCGBIT: the codes of type `ev` the device has, as a bitmap.
pub fn bits(f: &File, ev: u16) -> Vec<u8> {
    let len = match ev {
        EV_KEY => KEY_MAX / 8 + 1,
        EV_REL => 2,
        _ => 8,
    };
    let mut b = vec![0u8; len];
    unsafe { libc::ioctl(f.as_raw_fd(), read_ioctl(0x20 + u64::from(ev), len), b.as_mut_ptr()) };
    b
}

/// EVIOCGKEY: the keys that are down, as a bitmap.
pub fn down(f: &File) -> Vec<u8> {
    let mut b = vec![0u8; KEY_MAX / 8 + 1];
    unsafe { libc::ioctl(f.as_raw_fd(), read_ioctl(0x18, b.len()), b.as_mut_ptr()) };
    b
}

/// EVIOCGPROP: the device's INPUT_PROP_* as a bitmap.
pub fn props(f: &File) -> Vec<u8> {
    let mut b = vec![0u8; 4];
    unsafe { libc::ioctl(f.as_raw_fd(), read_ioctl(0x09, b.len()), b.as_mut_ptr()) };
    b
}

/// EVIOCGABS: value, minimum, maximum, fuzz, flat and resolution of an absolute axis.
pub fn abs_info(f: &File, code: u16) -> [i32; 6] {
    let mut a = [0i32; 6];
    unsafe { libc::ioctl(f.as_raw_fd(), read_ioctl(0x40 + u64::from(code), size_of_val(&a)), a.as_mut_ptr()) };
    a
}

fn axis(f: &File, code: u16) -> Axis {
    let [at, min, max, _, _, res] = abs_info(f, code);
    Axis { at, min, max, res }
}

/// What it is to the pointer.
pub fn kind(f: &File) -> Kind {
    let [keys, rel, abs] = [EV_KEY, EV_REL, EV_ABS].map(|ev| bits(f, ev));
    Kind::of(&keys, &rel, &abs, &props(f), |code| axis(f, code))
}

/// A pad's left stick, when it has one.
pub fn stick(f: &File) -> Option<Stick> {
    let abs = bits(f, EV_ABS);
    let [x, y] = [ABS_X, ABS_Y].map(|c| has(&abs, c).then(|| axis(f, c)));
    Stick::of(x?, y?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctls() {
        // As linux/input.h makes them on x86-64 and arm64.
        assert_eq!(read_ioctl(0x02, 8) as u64, 0x8008_4502);
        assert_eq!(read_ioctl(0x18, KEY_MAX / 8 + 1) as u64, 0x8060_4518);
        assert_eq!(read_ioctl(0x20 + u64::from(EV_KEY), 96) as u64, 0x8060_4521);
        assert_eq!(read_ioctl(0x40 + u64::from(ABS_Y), 24) as u64, 0x8018_4541);
    }
}
