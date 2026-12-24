//! A UKI's sections.

/// The sections systemd-stub measures into PCR 11, in its order: its unified sections but .pcrsig; of the .dtbauto,
/// the one it picks; no .efifw, which it measures only once one is for the machine's hardware ID, as none is up to
/// its v261.
pub const MEASURED: [&str; 13] = [
    ".linux", ".osrel", ".cmdline", ".initrd", ".ucode", ".splash", ".dtb", ".uname", ".sbat", ".pcrpkey", ".profile",
    ".dtbauto", ".hwids",
];
