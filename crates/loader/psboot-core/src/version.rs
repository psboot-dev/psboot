//! What a psboot.efi says of itself: its version, and the machine it is for.
use crate::uki;
use std::io::{Read, Seek};

/// The section with a psboot.efi's version, text such as `0.2.0~pre.4^202612080057g1ce357a` ([`version`]):
/// `psbootctl update` puts in only a newer one ([`newer`]). Without it, the version is psboot-stub's.
pub const VERSION: &str = ".psbver";

/// The section with one word for the kind of machine a psboot.efi is for (`ps5`): `psbootctl update` puts no other
/// one over it. A general build has none.
pub const MACHINE: &str = ".psbmach";

/// The first word of `f`'s section `name`; None for a file without it, or that is no UKI.
pub fn word(f: &mut (impl Read + Seek), name: &str) -> Option<String> {
    let v = uki::section(f, 0, name, 4096).ok()??;
    String::from_utf8_lossy(&v).split_whitespace().next().map(String::from)
}

/// A psboot's version: `release`, the last release's (the crate's, or a platform's own, such as 0.2.0-pre.4.1); for a
/// build between releases, `build` after the release and a `^`, which sorts it after that release and before the next
/// one, 0.2.0-pre.4.1 too. Cargo's `0.2.0-pre.0` is `0.2.0~pre.0` here: after a `-` it would sort above 0.2.0.
pub fn version(release: &str, build: &str) -> String {
    let release = release.replacen('-', "~", 1);
    if build.is_empty() {
        return release;
    }
    format!("{release}^{build}")
}

/// Whether psboot version `a` is newer than `b` in UAPI version order.
pub fn newer(a: &str, b: &str) -> bool {
    psboot_formats::bls::vercmp(a, b).is_gt()
}

/// Whether the psboot.efi `f` is for `machine` and not older than the version `than`: one without a version is older.
pub fn not_older(f: &mut (impl Read + Seek), machine: &str, than: &str) -> bool {
    word(f, MACHINE).as_deref() == Some(machine) && !newer(than, &word(f, VERSION).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(version("0.1.0", ""), "0.1.0");
        assert_eq!(version("0.1.1", "202612160500gabcdef0"), "0.1.1^202612160500gabcdef0");
        assert_eq!(version("0.2.0-pre.0", ""), "0.2.0~pre.0");
        assert_eq!(version("0.2.0-rc.1", "202612160500gabcdef0"), "0.2.0~rc.1^202612160500gabcdef0");
        // Oldest first: each is newer than all before it.
        let order = [
            "",
            "0.1.0",
            "0.1.0^20261216100000-gabc",
            "0.1.1",
            "0.1.1^202612160500gabcdef0",
            "0.1.1^202612190000g0000000",
            "0.1.2",
            "0.2.0~pre.0",
            "0.2.0~pre.0^202612260600gabcdef0",
            "0.2.0~pre.1",
            // Builds had a `+` until 0.2.0-pre.3.
            "0.2.0~pre.3+202612300600gabcdef0",
            "0.2.0~pre.4",
            "0.2.0~pre.4^202612310600gabcdef0",
            "0.2.0~pre.4.1",
            "0.2.0~pre.4.1^202701010600gabcdef0",
            "0.2.0~pre.5",
            "0.2.0~pre.10",
            "0.2.0~rc.0",
            "0.2.0",
            "0.2.0^202612270600g0000000",
            "0.2.0.1",
            "0.2.1",
            "0.9.3",
            "0.10.0",
        ];
        for (i, a) in order.iter().enumerate() {
            for (j, b) in order.iter().enumerate() {
                assert_eq!(newer(a, b), i > j, "{a} {b}");
            }
        }
    }

    #[test]
    fn words_of_a_uki() {
        let d = std::env::temp_dir().join(format!("psboot-version-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = uki::tests::fake(&d, &[(VERSION, b"0.1.1 x\n"), (".linux", b"K"), (".empty", b" ")]);
        let mut f = std::fs::File::open(f).unwrap();
        assert_eq!(word(&mut f, VERSION).as_deref(), Some("0.1.1"));
        assert_eq!((word(&mut f, ".empty"), word(&mut f, ".none")), (None, None));
        assert_eq!(word(&mut std::io::Cursor::new(b"text"), VERSION), None);
        let of = |d: &std::path::Path, s: &[(&str, &[u8])]| {
            std::fs::create_dir_all(d).unwrap();
            std::fs::File::open(uki::tests::fake(d, s)).unwrap()
        };
        let mut ps5 = of(&d.join("ps5"), &[(VERSION, b"0.2.0~pre.1"), (MACHINE, b"ps5")]);
        let ways = [("0.2.0~pre.0", "ps5", true), ("0.2.0~pre.1", "ps5", true), ("0.2.0", "ps5", false)];
        for (than, machine, way) in ways.into_iter().chain([("0.1.0", "asahi", false)]) {
            assert_eq!(not_older(&mut ps5, machine, than), way, "{than} {machine}");
        }
        let mut unversioned = of(&d.join("none"), &[(MACHINE, b"ps5")]);
        assert!(not_older(&mut unversioned, "ps5", "") && !not_older(&mut unversioned, "ps5", "0.1.0"));
        assert!(!not_older(&mut f, "ps5", "0.1.0"), "a general build");
        std::fs::remove_dir_all(d).unwrap();
    }
}
