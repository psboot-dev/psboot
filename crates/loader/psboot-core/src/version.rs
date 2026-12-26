//! What a psboot.efi says of itself: its version, and the machine it is for.
use crate::uki;
use std::io::{Read, Seek};

/// The section with a psboot.efi's version, text such as `0.1.1+202612080057g1ce357a` ([`version`]):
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

/// A psboot's version: `release`, the last release's (the crate's); for a build between releases, `build` after the
/// release and a `+`, which sorts it after that release and before the next one. Cargo's `0.2.0-pre.0` is
/// `0.2.0~pre.0` here: after a `-` it would sort above 0.2.0.
pub fn version(release: &str, build: &str) -> String {
    let release = release.replacen('-', "~", 1);
    if build.is_empty() {
        return release;
    }
    format!("{release}+{build}")
}

/// Whether psboot version `a` is newer than `b` in UAPI version order.
pub fn newer(a: &str, b: &str) -> bool {
    psboot_formats::bls::vercmp(a, b).is_gt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(version("0.1.0", ""), "0.1.0");
        assert_eq!(version("0.1.1", "202612160500gabcdef0"), "0.1.1+202612160500gabcdef0");
        assert_eq!(version("0.2.0-pre.0", ""), "0.2.0~pre.0");
        assert_eq!(version("0.2.0-rc.1", "202612160500gabcdef0"), "0.2.0~rc.1+202612160500gabcdef0");
        // Oldest first: each is newer than all before it.
        let order = [
            "",
            "0.1.0",
            "0.1.0+20261216100000-gabc",
            "0.1.1",
            "0.1.1+202612160500gabcdef0",
            "0.1.1+202612190000g0000000",
            "0.1.2",
            "0.2.0~pre.0",
            "0.2.0~pre.0+202612260600gabcdef0",
            "0.2.0~pre.1",
            "0.2.0~pre.10",
            "0.2.0~rc.0",
            "0.2.0",
            "0.2.0+202612270600g0000000",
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
        std::fs::remove_dir_all(d).unwrap();
    }
}
