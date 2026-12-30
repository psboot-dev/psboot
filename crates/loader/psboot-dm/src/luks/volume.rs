//! A LUKS volume on its device, and opening it.
use super::keys::{self, Key};
use super::{Secret, crypt};
use crate::dm;
use psboot_blk::root::{Disks, Sysfs};
use psboot_luks::{Disk, Error, Header, Segment, Try, salt};
use std::fs::File;
use std::io;
use std::ops::Deref;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

pub struct Volume {
    pub dev: PathBuf,
    header: Header,
}

impl Deref for Volume {
    type Target = Header;
    fn deref(&self) -> &Header {
        &self.header
    }
}

struct Dev(File);

impl Disk for Dev {
    fn read_at(&self, at: u64, buf: &mut [u8]) -> psboot_luks::Result<()> {
        self.0.read_exact_at(buf, at).map_err(|e| Error::Other(e.to_string()))
    }
}

impl Volume {
    pub fn read(dev: &Path) -> Option<Volume> {
        let header = Header::read(&Dev(File::open(dev).ok()?))?;
        Some(Volume { dev: dev.into(), header })
    }

    pub fn is_open(&self) -> bool {
        psboot_rt::mapped(&self.name()).is_some()
    }

    /// The dm-crypt target that `s` is.
    fn target(&self, s: &Segment) -> dm::Target {
        let opts = if s.sector != 512 { format!(" 1 sector_size:{}", s.sector) } else { String::new() };
        let params = crypt(&s.cipher, &s.key, s.tweak, &self.dev, s.offset, &opts);
        dm::Target { start: 0, len: s.len, kind: "crypt", params }
    }

    /// Opens it read-only; false for a wrong passphrase. `stop` is asked between keyslots: true ends it
    /// (Interrupted).
    pub fn open(&self, pass: &[u8], stop: &dyn Fn() -> bool) -> io::Result<bool> {
        // Another with an open one's UUID (a copy, a fake) would pass for it, and its passphrase go to that disk.
        if self.is_open() {
            return Err(io::Error::other(format!("a volume with the UUID {} is open already", self.uuid)));
        }
        // A header asking for all that is free would have the kernel kill psboot.
        let how = Try { memory: psboot_rt::room(), stop };
        let opened = self.unlock(&Dev(File::open(&self.dev)?), pass, dm::sectors(&self.dev)?, &how);
        let Some(s) = opened.map_err(|e| match e {
            Error::Stopped => io::Error::new(io::ErrorKind::Interrupted, e.to_string()),
            e => io::Error::other(e.to_string()),
        })?
        else {
            return Ok(false);
        };
        let mut t = self.target(&s);
        let made = dm::create(&self.name(), std::slice::from_ref(&t));
        // Its key in hex.
        psboot_rt::wipe_text(std::mem::take(&mut t.params));
        let dev = made?;
        psboot_rt::log!("{} is open as {}", self.dev.display(), dev.display());
        let mapped = dev.file_name().unwrap_or_default().to_string_lossy().into_owned();
        keys::keep(Key {
            name: self.name(),
            uuid: self.uuid.clone(),
            mapped,
            pass: Secret::new(pass.to_vec()),
            salt: salt(&s.key),
        });
        Ok(true)
    }
}

/// Whether the TPM opens one of the machine's volumes by what `changes`, as [`Volume::tpm_token`] has it.
pub fn by_tpm(changes: &dyn Fn(u32) -> bool) -> bool {
    Sysfs.devices().iter().filter_map(|d| Volume::read(d)).any(|v| v.tpm_token(changes))
}

/// Every LUKS volume not open yet.
pub fn locked() -> Vec<Volume> {
    let all: Vec<Volume> = Sysfs.devices().iter().filter_map(|d| Volume::read(d)).filter(|v| !v.is_open()).collect();
    // Two with one UUID: one has a copy of the other's header, and its passphrase would open either.
    let twice: Vec<String> =
        all.iter().filter(|v| all.iter().filter(|o| o.uuid == v.uuid).count() > 1).map(|v| v.uuid.clone()).collect();
    all.into_iter().filter(|v| !twice.contains(&v.uuid)).collect()
}
