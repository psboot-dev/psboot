// BUILT: certificates are checked as of then at least, for machines whose clock is not set.
#[path = "../build.rs"]
mod plugin;

fn main() {
    plugin::main();
    let now = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|s| s.parse().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
    });
    println!("cargo:rustc-env=BUILT={now}");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
}
