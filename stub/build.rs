//! The firmware starts `psboot_stub` in main.rs, which calls std's own entry: rustc refuses that one's name there.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("uefi") {
        println!("cargo:rustc-link-arg-bins=/entry:psboot_stub");
        println!("cargo:rustc-link-arg-bins=/alternatename:std_entry=efi_main");
    }
}
