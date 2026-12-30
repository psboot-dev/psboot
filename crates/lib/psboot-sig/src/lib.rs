//! What Secure Boot trusts, and the checks against it: plugin signatures here, PE files' Authenticode in [`pe`],
//! SBAT in [`sbat`].
//!
//! Signed plugins: a `.psb` may end ([`psboot_formats::psb`]) with an RSA (PKCS#1 v1.5, SHA-256) signature, made with a Secure Boot key
//! (`psboot-build sign`), of the 49 bytes `"psboot plugin v1\0"` followed by the SHA-256 of the bytes before it, so
//! that no signature the key made for anything else is one. Under lockdown psboot trusts the certificates in db
//! (none of them when shim passes on MokIgnoreDB) and the MOK list, minus those in dbx and MokListX, which also revoke
//! a plugin by that SHA-256 of the bytes before the signature (not the whole file's), or by its SHA-1, SHA-384 or
//! SHA-512; nothing when either, or shim's SbatLevelRT, does not read to its end. An unsigned plugin is not looked
//! up: it brings only data and modules the kernel checks. The kernel checks the signature: psboot puts the
//! certificates in a keyring of its own, as the kernel's .platform one is not for userspace. No other kind of
//! signature is checked, an ECDSA one neither.
pub mod pe;
pub mod sbat;

use psboot_rt::efivar::{SECURITY_DB, SHIM};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::ffi::CString;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

const CONTEXT: &[u8] = b"psboot plugin v1\0";
/// `mokutil --ignore-db`, as shim passes it on.
const IGNORE_DB: &str = "MokIgnoreDB";
const X509: [u8; 16] = *b"\xa1\x59\xc0\xa5\xe4\x94\xa7\x4a\x87\xb5\xab\x15\x5c\x2b\xf0\x72";
/// An image by its SHA-1, -256, -384 or -512, with the length of each.
const IMAGE_HASH: [([u8; 16], usize); 4] = [
    (*b"\x12\xa5\x6c\x82\x10\xcf\xc9\x4a\xb1\x87\xbe\x01\x49\x66\x31\xbd", 20),
    (*b"\x26\x16\xc4\xc1\x4c\x50\x92\x40\xac\xa9\x41\xf9\x36\x93\x43\x28", 32),
    (*b"\x07\x53\x3e\xff\xd0\x9f\xc9\x48\x85\xf1\x8a\xd5\x6c\x70\x1e\x01", 48),
    (*b"\xae\x0f\x3e\x09\xc4\xa6\x50\x4f\x9f\x1b\xd4\x1e\x2b\x89\xc1\x9a", 64),
];
/// The answer for a signature of another kind than [`pkey_verify`] checks.
pub(crate) const NOT_CHECKED: &str = "its signature is not one psboot checks (SHA-256, RSA)";
/// A certificate by the SHA-256, -384 or -512 of its TBSCertificate, and when it was revoked.
const X509_HASH: [[u8; 16]; 3] = [
    *b"\x92\xa4\xd2\x3b\xc0\x96\x79\x40\xb4\x20\xfc\xf9\x8e\xf1\x03\xed",
    *b"\x6e\x87\x76\x70\xc2\x80\xe6\x4e\xaa\xd2\x28\xb3\x49\xa6\x86\x5b",
    *b"\x63\xbf\x6d\x44\x02\x25\xda\x4c\xbc\xfa\x24\x65\xd2\xb0\xfe\x9d",
];

/// What a plugin's signature signs for `data`.
pub fn message(data: &[u8]) -> Vec<u8> {
    message_of(&dbx_hash(data))
}

