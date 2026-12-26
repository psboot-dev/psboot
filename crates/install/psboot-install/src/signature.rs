//! A kernel bundle's signature: cosign's, made without a key by the workflow that pushes the artifact
//! (`cosign sign-blob --bundle SHA256SUMS.sigstore.json SHA256SUMS`), checked here without the network: Sigstore's
//! roots are the ones built in. What an artifact holds is its signer's when `SHA256SUMS`, which names the artifact and
//! every file, is.
use crate::Res;
use crate::update;
use psboot_images::oci;
use sigstore_trust_root::{SigstoreInstance, TrustedRoot};
use sigstore_types::{Bundle, Sha256Hash};
use sigstore_verify::{VerificationPolicy, Verifier};
use std::fmt;

/// Who gives a GitHub workflow its identity.
const ISSUER: &str = "https://token.actions.githubusercontent.com";
/// `SHA256SUMS`'s first line, before the artifact's reference: another list the workflow signs is no bundle's.
pub const HEADER: &str = "# psboot kernel bundle ";

/// Who signs the artifact `image`: the workflow `identity`, as its certificate names it
/// (`https://github.com/OWNER/REPO/.github/workflows/FILE@refs/heads/main`).
#[derive(Clone, Debug, PartialEq)]
pub struct Signer {
    pub image: String,
    pub identity: String,
}

/// What the signer signed: when, in unix seconds, and each file's SHA-256.
#[derive(Debug, PartialEq)]
pub struct Signed {
    pub time: i64,
    files: Vec<update::Listed>,
}

impl fmt::Display for Signer {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} {}", self.image, self.identity)
    }
}

impl Signer {
    /// `<image> <identity>`, as a bundle's own signer file and [`fmt::Display`] have it.
    pub fn read(line: &str) -> Option<Signer> {
        let (image, identity) = line.trim().split_once(' ')?;
        Some(Signer { image: image.into(), identity: identity.trim().into() })
    }

    /// The list `sums` when `signature` is this signer's of it.
    pub fn signed(&self, sums: &[u8], signature: &[u8]) -> Res<Signed> {
        self.listed(sums, verify(&oci::digest(sums), signature, &self.identity)?)
    }

    /// `sums`, signed at `time`, when it is of this signer's artifact.
    pub(crate) fn listed(&self, sums: &[u8], time: i64) -> Res<Signed> {
        let text = std::str::from_utf8(sums).map_err(|e| format!("{}: {e}", update::SUMS))?;
        let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
        match first.strip_prefix(HEADER) {
            Some(i) if i.trim() == self.image => Ok(Signed { time, files: update::parse(rest)? }),
            _ => Err(format!("{} is not of {}: {first}", update::SUMS, self.image)),
        }
    }
}

impl Signed {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|f| f.path.as_str())
    }

    /// Whether what has `digest` is the file `name` the signer signed.
    pub fn check(&self, name: &str, digest: &str) -> Res {
        let listed = self.files.iter().find(|f| f.path == name).ok_or_else(|| format!("{name} is not signed"))?;
        if digest != format!("sha256:{}", listed.sha256) {
            return Err(format!("{name} is not the file that was signed"));
        }
        Ok(())
    }
}

/// When the workflow `identity` signed what has `digest` (`sha256:<hex>`), by the times the logs give, each of which
/// must be in the few minutes its certificate is valid: an old signature stays old.
fn verify(digest: &str, signature: &[u8], identity: &str) -> Res<i64> {
    let bad = |e: String| format!("the signature is not {identity}'s: {e}");
    let bundle: Bundle = serde_json::from_slice(signature).map_err(|e| bad(e.to_string()))?;
    let hash = Sha256Hash::from_hex(digest.trim_start_matches("sha256:")).map_err(|e| bad(e.to_string()))?;
    let root = TrustedRoot::from_embedded(SigstoreInstance::PublicGood).map_err(|e| e.to_string())?;
    let verifier = Verifier::new(&root).map_err(|e| e.to_string())?;
    let r =
        verifier.verify(hash, &bundle, &VerificationPolicy::new(identity, ISSUER)).map_err(|e| bad(e.to_string()))?;
    r.verified_timestamps().iter().min().map(|t| t.as_second()).ok_or_else(|| bad("no time".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release of trailofbits/rfc8785.py, signed by its workflow in March 2024 (sigstore's own test data).
    const SIGNATURE: &[u8] = include_bytes!("../tests/data/rfc8785-0.1.2.sigstore.json");
    const DIGEST: &str = "sha256:c4e92e9ecc828bef2aa7dba1de8ac983511f7532a0df11c770d39099a25cf201";
    const WORKFLOW: &str = "https://github.com/trailofbits/rfc8785.py/.github/workflows/release.yml@refs/tags/v0.1.2";

    #[test]
    fn a_workflows_signature() {
        assert_eq!(verify(DIGEST, SIGNATURE, WORKFLOW), Ok(1710888076));
        let refused = |digest: &str, signature: &[u8], identity: &str| {
            let e = verify(digest, signature, identity).unwrap_err();
            assert!(e.starts_with("the signature is not "), "{e}");
        };
        refused(&oci::digest(b"another"), SIGNATURE, WORKFLOW);
        refused(DIGEST, SIGNATURE, &WORKFLOW.replace("v0.1.2", "v0.1.3"));
        refused(DIGEST, SIGNATURE, &WORKFLOW.to_uppercase());
        refused(DIGEST, SIGNATURE, "");
        refused(DIGEST, b"{}", WORKFLOW);
        // Each byte of the signature and of the certificate counts.
        let mut v: serde_json::Value = serde_json::from_slice(SIGNATURE).unwrap();
        let s = v["messageSignature"]["signature"].as_str().unwrap().replacen('M', "N", 1);
        v["messageSignature"]["signature"] = s.into();
        refused(DIGEST, v.to_string().as_bytes(), WORKFLOW);
    }

    #[test]
    fn the_files_signed() {
        let s =
            Signer::read("ghcr.io/a/platform:latest https://github.com/a/b/.github/workflows/c.yml@refs/heads/main\n")
                .unwrap();
        assert_eq!(s.identity, "https://github.com/a/b/.github/workflows/c.yml@refs/heads/main");
        assert_eq!(Signer::read("ghcr.io/a/platform:latest\n"), None);
        let kernel = oci::digest(b"kernel");
        let lines = format!("{}  vmlinuz\n", &kernel[7..]);
        let sums = format!("{HEADER}{}\n{lines}", s.image);
        let signed = s.listed(sums.as_bytes(), 7).unwrap();
        assert_eq!(signed.time, 7);
        assert_eq!(signed.check("vmlinuz", &oci::digest(b"kernel")), Ok(()));
        assert_eq!(
            signed.check("vmlinuz", &oci::digest(b"other")),
            Err("vmlinuz is not the file that was signed".into())
        );
        assert_eq!(signed.check("esp", ""), Err("esp is not signed".into()));
        // Another artifact's, and another list the same workflow signs.
        for other in [format!("{HEADER}ghcr.io/a/other:latest\n{lines}"), lines] {
            assert!(s.listed(other.as_bytes(), 7).unwrap_err().starts_with("SHA256SUMS is not of "));
        }
    }
}
