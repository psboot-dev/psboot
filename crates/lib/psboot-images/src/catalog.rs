//! The image catalog of psboot 0.1, version 3: its installers kept it beside each image they stored, whose reference
//! only it says ([`crate::store::images`]).
use crate::oci;
use alloc::string::String;
use alloc::vec::Vec;
use psboot_json::Json;

/// What a catalog names, whatever the platform.
#[derive(Debug, Default, PartialEq)]
pub struct Catalog {
    /// Its images with a digest: (reference, digest).
    pub images: Vec<(String, String)>,
    /// Its runtimes' digests.
    pub runtimes: Vec<String>,
}

impl Catalog {
    pub fn parse(b: &[u8]) -> Result<Catalog, String> {
        let t = core::str::from_utf8(b).map_err(|_| "the catalog is not text")?;
        let j = Json::parse(t).ok_or("the catalog is not JSON")?;
        if j.num("version") != Some(3.0) {
            return Err("not a catalog of version 3".into());
        }
        let mut c = Catalog::default();
        for list in j.obj("platforms").into_iter().flat_map(|p| p.values()) {
            let releases = list.list("per_release").iter().flat_map(|p| p.list("releases"));
            for i in list.list("images").iter().chain(releases) {
                if let (Some(image), Some(digest)) =
                    (i.str("image"), i.str("digest").filter(|d| oci::sha256(d).is_ok()))
                {
                    c.images.push((image.into(), digest.into()));
                }
            }
            c.runtimes.extend(list.str("runtime").and_then(|r| r.split_once('@')).map(|(_, d)| d.into()));
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::ToString;

    #[test]
    fn reads_version_3() {
        let d = |c: char| format!("sha256:{}", c.to_string().repeat(64));
        let text = format!(
            r#"{{"version":3,"platforms":{{
  "asahi":{{"method":"bootc","images":[]}},
  "ps5":{{"method":"bootc","runtime":"o/runtime@{e}","boot_files":"o/x@{e}",
    "images":[{{"name":"bazzite","image":"o/bazzite:stable","tag":"stable","aliases":["latest"],"digest":"{a}"}},
              {{"name":"bluefin","image":"o/bluefin:lts","tag":"lts"}},
              {{"name":"aurora","image":"o/aurora:stable","tag":"stable","digest":null}}],
    "per_release":[{{"name":"kinoite","image":"o/kinoite:latest",
      "releases":[{{"tag":"42","image":"o/kinoite:42","digest":"{c}"}},{{"tag":"43","image":"o/kinoite:43","digest":"x"}}]}},
      {{"name":"cosmic","image":"o/cosmic:latest"}}]}}}}}}"#,
            a = d('a'),
            c = d('c'),
            e = d('e'),
        );
        let c = Catalog::parse(text.as_bytes()).unwrap();
        assert_eq!(c.images, [("o/bazzite:stable".into(), d('a')), ("o/kinoite:42".into(), d('c'))]);
        assert_eq!(c.runtimes, [d('e')]);
        let e = |t: &str| Catalog::parse(t.as_bytes()).unwrap_err();
        assert_eq!(e(&text.replace(r#""version":3"#, r#""version":2"#)), "not a catalog of version 3");
        assert_eq!(e("{"), "the catalog is not JSON");
        assert_eq!(Catalog::parse(b"\xff"), Err("the catalog is not text".into()));
        assert_eq!(Catalog::parse(br#"{"version":3}"#), Ok(Catalog::default()));
    }
}
