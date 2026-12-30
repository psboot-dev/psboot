//! LUKS1 and LUKS2 volumes ([`psboot_luks`]) opened read-only with a passphrase, as `cryptsetup open --readonly` would;
//! the passphrases go on to the entry's initrd so that systemd-cryptsetup does not ask again.
use psboot_luks::NAME;
use std::path::Path;

mod keys;
mod volume;

pub use keys::{KEYED, forget, kept, with_keys};
pub use psboot_luks::Secret;
pub use volume::{Volume, by_tpm, locked};

/// A dm-crypt table: `cipher`, the key in hex, the IV tweak, `dev`, the sector the data starts at and `opts`. Made in
/// one buffer as big as it needs to be, so that no other copy of the key is left behind.
fn crypt(cipher: &str, key: &[u8], tweak: u64, dev: &Path, off: u64, opts: &str) -> String {
    use std::fmt::Write;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let dev = dev.display().to_string();
    // Two numbers of at most 20 digits and the spaces between.
    let mut s = String::with_capacity(cipher.len() + 2 * key.len() + dev.len() + opts.len() + 48);
    s.push_str(cipher);
    s.push(' ');
    for x in key {
        s.push(HEX[(x >> 4) as usize] as char);
        s.push(HEX[(x & 15) as usize] as char);
    }
    let _ = write!(s, " {tweak} {dev} {off}{opts}");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::process::Command;

    /// The longest table, in the buffer reserved for it.
    #[test]
    fn crypt_table() {
        let (key, dev) = ([0xa5; 64], Path::new("/dev/disk/by-id/nvme-a-very-long-name-part2"));
        let opts = " 1 sector_size:4096";
        let t = crypt("aes-xts-plain64", &key, u64::MAX, dev, u64::MAX, opts);
        assert_eq!(t, format!("aes-xts-plain64 {} {} {} {}{opts}", "a5".repeat(64), u64::MAX, dev.display(), u64::MAX));
        assert!(t.capacity() < t.len() + 48, "{}", t.capacity());
    }

    /// A volume psboot opened closes before a kexec: what is mounted from it first, its passphrase forgotten; what
    /// is still held stays, said.
    #[test]
    #[ignore = "needs root, losetup, cryptsetup and mkfs.ext4"]
    fn volumes_close_and_passphrases_go() {
        if let Err(e) = fs::OpenOptions::new().read(true).write(true).open("/dev/mapper/control") {
            eprintln!("not tried: no device mapper ({e})");
            return;
        }
        let sh = |c: &str| {
            let o = Command::new("sh").arg("-c").arg(c).output().unwrap();
            assert!(o.status.success(), "{c}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        let dir = std::env::temp_dir().join(format!("psboot-luks-close-{}", std::process::id()));
        fs::create_dir_all(dir.join("mnt")).unwrap();
        let img = dir.join("img");
        File::create(&img).unwrap().set_len(32 << 20).unwrap();
        let dev = sh(&format!("losetup -f --show {}", img.display()));
        let rw = format!("psboot-close-{}", std::process::id());
        let key = "printf 'psboot test' | cryptsetup -q --key-file -";
        sh(&format!("{key} luksFormat --type luks2 --pbkdf pbkdf2 --iter-time 100 {dev} && {key} open {dev} {rw}"));
        sh(&format!("mkfs.ext4 -q /dev/mapper/{rw} && cryptsetup close {rw}"));
        let v = Volume::read(Path::new(&dev)).unwrap();
        let mnt = dir.join("mnt");
        for held in [false, true] {
            assert!(v.open(b"psboot test", &|| false).unwrap() && kept());
            let node = psboot_rt::mapped(&v.name()).unwrap();
            sh(&format!("mount -o ro {} {}", node.display(), mnt.display()));
            let file = held.then(|| File::open(mnt.join("lost+found")).unwrap());
            // A psboot started again has no passphrase, but the volume is still open.
            super::keys::KEYS.lock().unwrap().clear();
            assert!(kept());
            let failed = crate::dm::remove_made();
            assert_eq!(failed.len(), held as usize * 2, "{failed:?}");
            assert_eq!(psboot_rt::mapped(&v.name()).is_none(), !held);
            if held {
                assert!(sh(&format!("dmsetup table {}", v.name())).ends_with(" error"), "its key is gone");
            }
            forget().unwrap();
            assert!(kept() == held && !Path::new(KEYED).exists());
            drop(file);
            if held {
                sh(&format!("umount {} && dmsetup remove {}", mnt.display(), v.name()));
            }
        }
        sh(&format!("losetup -d {dev}"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
