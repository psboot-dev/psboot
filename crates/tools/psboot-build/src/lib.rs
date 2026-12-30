//! What psboot-build shares with the builds of platforms.
use psboot_formats::cpio::{self, Entry};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

mod table;
pub use table::table;

pub type Result<T = ()> = std::result::Result<T, String>;
/// Path, mode, bytes.
pub type Files = Vec<(String, u32, Vec<u8>)>;

/// psbootctl's units, for a system that has it elsewhere than in /usr: paths under systemd/system/, st_modes and bytes
/// (a link's target).
pub const PSBOOTCTL_UNITS: &[(&str, u32, &[u8])] = include!(concat!(env!("OUT_DIR"), "/units.rs"));

/// depmod, also where PATH lacks /usr/sbin (a user's shell on Debian).
pub fn depmod() -> Command {
    let found = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("depmod").exists()));
    Command::new(if found { "depmod" } else { "/usr/sbin/depmod" })
}

pub fn run(c: &mut Command) -> Result {
    let s = c.status().map_err(|e| format!("{c:?}: {e}"))?;
    if s.success() { Ok(()) } else { Err(format!("{c:?}: {s}")) }
}

/// A directory of [`scratch`], removed when dropped.
pub struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

/// A new directory under the temporary one, this user's alone: no one else can have made it or guessed its name.
pub fn scratch() -> Result<Scratch> {
    let mut r = [0u8; 8];
    fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut r)).map_err(|e| format!("/dev/urandom: {e}"))?;
    let dir = std::env::temp_dir().join(format!("psboot-build-{:016x}", u64::from_ne_bytes(r)));
    fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(Scratch(dir))
}

/// `list` as a cpio archive, zstd at `level`, at `to`.
pub fn pack(list: &Files, to: &Path, level: u8) -> Result {
    let c = cpio::write(list.iter().map(|(n, m, b)| Entry::new(n, *m, b))).map_err(|e| e.to_string())?;
    let mut z = Command::new("zstd")
        .args(["-q", &format!("-{level}"), "-T0", "-c"])
        .stdin(Stdio::piped())
        .stdout(fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?)
        .spawn()
        .map_err(|e| format!("zstd: {e}"))?;
    let written = z.stdin.take().unwrap().write_all(&c);
    // First: one that failed is why the pipe broke.
    let s = z.wait().map_err(|e| format!("zstd: {e}"))?;
    if !s.success() {
        return Err(format!("zstd: {s}"));
    }
    written.map_err(|e| format!("zstd: {e}"))?;
    println!("{}: {} KiB", to.display(), fs::metadata(to).map_or(0, |m| m.len() / 1024));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn scratch_is_private() {
        let (a, b) = (scratch().unwrap(), scratch().unwrap());
        assert_ne!(a.0, b.0);
        assert_eq!(fs::metadata(&*a).unwrap().permissions().mode() & 0o7777, 0o700);
        let at = a.0.clone();
        drop(a);
        assert!(!at.exists());
    }

    #[test]
    fn a_zstd_that_fails_is_named() {
        let mut n = 1u32;
        let noise = std::iter::repeat_with(|| {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            (n >> 24) as u8
        });
        let e = pack(&vec![("x".into(), 0o100644, noise.take(16 << 20).collect())], Path::new("/dev/full"), 1);
        assert!(e.unwrap_err().starts_with("zstd: exit status"));
    }
}
