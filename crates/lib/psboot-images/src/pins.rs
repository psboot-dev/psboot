//! The artifacts this build's installers take, by digest: what the build's environment names, else pins/'s files, one
//! line each, which .github/workflows/installer-bump.yml keeps at the newest builds of build/runtime and
//! build/partitioner.

/// The installer runtime (docs/contracts.md, Method).
pub fn runtime() -> &'static str {
    pin(option_env!("PSBOOT_INSTALL_RUNTIME"), include_str!("pins/runtime.pin"))
}

/// The partitioning tool.
pub fn partitioner() -> &'static str {
    pin(option_env!("PSBOOT_INSTALL_PARTITIONER"), include_str!("pins/partitioner.pin"))
}

fn pin(named: Option<&'static str>, file: &'static str) -> &'static str {
    named.filter(|n| !n.is_empty()).unwrap_or(file).trim()
}

#[cfg(test)]
mod tests {
    #[test]
    fn by_digest() {
        for p in [super::runtime(), super::partitioner()] {
            let digest = crate::registry::Reference::parse(p).unwrap().digest.unwrap();
            assert!(crate::oci::sha256(&digest).is_ok(), "{p}");
        }
    }
}
