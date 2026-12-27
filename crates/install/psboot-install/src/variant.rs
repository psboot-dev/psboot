//! Which of a platform's kernel bundles ([`crate::platform::Platform::kernel_variants`]) an image gets: each has a
//! condition, words with commas between them that all fit. `CONFIG_<name>`: the image's own kernel sets it. An ID of
//! os-release's (`arch`, `fedora:45`): the image is that distribution, or like it, with that VERSION_ID or one of its
//! minor versions.
use crate::Res;
use psboot_core::kernel_bundle::configs;
use psboot_core::rooted::real;
use psboot_core::uki::osrel;
use psboot_formats::kernel_bundle::native_in;
use std::fs;
use std::path::Path;

const CONFIG: &str = "CONFIG_";

/// An image as the conditions know it.
#[derive(Default)]
pub struct Os {
    pub configs: Vec<String>,
    ids: Vec<String>,
    version: String,
}

impl Os {
    pub fn of(tree: &Path) -> Os {
        let read = |f: &&str| fs::read_to_string(real(tree, f).ok()?).ok();
        let release = ["etc/os-release", "usr/lib/os-release"].iter().find_map(read).unwrap_or_default();
        let configs = configs(tree, None).iter().filter_map(|c| fs::read_to_string(c).ok()).collect();
        Os { configs, ..Os::named(&release) }
    }

    fn named(release: &str) -> Os {
        let key = |k| osrel(release, k).unwrap_or_default();
        let ids = [key("ID")].into_iter().chain(key("ID_LIKE").split_whitespace()).map(String::from).collect();
        Os { configs: vec![], ids, version: key("VERSION_ID").into() }
    }

    fn fits(&self, word: &str) -> bool {
        if word.starts_with(CONFIG) {
            return native_in(&self.configs, &[word.to_string()]) == Some(true);
        }
        let (id, version) = word.split_once(':').map_or((word, None), |(i, v)| (i, Some(v)));
        let minor = |v| self.version.strip_prefix(v).is_some_and(|m| m.is_empty() || m.starts_with('.'));
        self.ids.iter().any(|i| i == id) && version.is_none_or(minor)
    }
}

/// Whether `condition` is one.
fn valid(condition: &str) -> bool {
    let name = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    condition.split(',').all(|w| w.split_once(':').map_or_else(|| name(w), |(i, v)| name(i) && name(v)))
}

/// The variants `text` names: (condition, artifact).
pub fn pairs(text: &str) -> Res<Vec<(String, String)>> {
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .chunks(2)
        .map(|c| match c {
            [condition, image] if valid(condition) => Ok((condition.to_string(), image.to_string())),
            _ => Err(format!("{}: not pairs of a condition and an artifact", words.join(" "))),
        })
        .collect()
}

/// The first of `variants` that fits `os`.
pub fn first(os: &Os, variants: &[(String, String)]) -> Option<String> {
    variants.iter().find(|(c, _)| c.split(',').all(|w| os.fits(w))).map(|(_, i)| i.clone())
}

/// The one of `variants` in place of `image`, a distribution's that `os` no longer is (another version, after its
/// upgrade), with the same symbols: a running system's own kernel, which would say them, is hidden by the bundle's.
/// None: `image` stays.
pub fn next(os: &Os, image: &str, variants: &[(String, String)]) -> Option<String> {
    let split = |c: &str| c.split(',').map(String::from).partition::<Vec<_>, _>(|w| w.starts_with(CONFIG));
    let of = |i: &str| variants.iter().filter(move |(_, v)| v == i).map(|(c, _)| split(c)).collect::<Vec<_>>();
    let is = |ids: &[String]| !ids.is_empty() && ids.iter().all(|w| os.fits(w));
    let had = of(image);
    if had.iter().any(|(_, ids)| ids.is_empty() || is(ids)) {
        return None;
    }
    let same = |c: &str| {
        let (symbols, ids) = split(c);
        is(&ids) && had.iter().any(|(s, _)| *s == symbols)
    };
    variants.iter().find(|(c, _)| same(c)).map(|(_, i)| i.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variants() -> Vec<(String, String)> {
        [
            ("CONFIG_OGC,fedora:45", "f45-ogc"),
            ("CONFIG_OGC,fedora:46", "f46-ogc"),
            ("CONFIG_OGC", "ogc"),
            ("fedora:45", "f45"),
            ("fedora:46", "f46"),
            ("rhel:10", "el10"),
            ("arch", "arch"),
        ]
        .map(|(c, i)| (c.to_string(), i.to_string()))
        .into()
    }

    const BAZZITE: &str = "ID=bazzite\nID_LIKE=\"fedora\"\nVERSION_ID=45\n";
    const ALMA: &str = "ID=\"almalinux\"\nID_LIKE=\"rhel centos fedora\"\nVERSION_ID=\"10.3\"\n";

    #[test]
    fn an_images_variant() {
        let of = |release: &str, config: &str| {
            first(&Os { configs: vec![config.into()], ..Os::named(release) }, &variants()).unwrap_or_default()
        };
        assert_eq!(of(BAZZITE, "CONFIG_OGC=y\n"), "f45-ogc");
        assert_eq!(of(BAZZITE, "# CONFIG_OGC is not set\n"), "f45");
        assert_eq!(of("ID=fedora\nVERSION_ID=47\n", "CONFIG_OGC=y\n"), "ogc");
        assert_eq!(of("ID=fedora\nVERSION_ID=47\n", ""), "");
        assert_eq!(of(ALMA, ""), "el10");
        assert_eq!(of("ID=rhel\nVERSION_ID=100\n", ""), "");
        assert_eq!(of("ID=cachyos\nID_LIKE=arch\n", ""), "arch");
        assert_eq!(of("", ""), "");
    }

    #[test]
    fn after_an_upgrade() {
        let of = |version: &str, image: &str| {
            next(&Os::named(&format!("ID=fedora\nVERSION_ID={version}\n")), image, &variants())
        };
        assert_eq!(of("46", "f45").as_deref(), Some("f46"));
        assert_eq!(of("46", "f45-ogc").as_deref(), Some("f46-ogc"));
        // Its own still, none for the new version, and those that are no distribution's.
        for (version, image) in [("45", "f45"), ("47", "f45"), ("46", "ogc"), ("46", "platform")] {
            assert_eq!(of(version, image), None, "{version} {image}");
        }
    }

    #[test]
    fn conditions() {
        assert!(["CONFIG_X", "arch", "ubuntu:26.04", "CONFIG_X,fedora:45"].into_iter().all(valid));
        assert!(!["", "fedora:", ":45", "CONFIG_X,", "ghcr.io/a/b:latest"].into_iter().any(valid));
    }
}
