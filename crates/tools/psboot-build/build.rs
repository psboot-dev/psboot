//! sets/, the sets that come with psboot-build, and psbootctl's units, each as a table.
use std::path::Path;
use std::{env, fs};

#[path = "src/table.rs"]
mod table;

fn main() {
    let (dir, out) = (env::var("CARGO_MANIFEST_DIR").unwrap(), env::var("OUT_DIR").unwrap());
    for (from, to) in [("sets", "sets.rs"), ("../psbootctl/rootfs/usr/lib/systemd/system", "units.rs")] {
        fs::write(Path::new(&out).join(to), table::table(&Path::new(&dir).join(from))).unwrap();
        println!("cargo:rerun-if-changed={from}");
    }
}