/// The hash that revokes a plugin of signed bytes `data` in dbx: their SHA-256.
pub fn dbx_hash(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn message_of(hash: &[u8; 32]) -> Vec<u8> {
    [CONTEXT, hash].concat()
}

/// Whether a trusted Secure Boot key signed `data`.
pub fn verify(data: &[u8], sig: &[u8]) -> io::Result<()> {
    verify_by(data, sig, trust())
}

fn verify_by(data: &[u8], sig: &[u8], t: &Trust) -> io::Result<()> {
    let hash: [u8; 32] = Sha256::digest(data).into();
    let signed: [u8; 32] = Sha256::digest(message_of(&hash)).into();
    if t.no.revokes_image(&hash, &[data]) {
        return Err(io::Error::other("dbx revokes it"));
    }
    if t.keys.is_empty() {
        return Err(io::Error::other("no Secure Boot certificate to check its signature with"));
    }
    if t.keys.iter().any(|&k| pkey_verify(k, &signed, sig)) {
        Ok(())
    } else if t.keys.iter().any(|&k| checks(k, sig.len())) {
        Err(io::Error::other("no trusted Secure Boot key signed it"))
    } else {
        Err(io::Error::other(NOT_CHECKED))
    }
}

pub(crate) struct Trust {
    keys: Vec<i32>,
    /// The certificates trusted, and a keyring of `keys`.
    pub certs: Vec<Vec<u8>>,
    pub ring: Ring,
    /// What dbx and MokListX revoke, and a keyring of their certificates.
    pub no: Lists,
    pub no_ring: Ring,
    /// shim's SbatLevelRT, or why it does not read.
    pub sbat_level: io::Result<Option<Vec<u8>>>,
}

pub(crate) fn trust() -> &'static Trust {
    static TRUST: OnceLock<Trust> = OnceLock::new();
    TRUST.get_or_init(firmware)
}

fn firmware() -> Trust {
    psboot_rt::efivarfs();
    // None when it is not there, an error when it is but does not read.
    let file = |p: &Path| match fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    let (ok, no, sbat_level) = lists(file);
    Trust { sbat_level, ..Trust::new(ok, no) }
}

/// What the firmware and shim trust and revoke, and shim's SbatLevelRT, by what `file` reads of efivarfs and sysfs.
fn lists(file: impl Fn(&Path) -> io::Result<Option<Vec<u8>>>) -> (Lists, Lists, io::Result<Option<Vec<u8>>>) {
    let var = |name: &str, guid: &str| -> io::Result<Option<(u32, Vec<u8>)>> {
        let Some(b) = file(&psboot_rt::efivar::path(&format!("{name}-{guid}")))? else { return Ok(None) };
        let attr = b.first_chunk().map(|a| u32::from_le_bytes(*a)).ok_or_else(|| io::Error::other("no attributes"))?;
        Ok(Some((attr, b[4..].to_vec())))
    };
    let db = |name: &str| var(name, SECURITY_DB).map(|v| v.map(|(_, b)| b));
    // shim hands its lists on in a config table; the variables are its copies.
    let table = Path::new("/sys/firmware/efi/mok-variables");
    let mok = |name: &str| match file(&table.join(name))? {
        Some(b) => Ok(Some(b)),
        None => Ok(var(name, SHIM)?.and_then(shim_made)),
    };
    // A revocation list there but not read to its end: nothing is trusted, as what it revokes is not known.
    let mut no = Lists::default();
    let mut known = true;
    for (name, list) in [("dbx", db("dbx")), ("MokListXRT", mok("MokListXRT"))] {
        if let Err(e) = list.and_then(|l| l.map_or(Ok(()), |b| no.read(&b))) {
            psboot_rt::log!("{name} does not read ({e}): no Secure Boot key is trusted");
            known = false;
        }
    }
    let sbat_level = mok("SbatLevelRT").inspect_err(|e| {
        psboot_rt::log!("SbatLevelRT does not read ({e}): no Secure Boot key is trusted, no PE file passes for SBAT");
        known = false;
    });
    if no.unread > 0 {
        psboot_rt::log!("dbx and MokListXRT: {} entries of kinds psboot does not check", no.unread);
    }
    // The kernel goes by its being there, whatever it holds.
    let ignored = |v: io::Result<Option<_>>| !matches!(v, Ok(None));
    let ignore_db = ignored(file(&table.join(IGNORE_DB))) || ignored(var(IGNORE_DB, SHIM).map(|v| v.map(|v| v.1)));
    if ignore_db {
        psboot_rt::log!("{IGNORE_DB}: no certificate in db is trusted");
    }
    let db = if ignore_db { Ok(None) } else { db("db") };
    let mut ok = Lists::default();
    for b in [db, mok("MokListRT")].into_iter().filter_map(|l| l.ok().flatten()).filter(|_| known) {
        // What reads of it is trusted.
        let _ = ok.read(&b);
    }
    (ok, no, sbat_level)
}

