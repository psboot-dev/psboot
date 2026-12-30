//! What an entry's initrd gets, so that systemd-cryptsetup does not ask for a passphrase again.
use super::{Secret, word};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use psboot_formats::cpio::{self, Entry};
use sha2::{Digest, Sha256};

/// The name the kernel arguments `args` give the volume `uuid` by [rd.]luks.name=<uuid>=<name>, the last such; else
/// `name`, which rd.luks.uuid= gives it.
pub fn named<'a>(args: impl IntoIterator<Item = &'a str>, uuid: &str, name: &'a str) -> &'a str {
    let given = args.into_iter().filter_map(|a| {
        let v = a.strip_prefix("rd.").unwrap_or(a).strip_prefix("luks.name=")?;
        v.strip_prefix("UUID=").unwrap_or(v).split_once('=')
    });
    let ours = given.filter(|(u, n)| u.strip_prefix("luks-").unwrap_or(u).eq_ignore_ascii_case(uuid) && word(n));
    ours.last().map_or(name, |(_, n)| n)
}

/// What goes with a passphrase in [`archive`], of the volume's `key`: PCR 9 is of the initrd, and everybody may read it.
/// With nothing in there that they do not know, a passphrase could be guessed by it, without the volume's own KDF.
pub fn salt(key: &[u8]) -> Secret {
    Secret::new(Sha256::new().chain_update(b"psboot initrd").chain_update(key).finalize().to_vec())
}

/// The archive with the passphrase of each volume in `keys`, by its name, as /etc/cryptsetup-keys.d/<name>.key, where
/// systemd-cryptsetup looks before it asks, and its [`salt`].
pub fn archive(keys: &[(&str, &Secret, &Secret)]) -> Option<Secret> {
    let file = |name: &str, end| format!("etc/cryptsetup-keys.d/{name}.{end}");
    let names: Vec<[String; 2]> = keys.iter().map(|(n, ..)| [file(n, "salt"), file(n, "key")]).collect();
    let dirs = [Entry::new("etc", cpio::DIR | 0o755, &[]), Entry::new("etc/cryptsetup-keys.d", cpio::DIR | 0o700, &[])];
    let files = names.iter().zip(keys).flat_map(|([s, k], (_, pass, salt))| {
        [Entry::new(s, cpio::FILE | 0o400, salt), Entry::new(k, cpio::FILE | 0o400, pass)]
    });
    cpio::write(dirs.into_iter().chain(files)).ok().map(Secret::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_by_the_kernel_arguments() {
        let (uuid, name) = ("1b4e28ba-2fa1-11d2-883f-0016d3cca427", "luks-1b4e28ba-2fa1-11d2-883f-0016d3cca427");
        assert_eq!(named(["quiet", "rd.luks.uuid=1b4e28ba"], uuid, name), name);
        let a = ["rd.luks.name=1B4E28BA-2FA1-11D2-883F-0016D3CCA427=cryptroot", "root=/dev/mapper/cryptroot"];
        assert_eq!(named(a, uuid, name), "cryptroot");
        let a = [
            "rd.luks.name=luks-1b4e28ba-2fa1-11d2-883f-0016d3cca427=a",
            "rd.luks.name=UUID=1b4e28ba-2fa1-11d2-883f-0016d3cca427=b",
        ];
        assert_eq!(named(a, uuid, name), "b");
        assert_eq!(named(["luks.name=1b4e28ba-2fa1-11d2-883f-0016d3cca427=c"], uuid, name), "c");
        // Another volume's, and a name that would leave the directory.
        let a = [
            "rd.luks.name=00000000-2fa1-11d2-883f-0016d3cca427=other",
            "rd.luks.name=1b4e28ba-2fa1-11d2-883f-0016d3cca427=../x",
        ];
        assert_eq!(named(a, uuid, name), name);
    }

    #[test]
    fn a_passphrase_and_its_salt() {
        let (pass, salt) = (Secret::new(b"pass".to_vec()), salt(&[7; 64]));
        let a = archive(&[("root", &pass, &salt)]).unwrap();
        let all = cpio::read(&a).unwrap();
        let of = |n: &str| all.iter().find(|e| e.name == n).map(|e| e.data.to_vec());
        assert_eq!(of("etc/cryptsetup-keys.d/root.key").unwrap(), b"pass");
        assert_eq!(of("etc/cryptsetup-keys.d/root.salt").unwrap(), salt[..]);
    }
}
