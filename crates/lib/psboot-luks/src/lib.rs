//! LUKS1 and LUKS2 volumes: their headers, and what a passphrase makes of one, for psboot's Linux, whose device mapper
//! reads them then, and psboot-stub, which does it by [`Xts`].
#![no_std]
extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::format;
use alloc::string::String;
use core::fmt;
use core::ops::RangeInclusive;

mod crypto;
mod header;
mod keys;
mod keyslots;

pub use crypto::{Secret, Xts};
pub use header::{Header, unique};
pub use keys::{archive, named, salt};

/// What a volume is read from.
pub trait Disk {
    /// Fills `buf` from the byte `at`.
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()>;
}

#[derive(Debug, PartialEq)]
pub enum Error {
    /// [`Try::stop`] said so.
    Stopped,
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Stopped => "stopped",
            Error::Other(why) => why,
        })
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// How a passphrase is tried.
pub struct Try<'a> {
    /// The most bytes of memory Argon2 may have.
    pub memory: u64,
    /// Asked between keyslots: true ends it.
    pub stop: &'a dyn Fn() -> bool,
}

/// What a passphrase opened: the encrypted data on the volume's device, in sectors of 512 bytes.
pub struct Segment {
    pub cipher: String,
    pub key: Secret,
    /// What the first sector's number is.
    pub tweak: u64,
    /// Where it starts.
    pub offset: u64,
    pub len: u64,
    /// The bytes that are encrypted together.
    pub sector: u64,
}

impl Segment {
    /// What decrypts it, by the bytes from its start.
    pub fn xts(&self) -> Result<Xts> {
        match &self.cipher[..] {
            "aes-xts-plain64" => Xts::new(&self.key, self.sector as usize, self.tweak),
            c => Err(Error::Other(format!("cipher {c} is not supported"))),
        }
    }
}

/// What an open volume's name starts with, its UUID after it.
pub const NAME: &str = "luks-";
pub const MAGIC: &[u8] = b"LUKS\xba\xbe";
/// A LUKS2 secondary header's, and where cryptsetup looks for one when the first header gives no size.
const MAGIC2: &[u8] = b"SKUL\xba\xbe";
const SECONDARY_AT: [u64; 9] = [0x4000, 0x8000, 0x10000, 0x20000, 0x40000, 0x80000, 0x100000, 0x200000, 0x400000];
/// A LUKS2 header's checksum.
const CSUM: core::ops::Range<usize> = 448..512;
/// What LUKS splits a key into; with none, the key would be the same whatever the passphrase.
const STRIPES: u64 = 4000;
/// What a real volume keeps to: a key's bytes, PBKDF2's rounds (more than cryptsetup's benchmark writes), Argon2's
/// memory (KiB) and memory × passes.
const KEY: RangeInclusive<u64> = 16..=64;
const ROUNDS: u64 = 1 << 26;
const MEMORY: u64 = 4 << 20;
const WORK: u64 = 1 << 26;
/// The most of a LUKS2 header's JSON area read.
const JSON_MAX: usize = 4 << 20;

fn bad(what: &str) -> Error {
    Error::Other(format!("LUKS header: {what}"))
}

fn within(v: u64, r: RangeInclusive<u64>, what: &str) -> Result<u64> {
    if r.contains(&v) { Ok(v) } else { Err(bad(what)) }
}

/// A UUID, a cipher or a name: nothing that adds words to a device mapper table or leaves a directory.
fn word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || b":_-()".contains(&c))
}

#[cfg(test)]
mod tests {
    use super::crypto::{Hash, material};
    use super::header::{be, luks2};
    use super::keyslots::unlock2;
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;
    use base64ct::{Base64, Encoding};
    use psboot_json::Json;
    use std::fs::{self, File};
    use std::process::{Command, Stdio};
    use std::string::ToString;

