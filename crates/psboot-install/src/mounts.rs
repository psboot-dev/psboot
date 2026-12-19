//! /proc/mounts.
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

const MOUNTS: &str = "/proc/mounts";

/// A mount point as /proc/mounts writes it: space, tab, newline and backslash in octal, as `\040`.
fn decode(field: &str) -> PathBuf {
    let (b, mut out) = (field.as_bytes(), Vec::with_capacity(field.len()));
    let mut i = 0;
    while i < b.len() {
        let octal = b.get(i + 1..i + 4).filter(|o| b[i] == b'\\' && o.iter().all(|c| (b'0'..=b'7').contains(c)));
        match octal {
            Some(o) => {
                out.push(o.iter().fold(0u8, |n, c| n.wrapping_mul(8) + (c - b'0')));
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

pub fn parse(text: &str) -> Vec<PathBuf> {
    text.lines().filter_map(|l| l.split(' ').nth(1)).map(decode).collect()
}

fn read() -> Result<String, String> {
    fs::read_to_string(MOUNTS).map_err(|e| format!("{MOUNTS}: {e}"))
}

/// Every mount point, in mount order.
pub fn mount_points() -> Vec<PathBuf> {
    parse(&read().unwrap_or_default())
}

/// [`mount_points`], refused when the table cannot be read.
pub(crate) fn mount_points_read() -> Result<Vec<PathBuf>, String> {
    read().map(|t| parse(&t))
}

/// Mounted file systems: (device, mount point, type).
pub(crate) fn table() -> Vec<(String, PathBuf, String)> {
    let text = read().unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.split(' ').collect();
            Some((w.first()?.to_string(), decode(w.get(1)?), w.get(2)?.to_string()))
        })
        .collect()
}

/// The lines of `text` whose source is the block device `dev`, a bind mount of it too.
fn lines_of<'a>(text: &'a str, dev: &str) -> impl Iterator<Item = &'a str> {
    let canon = |p: PathBuf| fs::canonicalize(&p).unwrap_or(p);
    let want = canon(PathBuf::from(dev));
    text.lines().filter(move |l| l.split(' ').next().is_some_and(|d| d.starts_with('/') && canon(decode(d)) == want))
}

/// Where the block device `dev` is mounted (a bind mount of it too), in mount order.
pub fn of(dev: &str) -> Vec<PathBuf> {
    lines_of(&read().unwrap_or_default(), dev).flat_map(parse).collect()
}

/// Where `dev` is mounted writable, first.
pub(crate) fn writable(dev: &str) -> Option<PathBuf> {
    writable_in(&read().unwrap_or_default(), dev)
}

fn writable_in(text: &str, dev: &str) -> Option<PathBuf> {
    let rw = |l: &&str| l.split(' ').nth(3).is_some_and(|o| o.split(',').any(|o| o == "rw"));
    lines_of(text, dev).find(rw).and_then(|l| parse(l).into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes() {
        let m = "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /run/media/a\\040b\\134c vfat rw 0 0\n";
        assert_eq!(parse(m), [PathBuf::from("/"), PathBuf::from("/run/media/a b\\c")]);
    }

    #[test]
    fn mounted_writable() {
        let m = "/dev/nosuch1 /a ext4 ro,relatime 0 0\n/dev/nosuch2 /b ext4 rw 0 0\n\
                 /dev/nosuch1 /c\\040d ext4 rw,noatime 0 0\n";
        assert_eq!(writable_in(m, "/dev/nosuch1"), Some(PathBuf::from("/c d")));
        assert_eq!(writable_in(m, "/dev/nosuch3"), None);
        assert_eq!(writable_in("/dev/nosuch1 /a ext4 ro 0 0\n", "/dev/nosuch1"), None);
    }
}