/// A MOK list variable's data when shim made it: volatile. A non-volatile one came from elsewhere, such as a
/// disk's saved variables that U-Boot's UEFI was given.
fn shim_made((attr, data): (u32, Vec<u8>)) -> Option<Vec<u8>> {
    const NON_VOLATILE: u32 = 1;
    (attr & NON_VOLATILE == 0).then_some(data)
}

impl Trust {
    pub fn new(ok: Lists, no: Lists) -> Trust {
        let (ring, no_ring) = (keyring(None), keyring(None));
        let certs: Vec<Vec<u8>> = ok.certs.into_iter().filter(|c| !no.revokes(c)).collect();
        let keys = certs
            .iter()
            .filter_map(|c| {
                let k = add_key(c, &ring);
                if k.is_none() {
                    let e = io::Error::last_os_error();
                    psboot_rt::log!("a Secure Boot certificate the kernel does not take: {e}");
                }
                k
            })
            .collect();
        // One the kernel does not take is still compared.
        for c in &no.certs {
            add_key(c, &no_ring);
        }
        Trust { keys, certs, ring, no, no_ring, sbat_level: Ok(None) }
    }
}

#[derive(Default)]
pub(crate) struct Lists {
    pub certs: Vec<Vec<u8>>,
    /// Images by their SHA-1, -256, -384 or -512.
    pub hashes: Vec<Vec<u8>>,
    /// Certificates by a hash of their TBSCertificate.
    pub tbs: Vec<Vec<u8>>,
    /// Entries of other kinds.
    pub unread: usize,
}

impl Lists {
    pub fn revokes(&self, cert: &[u8]) -> bool {
        let tbs = crate::pe::tbs(cert).unwrap_or_default();
        let named = |h: &Vec<u8>| match h.len() {
            32 => Sha256::digest(tbs)[..] == h[..],
            48 => Sha384::digest(tbs)[..] == h[..],
            _ => Sha512::digest(tbs)[..] == h[..],
        };
        self.certs.iter().any(|c| c == cert) || self.tbs.iter().any(named)
    }

    /// Whether an image hash revokes what hashes to `sha256` in its `parts`, taken in order for the others.
    pub(crate) fn revokes_image(&self, sha256: &[u8; 32], parts: &[&[u8]]) -> bool {
        fn of<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut h = D::new();
            parts.iter().for_each(|p| h.update(p));
            h.finalize().to_vec()
        }
        let listed = |n: usize| self.hashes.iter().any(|h| h.len() == n);
        self.hashes.iter().any(|h| h[..] == sha256[..])
            || (listed(20) && self.hashes.contains(&of::<Sha1>(parts)))
            || (listed(48) && self.hashes.contains(&of::<Sha384>(parts)))
            || (listed(64) && self.hashes.contains(&of::<Sha512>(parts)))
    }

    /// EFI_SIGNATURE_LISTs: X.509 certificates, image hashes and certificates by hash; other kinds are counted.
    /// An error when `b` does not read to its end, what was read before it kept.
    fn read(&mut self, mut b: &[u8]) -> io::Result<()> {
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "not EFI_SIGNATURE_LISTs");
        while !b.is_empty() {
            let u32_at = |o: usize| b.get(o..o + 4).map(|x| u32::from_le_bytes(x.try_into().unwrap()) as usize);
            let (Some(size), Some(head), Some(each)) = (u32_at(16), u32_at(20), u32_at(24)) else { return Err(bad()) };
            let start = head.checked_add(28).filter(|&at| at <= size && size <= b.len()).ok_or_else(bad)?;
            let (kind, signatures) = (&b[..16], &b[start..size]);
            if each <= 16 || signatures.len() % each != 0 {
                return Err(bad());
            }
            let image = IMAGE_HASH.iter().find(|(g, _)| g == kind).map(|&(_, n)| n);
            let by_tbs = X509_HASH.iter().any(|g| g == kind);
            if image.is_some_and(|n| each != 16 + n) || (by_tbs && ![64, 80, 96].contains(&each)) {
                return Err(bad());
            }
            for s in signatures.chunks_exact(each).map(|s| &s[16..]) {
                if kind == X509 {
                    self.certs.push(s.to_vec());
                } else if image.is_some() {
                    self.hashes.push(s.to_vec());
                } else if by_tbs {
                    self.tbs.push(s[..s.len() - 16].to_vec());
                } else {
                    self.unread += 1;
                }
            }
            b = &b[size..];
        }
        Ok(())
    }
}

