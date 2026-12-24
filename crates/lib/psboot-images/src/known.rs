//! The bootc images an installer's menu names, so that no reference is typed for them: `image=REFERENCE NAME` lines,
//! in the menu's order. A platform's own are in its installer's config ([`crate::installer::CONF`]); without any,
//! psboot's, for each architecture.
use crate::oci::ARCH;
use crate::registry::Reference;
use crate::settings::{IMAGE, all};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub image: String,
    pub name: String,
}

/// psboot's own for this machine.
pub fn builtin() -> Vec<Known> {
    of_arch(ARCH)
}

fn of_arch(arch: &str) -> Vec<Known> {
    read(match arch {
        "amd64" => include_str!("known/amd64.conf"),
        "arm64" => include_str!("known/arm64.conf"),
        _ => "",
    })
}

/// `conf`'s; a line whose reference cannot be read is left out, and one without a name is called by its reference.
pub fn read(conf: &str) -> Vec<Known> {
    let line = |v: &str| {
        let (image, own) = v.split_once(' ').unwrap_or((v, ""));
        let image = Reference::parse(image).ok()?.to_string();
        let own = own.trim();
        Some(Known { name: if own.is_empty() { name(&image) } else { own.into() }, image })
    };
    all(conf, IMAGE).filter_map(line).collect()
}

/// What `image` is called where nothing names it: its repository's last part, and its tag unless it is `latest`.
pub fn name(image: &str) -> String {
    let Ok(r) = Reference::parse(image) else { return image.into() };
    let last = r.repository.rsplit('/').next().unwrap_or_default();
    match r.tag.as_deref() {
        None | Some("latest") => last.into(),
        Some(t) => alloc::format!("{last} {t}"),
    }
}

/// `image`'s name in `known`, else [`name`].
pub fn named(known: &[Known], image: &str) -> String {
    known.iter().find(|k| k.image == image).map_or_else(|| name(image), |k| k.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_ones() {
        for (arch, text) in [("amd64", include_str!("known/amd64.conf")), ("arm64", include_str!("known/arm64.conf"))] {
            let known = of_arch(arch);
            assert_eq!(known.len(), text.lines().count(), "{arch}");
            for (n, k) in known.iter().enumerate() {
                assert!(text.contains(&alloc::format!("image={} {}\n", k.image, k.name)), "{k:?}");
                assert!(known[..n].iter().all(|o| o.image != k.image && o.name != k.name), "{k:?}");
            }
        }
        assert!(of_arch("riscv64").is_empty());
    }

    #[test]
    fn a_platforms_own() {
        let conf = "update=https://o/\nimage=ghcr.io/o/a:1 The A image\nimage=quay.io/o/b\nimage=\nimage=Bad//x B\n";
        let got: Vec<(String, String)> = read(conf).into_iter().map(|k| (k.image, k.name)).collect();
        let want = [("ghcr.io/o/a:1", "The A image"), ("quay.io/o/b:latest", "b")];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(named(&read(conf), "ghcr.io/o/a:1"), "The A image");
        assert_eq!(named(&read(conf), "ghcr.io/o/a:2"), "a 2");
        let digest = alloc::format!("ghcr.io/o/a@sha256:{}", "a".repeat(64));
        assert_eq!(name(&digest), "a");
    }
}
