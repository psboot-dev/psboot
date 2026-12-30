//! A volume's header, read from its device, and what a passphrase makes of it.
use super::crypto::{Hash, Secret, material};
use super::keyslots::unlock2;
use super::{CSUM, Disk, Error, JSON_MAX, KEY, MAGIC, MAGIC2, NAME, ROUNDS, Result, SECONDARY_AT, Segment, Try, bad};
use super::{within, word};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use psboot_json::Json;

pub struct Header {
    pub uuid: String,
    pub label: String,
    hdr: Vec<u8>,
    pub(super) json: Option<Json>,
}

fn text(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b.split(|&c| c == 0).next().unwrap_or_default());
    s.trim().chars().filter(|c| !c.is_control()).collect()
}

pub(super) fn be(b: &[u8], at: usize, n: usize) -> u64 {
    b[at..at + n].iter().fold(0, |a, &x| a << 8 | x as u64)
}

/// The LUKS2 header cryptsetup would use: of the two whose checksums match, the later one.
pub(super) fn luks2(f: &dyn Disk) -> Option<(Vec<u8>, Json)> {
    let first = luks2_at(f, 0, MAGIC);
    let second = match &first {
        Some((h, _)) => luks2_at(f, be(h, 8, 8), MAGIC2),
        None => SECONDARY_AT.iter().find_map(|&at| luks2_at(f, at, MAGIC2)),
    };
    let mut both: Vec<_> = [first, second].into_iter().flatten().collect();
    both.sort_by_key(|(h, _)| core::cmp::Reverse(be(h, 16, 8)));
    both.into_iter().find_map(|(h, j)| Some((h, Json::parse(&j)?)))
}

/// The LUKS2 header at `at`, its binary part and its JSON, if its checksum matches.
fn luks2_at(f: &dyn Disk, at: u64, magic: &[u8]) -> Option<(Vec<u8>, String)> {
    let mut hdr = vec![0u8; 4096];
    f.read_at(at, &mut hdr).ok()?;
    if &hdr[..6] != magic || be(&hdr, 6, 2) != 2 || be(&hdr, 256, 8) != at {
        return None;
    }
    let size = be(&hdr, 8, 8) as usize;
    let mut j = vec![0u8; size.checked_sub(4096).filter(|&n| n < JSON_MAX)?];
    f.read_at(at + 4096, &mut j).ok()?;
    let mut zeroed = hdr.clone();
    zeroed[CSUM].fill(0);
    let sum = Hash::named(&text(&hdr[72..104])).ok()?.digest(&[&zeroed, &j]);
    (hdr[CSUM][..sum.len()] == sum[..]).then(|| (hdr, text(&j)))
}

/// The volumes `all` but those with one `uuid`: one has a copy of the other's header then, and its passphrase would open
/// either.
pub fn unique<T>(mut all: Vec<T>, uuid: impl Fn(&T) -> &str) -> Vec<T> {
    let uuids: Vec<String> = all.iter().map(|v| uuid(v).into()).collect();
    all.retain(|v| uuids.iter().filter(|u| *u == uuid(v)).count() == 1);
    all
}

impl Header {
    /// The one of the volume on `f`, if there is any.
    pub fn read(f: &dyn Disk) -> Option<Header> {
        let mut hdr = vec![0u8; 4096];
        f.read_at(0, &mut hdr).ok()?;
        if &hdr[..6] != MAGIC {
            return None;
        }
        let (hdr, json, label) = match be(&hdr, 6, 2) {
            1 => (hdr, None, String::new()),
            2 => {
                let (hdr, json) = luks2(f)?;
                let label = text(&hdr[24..72]);
                (hdr, Some(json), label)
            }
            _ => return None,
        };
        let uuid = text(&hdr[168..208]);
        word(&uuid).then_some(Header { uuid, label, hdr, json })
    }

    /// The name systemd-cryptsetup gives it from rd.luks.uuid=.
    pub fn name(&self) -> String {
        format!("{NAME}{}", self.uuid)
    }

    /// Whether the TPM opens it, as systemd-cryptenroll sets it up, by a PCR that `changes`, or by a policy (signed,
    /// pcrlock's) that does not say here which values it takes.
    pub fn tpm_token(&self, changes: &dyn Fn(u32) -> bool) -> bool {
        let bound = |t: &Json| {
            let policy = ["tpm2_pubkey_pcrs", "tpm2_pubkey", "tpm2_pcrlock", "tpm2_pcrlock_nv"];
            let pcr = |p: &Json| if let Json::Num(n) = p { changes(*n as u32) } else { true };
            t.get("tpm2-pcrs").is_none()
                || t.list("tpm2-pcrs").iter().any(pcr)
                || policy.iter().any(|k| t.get(k).is_some())
        };
        let tokens = self.json.as_ref().and_then(|j| j.obj("tokens"));
        tokens.is_some_and(|t| t.values().any(|t| t.str("type") == Some("systemd-tpm2") && bound(t)))
    }

    /// The volume on `f`, of `sectors` of 512 bytes, opened with `pass`; none for a wrong passphrase.
    pub fn unlock(&self, f: &dyn Disk, pass: &[u8], sectors: u64, how: &Try) -> Result<Option<Segment>> {
        match &self.json {
            None => self.unlock1(f, pass, sectors, how),
            Some(j) => unlock2(j, f, pass, sectors, how),
        }
    }

    fn unlock1(&self, f: &dyn Disk, pass: &[u8], sectors: u64, how: &Try) -> Result<Option<Segment>> {
        let h = &self.hdr;
        let cipher = format!("{}-{}", text(&h[8..40]), text(&h[40..72]));
        let hash = Hash::named(&text(&h[72..104]))?;
        let (offset, key) = (be(h, 104, 4), within(be(h, 108, 4), KEY, "key size")? as usize);
        let rounds = |v: u64| within(v, 1..=ROUNDS, "iterations").map(|v| v as u32);
        let len = sectors.checked_sub(offset).filter(|_| word(&cipher)).ok_or_else(|| bad("payload or cipher"))?;
        let mut tried = false;
        for s in h[208..208 + 8 * 48].chunks_exact(48) {
            if be(s, 0, 4) != 0x00ac_71f3 {
                continue;
            }
            if core::mem::replace(&mut tried, true) && (how.stop)() {
                return Err(Error::Stopped);
            }
            let mut k = Secret(vec![0u8; key]);
            hash.pbkdf2(pass, &s[8..40], rounds(be(s, 4, 4))?, &mut k);
            let mk = material(f, be(s, 40, 4) * 512, &k, &cipher, key, be(s, 44, 4), hash)?;
            let mut d = [0u8; 20];
            hash.pbkdf2(&mk, &h[132..164], rounds(be(h, 164, 4))?, &mut d);
            if d == h[112..132] {
                return Ok(Some(Segment { cipher, key: mk, tweak: 0, offset, len, sector: 512 }));
            }
        }
        Ok(None)
    }
}
