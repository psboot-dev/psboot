//! Secure Boot keys of loader/keys/: what psboot-stub and psboot's Linux both write and say of them.
use alloc::format;
use alloc::string::String;

/// A variable a directory of keys has a `<name>.auth` for.
pub struct Var {
    pub name: &'static str,
    /// Whether a directory without it is no set of keys.
    pub needed: bool,
    /// Whether it is the image security database's, not a global variable.
    pub security_db: bool,
}

/// In the order they are written: PK ends setup mode.
pub static VARS: [Var; 4] = [
    Var { name: "db", needed: true, security_db: true },
    Var { name: "dbx", needed: false, security_db: true },
    Var { name: "KEK", needed: true, security_db: false },
    Var { name: "PK", needed: true, security_db: false },
];

pub const RISK: &str = "Enrolling custom Secure Boot keys might leave this machine unable to start.";
pub const NOT_ENROLLED: &str = "Secure Boot keys not enrolled";
pub const STOPPED: &str = "not enrolling them";

pub fn title(name: &str) -> String {
    format!("Enroll Secure Boot keys: {name}")
}

/// What is under [`title`] while the forced enrolment waits.
pub fn waits(left: u64) -> String {
    format!("{RISK}\n\nIn {left} s. Any key stops it.")
}

/// Whether a `.auth` file has no signature: after the time, a certificate of no more than its header.
pub fn unsigned(auth: &[u8]) -> bool {
    auth.get(16..20).is_some_and(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) <= 24)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_certificate_of_its_header_alone_is_no_signature() {
        let auth = |size: u32| [&[0; 16][..], &size.to_le_bytes(), &[0; 20]].concat();
        assert!(unsigned(&auth(24)));
        assert!(!unsigned(&auth(1200)));
        assert!(!unsigned(&[0; 19]));
    }
}
