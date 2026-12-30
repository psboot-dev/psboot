//! The bootc images an installer's menu names, so that no reference is typed for them: `image=REFERENCE SYSTEM` or
//! `image=REFERENCE SYSTEM / DESKTOP` lines, in the menu's order. A platform's own are in its installer's config
//! ([`crate::installer::CONF`]); without any, psboot's, for each architecture.
use crate::oci::ARCH;
use crate::registry::Reference;
use crate::settings::{IMAGE, all};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub image: String,
    /// What it is called where it stands alone: "Fedora (GNOME)".
    pub name: String,
    pub system: String,
    /// Empty: the system has nothing to pick from.
    pub desktop: String,
}

/// The desktop of an image with none.
const NO_DESKTOP: &str = "No desktop";

impl Known {
    /// `text` is a line's after the reference; empty: it is called by its reference.
    pub fn new(image: &str, text: &str) -> Known {
        let (system, desktop) = text.split_once(" / ").unwrap_or((text, ""));
        let (system, desktop) = (system.trim().to_string(), desktop.trim().to_string());
        let system = if system.is_empty() { name(image) } else { system };
        let name = match desktop.as_str() {
            "" => system.clone(),
            NO_DESKTOP => alloc::format!("{system} without a desktop"),
            d => alloc::format!("{system} ({d})"),
        };
        Known { image: image.into(), name, system, desktop }
    }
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
        Some(Known::new(&image, own))
    };
    all(conf, IMAGE).filter_map(line).collect()
}

/// What `image` is called where nothing names it: its repository's last part, and its tag unless it is `latest`.
fn name(image: &str) -> String {
    let Ok(r) = Reference::parse(image) else { return image.into() };
    let last = r.repository.rsplit('/').next().unwrap_or_default();
    match r.tag.as_deref() {
        None | Some("latest") => last.into(),
        Some(t) => alloc::format!("{last} {t}"),
    }
}

/// `image`'s name in `known`, else what its reference gives.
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
                assert!(text.contains(&alloc::format!("image={} {} / {}\n", k.image, k.system, k.desktop)), "{k:?}");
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
        assert_eq!(super::named(&read(conf), "ghcr.io/o/a:1"), "The A image");
        assert_eq!(super::named(&read(conf), "ghcr.io/o/a:2"), "a 2");
        let named = |text| Known::new("quay.io/o/b:1", text);
        let split = |k: Known| (k.name, k.system, k.desktop);
        let want = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(split(named("Fedora / GNOME")), want("Fedora (GNOME)", "Fedora", "GNOME"));
        assert_eq!(split(named("Fedora / No desktop")), want("Fedora without a desktop", "Fedora", NO_DESKTOP));
        assert_eq!(split(named("My OS")), want("My OS", "My OS", ""));
        assert_eq!(split(named("")), want("b 1", "b 1", ""));
        let digest = alloc::format!("ghcr.io/o/a@sha256:{}", "a".repeat(64));
        assert_eq!(name(&digest), "a");
    }
}