const KEY_SPEC_PROCESS_KEYRING: i32 = -2;
const KEYCTL_UNLINK: i32 = 9;
const KEYCTL_PKEY_QUERY: i32 = 24;
const KEYCTL_PKEY_VERIFY: i32 = 28;
/// RSA PKCS#1 v1.5 with SHA-256, the only signature checked.
const PKEY: &std::ffi::CStr = c"enc=pkcs1 hash=sha256";
const KEYCTL_RESTRICT_KEYRING: i32 = 29;

/// A keyring of psboot's own, gone with this; 0 when the kernel made none, which takes no key.
pub(crate) struct Ring(i32);

impl Drop for Ring {
    fn drop(&mut self) {
        if self.0 > 0 {
            unsafe { libc::syscall(libc::SYS_keyctl, KEYCTL_UNLINK, self.0, KEY_SPEC_PROCESS_KEYRING) };
        }
    }
}

/// A new one. With `anchors`, it takes only certificates the kernel finds signed by a key in that one or in itself.
pub(crate) fn keyring(anchors: Option<&Ring>) -> Ring {
    static N: AtomicU32 = AtomicU32::new(0);
    // Another of the same name would take its place.
    let name = CString::new(format!("psboot-{}", N.fetch_add(1, Ordering::Relaxed))).unwrap_or_default();
    let none = std::ptr::null::<u8>();
    let k = unsafe {
        libc::syscall(libc::SYS_add_key, c"keyring".as_ptr(), name.as_ptr(), none, 0usize, KEY_SPEC_PROCESS_KEYRING)
    };
    let ring = Ring(k.max(0) as i32);
    if let Some(a) = anchors {
        let rule = CString::new(format!("key_or_keyring:{}:chain", a.0)).unwrap_or_default();
        let r = unsafe {
            libc::syscall(libc::SYS_keyctl, KEYCTL_RESTRICT_KEYRING, ring.0, c"asymmetric".as_ptr(), rule.as_ptr())
        };
        if r != 0 || a.0 <= 0 {
            return Ring(0);
        }
    }
    ring
}

pub(crate) fn add_key(der: &[u8], ring: &Ring) -> Option<i32> {
    if ring.0 <= 0 {
        return None;
    }
    let k = unsafe {
        libc::syscall(libc::SYS_add_key, c"asymmetric".as_ptr(), c"".as_ptr(), der.as_ptr(), der.len(), ring.0)
    };
    (k > 0).then_some(k as i32)
}

#[repr(C)]
struct PkeyParams {
    key_id: i32,
    in_len: u32,
    in2_len: u32,
    spare: [u32; 7],
}

pub(crate) fn pkey_verify(key: i32, hash: &[u8; 32], sig: &[u8]) -> bool {
    let p = PkeyParams { key_id: key, in_len: 32, in2_len: sig.len() as u32, spare: [0; 7] };
    let r = unsafe {
        libc::syscall(
            libc::SYS_keyctl,
            KEYCTL_PKEY_VERIFY,
            &p as *const PkeyParams,
            PKEY.as_ptr(),
            hash.as_ptr(),
            sig.as_ptr(),
        )
    };
    r == 0
}

#[repr(C)]
#[derive(Default)]
struct PkeyQuery {
    supported_ops: u32,
    key_size: u32,
    max_data_size: u16,
    max_sig_size: u16,
    max_enc_size: u16,
    max_dec_size: u16,
    spare: [u32; 10],
}

