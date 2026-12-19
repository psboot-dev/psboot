/// What an entry of bootc's boots, from its options.
#[derive(Debug, PartialEq)]
pub enum Deployment {
    /// `ostree=`: a link, from the root, to ostree/deploy/<stateroot>/deploy/<checksum>.<serial>, whose
    /// origin file is beside it.
    Ostree(String),
    /// `composefs=` or `composefs.digest=v1-sha512-12:<digest>`: the image's verity digest; its state, and
    /// origin, are in state/deploy/<digest>/. A digest of another version is not bootc's.
    Composefs(String),
}

/// The only version of a composefs digest that bootc writes.
const DIGEST_VERSION: &str = "v1-sha512-12";

impl Deployment {
    pub fn of(options: &str) -> Option<Deployment> {
        options.split_whitespace().find_map(|a| match a.split_once('=')? {
            ("ostree", p) => Some(Deployment::Ostree(p.into())),
            ("composefs" | "composefs.digest", d) => match d.trim_start_matches('?').split_once(':') {
                None => Some(Deployment::Composefs(d.trim_start_matches('?').into())),
                Some((DIGEST_VERSION, d)) => Some(Deployment::Composefs(d.into())),
                Some(_) => None,
            },
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deployments() {
        let ostree = "root=LABEL=ps5root rw ostree=/ostree/boot.1/default/ab/0";
        assert_eq!(Deployment::of(ostree), Some(Deployment::Ostree("/ostree/boot.1/default/ab/0".into())));
        assert_eq!(Deployment::of("rw composefs=?c0ffee"), Some(Deployment::Composefs("c0ffee".into())));
        assert_eq!(Deployment::of("composefs.digest=c0ffee"), Some(Deployment::Composefs("c0ffee".into())));
        let v1 = Deployment::of("rw composefs.digest=?v1-sha512-12:c0ffee");
        assert_eq!(v1, Some(Deployment::Composefs("c0ffee".into())));
        assert_eq!(Deployment::of("root=x rw"), None);
        for other in ["composefs.digest=v2-sha512-12:c0ffee", "composefs=?v1-sha256-12:c0ffee", "composefs=:c0ffee"] {
            assert_eq!(Deployment::of(other), None, "{other}");
        }
    }
}