    impl Disk for Vec<u8> {
        fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
            let from = usize::try_from(at).ok().and_then(|at| self.get(at..)?.get(..buf.len()));
            buf.copy_from_slice(from.ok_or_else(|| bad("too short"))?);
            Ok(())
        }
    }

    const TRY: Try = Try { memory: 1 << 30, stop: &|| false };

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// What OpenSSL makes of zeros.
    #[test]
    fn decrypted() {
        for (key, size, want) in [
            (32, 512, "9b1e26cf7dedfb3870614dc589335446"),
            (64, 512, "b12c8efea065b9fae94a3ab2ba23b415"),
            (64, 4096, "823b7b462500f2537ffe24466182bae7"),
        ] {
            let key: Vec<u8> = (0..key).collect();
            let xts = crypto::Xts::new(&key, size, (1 << 33) + 7).unwrap();
            let mut data = vec![0; 3 * size];
            // In two parts.
            let (a, b) = data.split_at_mut(size);
            xts.decrypt(4096, a);
            xts.decrypt(4096 + size as u64, b);
            assert_eq!(hex(&Hash::Sha256.digest(&[&data]))[..32], *want, "{size}");
        }
        assert!(crypto::Xts::new(&[0; 48], 512, 0).is_err());
    }

    /// Headers made to open with any passphrase, or to ask for more than there is.
    #[test]
    fn fakes() {
        let mut h = vec![0u8; 1 << 20];
        let put = |h: &mut [u8], at: usize, b: &[u8]| h[at..at + b.len()].copy_from_slice(b);
        put(&mut h, 0, b"LUKS\xba\xbe\0\x01aes");
        put(&mut h, 40, b"xts-plain64");
        put(&mut h, 72, b"sha256");
        put(&mut h, 104, &[0, 0, 0, 8, 0, 0, 0, 64]);
        // The digest of a key of zeros, which is what no stripes make.
        let mut d = [0u8; 20];
        Hash::Sha256.pbkdf2(&[0; 64], &[0; 32], 1, &mut d);
        put(&mut h, 112, &d);
        put(&mut h, 164, &[0, 0, 0, 1, b'a', b'-', b'1']);
        put(&mut h, 208, &[0, 0xac, 0x71, 0xf3, 0, 0, 0, 1]);
        put(&mut h, 208 + 40, &[0, 0, 0, 1, 0, 0, 0, 0]);
        let unlock1 = |h: &Vec<u8>| Header::read(h).unwrap().unlock(h, b"any", 2048, &TRY);
        assert!(unlock1(&h).is_err(), "no stripes");
        put(&mut h, 208 + 44, &4000u32.to_be_bytes());
        assert!(unlock1(&h).unwrap().is_none());
        for (at, bad) in [(108, [0xff; 4]), (108, [0; 4]), (104, [0xff; 4]), (208 + 4, [0xff; 4]), (40, *b"a b\0")] {
            let mut h = h.clone();
            put(&mut h, at, &bad);
            assert!(unlock1(&h).is_err(), "{at}");
        }
        put(&mut h, 168, b"../x");
        assert!(Header::read(&h).is_none());

        let key = Base64::encode_string(&[0; 32]);
        let header = HEADER.replace("SALT", &key).replace("DIGEST", &key);
        let unlock2 = |at: &str, v: &str| {
            let mut j = Json::parse(&header).unwrap();
            set(&mut j, at, Some(v));
            unlock2(&j, &h, b"any", 2048, &TRY)
        };
        assert!(unlock2("keyslots/0/type", r#""luks2""#).unwrap().is_none());
        let argon = |memory: u64, time: u64| {
            format!(r#"{{"type": "argon2id", "salt": "{key}", "memory": {memory}, "time": {time}, "cpus": 1}}"#)
        };
        for (at, bad) in [
            ("keyslots/0/af/stripes", "0"),
            ("digests/0/digest", r#""""#),
            ("keyslots/0/key_size", "0"),
            ("keyslots/0/area/key_size", "65"),
            ("keyslots/0/area/key_size", "18446744073709551615"),
            ("keyslots/0/kdf/iterations", "67108865"),
            ("digests/0/iterations", "67108865"),
            ("keyslots/0/kdf/iterations", "18446744073709551615"),
            ("keyslots/0/kdf", &argon(1 << 40, 1)),
            ("keyslots/0/kdf", &argon(64, 1 << 40)),
            ("keyslots/0/kdf", &argon(1 << 20, 65)),
        ] {
            assert!(unlock2(at, bad).is_err(), "{at}");
        }
    }

    /// A LUKS2 header's JSON with one keyslot, less its salt and digest.
    const HEADER: &str = r#"{
        "keyslots": {"0": {"type": "luks2", "key_size": 64, "af": {"hash": "sha256", "stripes": 4000},
            "area": {"encryption": "aes-xts-plain64", "key_size": 64, "offset": "32768"},
            "kdf": {"type": "pbkdf2", "hash": "sha256", "iterations": 1, "salt": "SALT"}}},
        "digests": {"0": {"keyslots": ["0"], "segments": ["0"], "hash": "sha256", "iterations": 1, "salt": "SALT",
            "digest": "DIGEST"}},
        "segments": {"0": {"offset": "0", "type": "crypt", "size": "dynamic", "encryption": "aes-xts-plain64"}}
    }"#;

    /// `j` with `v` at `path`, its keys with a / between; None takes what is there out.
    fn set(j: &mut Json, path: &str, v: Option<&str>) {
        let mut keys: Vec<&str> = path.split('/').collect();
        let last = keys.pop().unwrap();
        let mut at = j;
        for k in keys {
            let Json::Obj(m) = at else { panic!("{path}") };
            at = m.get_mut(k).expect(path);
        }
        let Json::Obj(m) = at else { panic!("{path}") };
        match v {
            Some(v) => m.insert(last.into(), Json::parse(v).expect(v)),
            None => m.remove(last),
        };
    }

    /// A LUKS2 header of 512 KiB at `at` in `h`, its checksum as cryptsetup makes it.
    fn put_luks2(h: &mut [u8], at: usize, magic: &[u8], seqid: u64, json: &str) {
        let (h, size) = (&mut h[at..], 1usize << 19);
        h[..6].copy_from_slice(magic);
        h[6..8].copy_from_slice(&2u16.to_be_bytes());
        h[8..16].copy_from_slice(&(size as u64).to_be_bytes());
        h[16..24].copy_from_slice(&seqid.to_be_bytes());
        h[72..78].copy_from_slice(b"sha256");
        h[168..171].copy_from_slice(b"a-1");
        h[256..264].copy_from_slice(&(at as u64).to_be_bytes());
        h[4096..4096 + json.len()].copy_from_slice(json.as_bytes());
        let sum = Hash::Sha256.digest(&[&h[..size]]);
        h[CSUM][..sum.len()].copy_from_slice(&sum);
    }

    /// As cryptsetup: a header whose checksum does not match is not used, the other is; of two, the later.
    #[test]
    fn primary_and_secondary_headers() {
        let two = |first: u64, second: u64, json2: &str, spoil: &dyn Fn(&mut Vec<u8>)| {
            let mut h = vec![0u8; 1 << 20];
            put_luks2(&mut h, 0, MAGIC, first, "{}");
            put_luks2(&mut h, 1 << 19, MAGIC2, second, json2);
            spoil(&mut h);
            luks2(&h).map(|(h, _)| (be(&h, 256, 8), be(&h, 16, 8)))
        };
        let none = &|_: &mut Vec<u8>| {};
        assert_eq!(two(1, 1, "{}", none), Some((0, 1)));
        assert_eq!(two(1, 2, "{}", none), Some((1 << 19, 2)));
        assert_eq!(two(2, 1, "{}", none), Some((0, 2)));
        assert_eq!(two(1, 2, "{", none), Some((0, 1)), "the later one's JSON does not parse");
        assert_eq!(two(2, 1, "{}", &|h| h[4096] = b' '), Some((1 << 19, 1)), "the first one's JSON changed");
        assert_eq!(two(2, 1, "{}", &|h| h[8] = 0xff), Some((1 << 19, 1)), "the first one's size changed");
        assert_eq!(two(1, 2, "{}", &|h| h[(1 << 19) + 16] = 9), Some((0, 1)), "the second one's seqid changed");
        assert_eq!(two(1, 1, "{}", &|h| h[256] = 1), Some((1 << 19, 1)), "the first one is elsewhere");
        assert_eq!(
            two(1, 1, "{}", &|h| [CSUM.start, (1 << 19) + CSUM.start].into_iter().for_each(|i| h[i] ^= 1)),
            None
        );
    }

    #[test]
    fn a_volume_the_tpm_opens() {
        let tpm = |json: &str| {
            let mut h = vec![0u8; 1 << 20];
            put_luks2(&mut h, 0, MAGIC, 1, json);
            Header::read(&h).unwrap().tpm_token(&|pcr| pcr == 4)
        };
        assert!(tpm(
            r#"{"tokens": {"0": {"type": "systemd-recovery"}, "3": {"type": "systemd-tpm2", "keyslots": ["1"]}}}"#
        ));
        let bound = |more: &str| tpm(&format!(r#"{{"tokens": {{"0": {{"type": "systemd-tpm2"{more}}}}}}}"#));
        assert!(bound(r#", "tpm2-pcrs": [4, 7]"#) && bound(r#", "tpm2-pcrs": ["4"]"#));
        assert!(!bound(r#", "tpm2-pcrs": []"#) && !bound(r#", "tpm2-pcrs": [7], "tpm2-pin": true"#));
        assert!(bound(r#", "tpm2-pcrs": [7], "tpm2_pubkey_pcrs": [11]"#));
        assert!(bound(r#", "tpm2-pcrs": [], "tpm2_pcrlock": true"#));
        for json in ["{}", r#"{"tokens": {}}"#, r#"{"tokens": {"0": {"type": "systemd-fido2"}, "1": 1}}"#] {
            assert!(!tpm(json), "{json}");
        }
    }

    /// JSON that cryptsetup would not write: a field missing or of another type, a number that is no u64, keys
    /// that are no numbers, more nesting than there is stack for. An error or no keyslot, and nothing guessed.
    #[test]
    fn json() {
        let read = |json: &str| {
            let mut h = vec![0u8; 1 << 20];
            put_luks2(&mut h, 0, MAGIC, 1, json);
            Header::read(&h)
        };
        let nest = |open: &str, close: &str, n: usize| format!("{}1{}", open.repeat(n), close.repeat(n));
        assert!(read(&nest("[", "]", 64)).is_some());
        for bad in [
            &nest("[", "]", 65),
            &nest("[", "]", 100_000),
            &nest("{\"a\":", "}", 100_000),
            "",
            "{",
            "{} x",
            "\"\\ud800\"",
        ] {
            assert!(read(bad).is_none(), "{:.20}", bad);
        }

        // What "any" makes of a keyslot of zeros is the volume key.
        let salt = Base64::encode_string(&[0; 32]);
        let f = vec![0u8; 1 << 20];
        let (mut k, mut d) = ([0u8; 64], [0u8; 32]);
        Hash::Sha256.pbkdf2(b"any", &[0; 32], 1, &mut k);
        let mk = material(&f, 32768, &k, "aes-xts-plain64", 64, 4000, Hash::Sha256).unwrap();
        Hash::Sha256.pbkdf2(&mk, &[0; 32], 1, &mut d);
        let header = HEADER.replace("SALT", &salt).replace("DIGEST", &Base64::encode_string(&d));
        for n in ["1e999", "-1e999", "1e-999"] {
            assert!(read(&header.replace("4000", n)).is_none(), "{n}");
        }
        let v = read(&header).unwrap();
        let unlock = |j: &Json| unlock2(j, &f, b"any", 2048, &TRY);
        let of = |s: &Segment| {
            assert_eq!((&s.cipher[..], &s.key[..]), ("aes-xts-plain64", &mk[..]));
            (s.len, s.tweak, s.offset, s.sector)
        };
        assert_eq!(of(&v.unlock(&f, b"any", 2048, &TRY).unwrap().unwrap()), (2048, 0, 0, 512));
        assert!(v.unlock(&f, b"other", 2048, &TRY).unwrap().is_none());
        let with = |at: &str, v: Option<&str>| {
            let mut j = Json::parse(&header).unwrap();
            set(&mut j, at, v);
            unlock(&j)
        };

        for (at, bad) in [
            ("keyslots", &[None, Some("[]"), Some("1")][..]),
            ("keyslots/0/area", &[None, Some(r#""x""#)]),
            ("keyslots/0/area/key_size", &[None, Some("true"), Some("null"), Some("-1"), Some("1.5"), Some("[64]")]),
            ("keyslots/0/area/key_size", &[Some("1e3"), Some(r#""x""#)]),
            ("keyslots/0/key_size", &[None, Some(r#""""#), Some("15"), Some("6.4e9"), Some("{}")]),
            ("keyslots/0/kdf", &[None, Some("[]")]),
            ("keyslots/0/kdf/type", &[None, Some("1"), Some(r#""scrypt""#)]),
            ("keyslots/0/kdf/hash", &[None, Some("256"), Some(r#""md5""#)]),
            ("keyslots/0/kdf/iterations", &[None, Some("0"), Some("-1"), Some("0.5"), Some("null"), Some(r#""x""#)]),
            ("keyslots/0/kdf/iterations", &[Some("1e300"), Some("4294967297")]),
            ("keyslots/0/kdf/salt", &[Some(r#""*""#)]),
            ("keyslots/0/af", &[None, Some("4000")]),
            ("keyslots/0/af/stripes", &[None, Some("3999"), Some("4000.5"), Some("true"), Some(r#""x""#)]),
            ("keyslots/0/af/hash", &[None, Some("1")]),
            ("keyslots/0/area/offset", &[None, Some("true"), Some("-32768"), Some("32768.5"), Some(r#""x""#)]),
            ("keyslots/0/area/offset", &[Some("9007199254740993"), Some("1e300"), Some(r#""18446744073709551616""#)]),
            ("keyslots/0/area/encryption", &[None, Some("1"), Some(r#""aes-cbc-essiv:sha256""#)]),
            ("digests/0/digest", &[None, Some("1"), Some(r#""""#), Some(r#""*""#)]),
            ("digests/0/iterations", &[None, Some("0"), Some("1.5"), Some(r#""x""#)]),
            ("digests/0/hash", &[None, Some("1")]),
            ("digests/0/salt", &[Some(r#""*""#)]),
            ("digests/0/segments", &[None, Some("[0]"), Some(r#""0""#), Some(r#"["1"]"#)]),
            ("segments", &[None, Some("[]")]),
            ("segments/0", &[Some("null"), Some(r#""x""#)]),
            ("segments/0/offset", &[None, Some("true"), Some("-512"), Some("512.5"), Some(r#""x""#)]),
            ("segments/0/offset", &[Some("9007199254740993"), Some("1e300"), Some(r#""2097152""#)]),
            ("segments/0/size", &[None, Some("true"), Some("512.5"), Some("1e300"), Some(r#""x""#)]),
            ("segments/0/sector_size", &[Some("0"), Some("513"), Some("8192"), Some("-512"), Some("512.5")]),
            ("segments/0/sector_size", &[Some("true"), Some("null"), Some("1e300"), Some(r#""x""#)]),
            ("segments/0/iv_tweak", &[Some("true"), Some("null"), Some("-1"), Some("1.5"), Some(r#""x""#)]),
            ("segments/0/iv_tweak", &[Some("9007199254740993"), Some("1e300")]),
            ("segments/0/encryption", &[None, Some("1"), Some(r#""""#), Some(r#""aes-xts-plain64 0 /dev/sda 0""#)]),
            ("segments/0/type", &[None, Some(r#""linear""#), Some("1")]),
            ("segments/0/integrity", &[Some(r#"{"type": "hmac(sha256)"}"#)]),
            ("digests/0/segments", &[Some(r#"["0", "1"]"#)]),
            ("config", &[Some(r#"{"requirements": {"mandatory": ["online-reencrypt-v2"]}}"#)]),
        ] {
            for &bad in bad {
                assert!(with(at, bad).is_err(), "{at} {bad:?}");
            }
        }

        for (at, bad) in [
            ("keyslots", &[Some("{}")][..]),
            ("keyslots/0", &[Some("1"), Some("{}")]),
            ("keyslots/0/type", &[None, Some("1"), Some(r#""reencrypt""#)]),
            ("keyslots/0/priority", &[Some("0")]),
            ("keyslots/0/kdf/salt", &[None, Some("1")]),
            ("digests", &[None, Some("[]"), Some("{}")]),
            ("digests/0", &[Some("1")]),
            ("digests/0/keyslots", &[None, Some("[]"), Some("[0]"), Some(r#""0""#), Some(r#"["1"]"#)]),
            ("digests/0/salt", &[None, Some("1")]),
            ("digests/0/segments", &[Some("[]")]),
            ("digests/0/digest", &[Some(&format!("\"{salt}\""))]),
        ] {
            for &bad in bad {
                assert!(with(at, bad).unwrap().is_none(), "{at} {bad:?}");
            }
        }

        let e = with("config", Some(r#"{"requirements": {"mandatory": ["online-reencrypt-v2", "x"]}}"#));
        assert_eq!(
            e.err().unwrap().to_string(),
            "LUKS header: it requires online-reencrypt-v2, x, which psboot does not open"
        );
        for (at, good, len, tweak, offset, sector) in [
            ("config", r#"{"json_size": "12288", "requirements": {"mandatory": []}}"#, 2048, 0, 0, 512),
            ("segments/0/integrity", "null", 2048, 0, 0, 512),
            ("keyslots/0/priority", "2", 2048, 0, 0, 512),
            ("keyslots/0/area/key_size", r#""64""#, 2048, 0, 0, 512),
            ("keyslots/0/area/offset", "32768", 2048, 0, 0, 512),
            ("segments/0/offset", r#""4096""#, 2040, 0, 8, 512),
            ("segments/0/offset", "1048576", 0, 0, 2048, 512),
            ("segments/0/size", r#""4096""#, 8, 0, 0, 512),
            ("segments/0/size", "9007199254740991", (1 << 44) - 1, 0, 0, 512),
            ("segments/0/size", r#""18446744073709551615""#, u64::MAX / 512, 0, 0, 512),
            ("segments/0/sector_size", "512", 2048, 0, 0, 512),
            ("segments/0/sector_size", "4096", 2048, 0, 0, 4096),
            ("segments/0/iv_tweak", r#""18446744073709551615""#, 2048, u64::MAX, 0, 512),
            ("segments/0/iv_tweak", "7", 2048, 7, 0, 512),
        ] {
            let t = with(at, Some(good)).unwrap().expect(at);
            assert_eq!(of(&t), (len, tweak, offset, sector), "{at} {good}");
        }

        // A keyslot whose Argon2 asks for more memory than there is does not keep the next from opening.
        let heavy = r#""keyslots": {"0": {"type": "luks2", "area": {"key_size": 64}, "kdf": {"type": "argon2id",
            "salt": "", "memory": 1099511627776, "time": 1, "cpus": 1}}, "1""#;
        let two =
            header.replace(r#""keyslots": {"0""#, heavy).replace(r#""keyslots": ["0"]"#, r#""keyslots": ["0", "1"]"#);
        let two = Json::parse(&two).unwrap();
        assert!(unlock(&two).unwrap().is_some());
        let e = unlock2(&two, &f, b"other", 2048, &TRY).err().unwrap();
        assert_eq!(e.to_string(), "keyslot 0: LUKS header: memory");
        // Stopped between keyslots: after the first, before the second.
        let asked = core::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            true
        };
        let e = unlock2(&two, &f, b"any", 2048, &Try { stop: &stop, ..TRY }).err().unwrap();
        assert_eq!((e, asked.get()), (Error::Stopped, 1));

        // An unbound keyslot before the one that opens it.
        let unbound = header
            .replace(r#""keyslots": {"0""#, r#""keyslots": {"0": {"type": "luks2"}, "1""#)
            .replace(r#""keyslots": ["0"]"#, r#""keyslots": ["1"]"#)
            .replace(r#""digests": {"0""#, r#""digests": {"1": {"keyslots": ["0"], "segments": []}, "0""#);
        assert!(unlock(&Json::parse(&unbound).unwrap()).unwrap().is_some());

        // A keyslot or a segment is the one its digest names, whatever the name; of keyslots, the first 32.
        let named = |slot: &str, by: &str, more: usize| {
            let more: String = (0..more).map(|i| format!(r#""{i:02}": {{"type": "luks2"}}, "#)).collect();
            let h = header
                .replace(r#""keyslots": {"0""#, &format!(r#""keyslots": {{{more}"{slot}""#))
                .replace(r#""keyslots": ["0"]"#, &format!(r#""keyslots": ["{by}"]"#))
                .replace(r#""0": {"offset""#, r#""": {"offset""#)
                .replace(r#""segments": ["0"]"#, r#""segments": [""]"#);
            unlock(&Json::parse(&h).unwrap()).unwrap().is_some()
        };
        assert!(named("x", "x", 0) && named("-1", "-1", 0) && !named("x", "0", 0) && !named("0", "00", 0));
        assert!(named("x", "x", 31) && !named("x", "x", 32));
    }

    /// cryptsetup makes the volumes; their volume keys must match.
    #[test]
    #[ignore = "needs cryptsetup"]
    fn volume_keys() {
        let dir = std::env::temp_dir().join(format!("psboot-luks-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let pass = "psboot test";
        for (name, args) in [
            ("luks1", &["--type", "luks1", "--hash", "sha256"][..]),
            ("luks2-pbkdf2", &["--type", "luks2", "--pbkdf", "pbkdf2"][..]),
            ("luks2-argon2id", &["--type", "luks2", "--pbkdf", "argon2id", "--pbkdf-memory", "65536"][..]),
            ("luks2-argon2i-4k", &["--type", "luks2", "--pbkdf", "argon2i", "--sector-size", "4096"][..]),
        ] {
            let img = dir.join(name);
            File::create(&img).unwrap().set_len(32 << 20).unwrap();
            let fmt = |extra: &[&str]| {
                let mut c = Command::new("cryptsetup")
                    .args(["luksFormat", "-q", "--key-file", "-", "--iter-time", "100"])
                    .args(args)
                    .args(extra)
                    .arg(&img)
                    .stdin(Stdio::piped())
                    .spawn()
                    .unwrap();
                use std::io::Write;
                c.stdin.take().unwrap().write_all(pass.as_bytes()).unwrap();
                assert!(c.wait().unwrap().success(), "{name}");
            };
            fmt(&[]);
            let dump = Command::new("cryptsetup")
                .args(["luksDump", "--dump-volume-key", "-q", "--key-file", "-"])
                .arg(&img)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            use std::io::Write;
            let mut dump = dump;
            dump.stdin.take().unwrap().write_all(pass.as_bytes()).unwrap();
            let out = String::from_utf8(dump.wait_with_output().unwrap().stdout).unwrap();
            let key: String = out
                .split_once("Volume key:")
                .or_else(|| out.split_once("MK dump:"))
                .unwrap()
                .1
                .split_whitespace()
                .take_while(|w| w.len() == 2 && w.chars().all(|c| c.is_ascii_hexdigit()))
                .collect();
            let f = fs::read(&img).unwrap();
            let v = Header::read(&f).unwrap();
            let sectors = (32 << 20) / 512;
            let t = v.unlock(&f, pass.as_bytes(), sectors, &TRY).unwrap().expect(name);
            assert_eq!(hex(&t.key), key, "{name}");
            assert!(!name.ends_with("4k") || t.sector == 4096);
            assert!(v.unlock(&f, b"wrong", sectors, &TRY).unwrap().is_none(), "{name}");
            for (key, bad) in [("sector_size", r#""0""#), ("encryption", r#""aes-xts-plain64 0 /dev/sda 0""#)] {
                let Some(mut j) = Header::read(&f).unwrap().json.filter(|_| name == "luks2-pbkdf2") else { continue };
                set(&mut j, &format!("segments/0/{key}"), Some(bad));
                assert!(unlock2(&j, &f, pass.as_bytes(), sectors, &TRY).is_err(), "{name}: {key}");
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