/// Whether `key` makes signatures of `len` bytes that [`pkey_verify`] checks: an RSA key of that size.
pub(crate) fn checks(key: i32, len: usize) -> bool {
    let mut q = PkeyQuery::default();
    let q_at = &mut q as *mut PkeyQuery;
    let r = unsafe { libc::syscall(libc::SYS_keyctl, KEYCTL_PKEY_QUERY, key, 0usize, PKEY.as_ptr(), q_at) };
    r == 0 && usize::from(q.max_sig_size) == len
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `openssl` given `stdin` writes, run in `dir`.
    fn openssl(dir: &Path, args: &[&str], stdin: &[u8]) -> Vec<u8> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut c = Command::new("openssl");
        c.args(args).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut c = c.spawn().unwrap();
        c.stdin.take().unwrap().write_all(stdin).unwrap();
        let o = c.wait_with_output().unwrap();
        assert!(o.status.success(), "openssl {args:?}");
        o.stdout
    }

    /// An EFI_SIGNATURE_LIST.
    fn list(kind: [u8; 16], each: &[&[u8]]) -> Vec<u8> {
        let size = 16 + each[0].len();
        let mut b = kind.to_vec();
        b.extend(((28 + size * each.len()) as u32).to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend((size as u32).to_le_bytes());
        for s in each {
            b.extend([7; 16]);
            b.extend(*s);
        }
        b
    }

    /// `there`, whether the kernel checks signatures here; in CI, where the root tests run, it must.
    pub fn or_skipped(there: bool) -> bool {
        if !there {
            assert!(std::env::var_os("CI").is_none(), "no keyrings of the kernel's, as root");
            eprintln!("skipped: the kernel's keyrings, as root");
        }
        there
    }

    #[test]
    #[ignore = "needs root, for the kernel's keyrings, and openssl"]
    fn only_a_plugin_signature() {
        let dir = std::env::temp_dir().join(format!("psboot-sig-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let new = ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=psboot test", "-days", "1"];
        openssl(&dir, &[&new[..], &["-keyout", "key.pem", "-outform", "DER", "-out", "cert.der"]].concat(), b"");
        let cert = fs::read(dir.join("cert.der")).unwrap();
        let t = Trust::new(Lists { certs: vec![cert], ..Default::default() }, Lists::default());
        let sign = |b: &[u8]| openssl(&dir, &["dgst", "-sha256", "-sign", "key.pem"], b);
        let data = b"070701 a plugin";
        let (plugin, raw) = (sign(&message(data)), sign(data));
        let ec = ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"];
        let ec =
            [&ec[..], &["-subj", "/CN=psboot test", "-days", "1", "-keyout", "ec.pem", "-outform", "DER"]].concat();
        openssl(&dir, &[&ec[..], &["-out", "ec.der"]].concat(), b"");
        let ec_cert = fs::read(dir.join("ec.der")).unwrap();
        let ec_plugin = openssl(&dir, &["dgst", "-sha256", "-sign", "ec.pem"], &message(data));
        fs::remove_dir_all(&dir).unwrap();
        if !or_skipped(!t.keys.is_empty()) {
            return;
        }
        assert!(verify_by(data, &plugin, &t).is_ok());
        assert!(verify_by(b"070701 another", &plugin, &t).is_err());
        // Signed as a plain SHA-256 of the same bytes, as for any other use of the key.
        let why = |sig: &[u8], t: &Trust| verify_by(data, sig, t).unwrap_err().to_string();
        assert_eq!(why(&raw, &t), "no trusted Secure Boot key signed it");
        assert_eq!(why(&plugin[1..], &t), NOT_CHECKED);
        assert_eq!(why(&ec_plugin, &t), NOT_CHECKED);
        // Trusted by an ECDSA key, where the kernel takes one: it does not check it as RSA.
        let ec = Trust::new(Lists { certs: vec![ec_cert], ..Default::default() }, Lists::default());
        if !ec.keys.is_empty() {
            assert_eq!(why(&ec_plugin, &ec), NOT_CHECKED);
        }
    }

    #[test]
    fn only_a_volatile_mok_list() {
        assert_eq!(shim_made((6, b"list".to_vec())).as_deref(), Some(&b"list"[..]));
        assert_eq!(shim_made((7, b"list".to_vec())), None);
    }

    #[test]
    fn db_unless_told_to_ignore_it() {
        let cert = |c: &[u8]| list(X509, &[c]);
        let var = |name: &str, guid: &str, data: &[u8]| {
            (psboot_rt::efivar::path(&format!("{name}-{guid}")), [&[6, 0, 0, 0], data].concat())
        };
        let db = var("db", SECURITY_DB, &cert(b"db"));
        let mok = var("MokListRT", SHIM, &cert(b"mok"));
        let certs = |more: Option<(std::path::PathBuf, Vec<u8>)>| {
            let files: Vec<_> = [db.clone(), mok.clone()].into_iter().chain(more).collect();
            lists(|p| Ok(files.iter().find(|f| f.0 == p).map(|f| f.1.clone()))).0.certs
        };
        assert_eq!(certs(None), [&b"db"[..], b"mok"]);
        assert_eq!(certs(Some(var(IGNORE_DB, SHIM, &[1]))), [b"mok"]);
        assert_eq!(certs(Some(var(IGNORE_DB, SHIM, &[0]))), [b"mok"]);
        let table = Path::new("/sys/firmware/efi/mok-variables").join(IGNORE_DB);
        assert_eq!(certs(Some((table, vec![1]))), [b"mok"]);
    }

    #[test]
    fn nothing_trusted_when_what_revokes_does_not_read() {
        let db = [&[6, 0, 0, 0], &list(X509, &[b"db"])[..]].concat();
        // The certificates trusted, and whether a file passes for SBAT.
        let trusted = |broken: &str| {
            let read = |p: &Path| match p.to_str().unwrap() {
                p if p.contains(&format!("/{broken}")) => Err(io::Error::other("EIO")),
                p => Ok(p.ends_with(&format!("/db-{SECURITY_DB}")).then(|| db.clone())),
            };
            let (ok, _, level) = lists(read);
            (ok.certs, sbat::check(b"", level.as_ref().map(|l| l.as_deref())).is_ok())
        };
        assert_eq!(trusted("MokListRT"), (vec![b"db".to_vec()], true));
        for broken in ["dbx-", "MokListXRT"] {
            assert_eq!(trusted(broken), (vec![], true), "{broken}");
        }
        for broken in ["SbatLevelRT", "SbatLevelRT-"] {
            assert_eq!(trusted(broken), (vec![], false), "{broken}");
        }
    }

    #[test]
    fn signature_lists() {
        let mut l = Lists::default();
        let named = list(X509_HASH[0], &[&[&[3; 32][..], &[0; 16]].concat()]);
        let [(sha1, _), (sha256, _), _, (sha512, _)] = IMAGE_HASH;
        let all = [
            list(X509, &[b"cert"]),
            list(sha256, &[&[1; 32], &[2; 32]]),
            named,
            list(sha512, &[&[4; 64]]),
            list(sha1, &[&[5; 20]]),
        ];
        l.read(&all.concat()).unwrap();
        assert_eq!(l.certs, [b"cert"]);
        assert_eq!(l.hashes, [vec![1; 32], vec![2; 32], vec![4; 64], vec![5; 20]]);
        assert_eq!(l.tbs, [[3; 32]]);
        assert_eq!(l.unread, 0);
        l.read(&list([9; 16], &[&[1; 28], &[2; 28]])).unwrap();
        assert_eq!(l.unread, 2);
        // What does not read to its end, past what reads.
        let short = |cut: usize| [&all[0][..], &all[1][..all[1].len() - cut]].concat();
        for b in [short(1), short(31), [&all[0][..], &[0; 5]].concat(), list(sha256, &[&[1; 31]])] {
            assert!(Lists::default().read(&b).is_err());
        }
        let mut wraps = all[0].clone();
        wraps[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Lists::default().read(&wraps).is_err());
        assert!(Lists::default().read(&[]).is_ok());
    }

    #[test]
    fn images_by_any_hash() {
        let parts: [&[u8]; 2] = [b"MZ", b"rest"];
        let sha256: [u8; 32] = Sha256::digest(b"MZrest").into();
        let by =
            |h: Vec<u8>| Lists { hashes: vec![vec![9; 48], h], ..Default::default() }.revokes_image(&sha256, &parts);
        assert!(by(sha256.to_vec()));
        assert!(by(Sha1::digest(b"MZrest").to_vec()));
        assert!(by(Sha384::digest(b"MZrest").to_vec()));
        assert!(by(Sha512::digest(b"MZrest").to_vec()));
        assert!(!by(Sha512::digest(b"MZ").to_vec()));
    }
}
