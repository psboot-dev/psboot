//! sets/, the sets that come with psboot-build, as a table of their files' paths, modes and bytes; bundle/, what a
//! kernel bundle's archive has of psboot's own, as one of paths, st_modes and bytes (a link's target); and so
//! psbootctl's units, for a bundle with it.
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::{env, fs};

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn walk(dir: &Path, rel: &str, rows: &mut String) {
    for n in names(dir) {
        let (p, rel) = (dir.join(&n), format!("{rel}{n}"));
        if p.is_dir() {
            walk(&p, &format!("{rel}/"), rows);
        } else {
            let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            rows.push_str(&format!("({rel:?}, {mode:#o}, include_bytes!({p:?}) as &[u8]),\n"));
        }
    }
}

/// Directories too, and links as links; with the modes git keeps, whatever the checkout's umask.
fn walk_all(dir: &Path, rel: &str, rows: &mut String) {
    for n in names(dir) {
        let (p, rel) = (dir.join(&n), format!("{rel}{n}"));
        if p.is_symlink() {
            let to = fs::read_link(&p).unwrap().into_os_string().into_string().unwrap();
            rows.push_str(&format!("({rel:?}, 0o120777, {to:?}.as_bytes()),\n"));
        } else if p.is_dir() {
            rows.push_str(&format!("({rel:?}, 0o40755, &[]),\n"));
            walk_all(&p, &format!("{rel}/"), rows);
        } else {
            let x = fs::metadata(&p).unwrap().permissions().mode() & 0o111 != 0;
            let mode = if x { "0o100755" } else { "0o100644" };
            rows.push_str(&format!("({rel:?}, {mode}, include_bytes!({p:?}) as &[u8]),\n"));
        }
    }
}

const UNITS: &str = "../psbootctl/rootfs/usr/lib/systemd/system";

fn main() {
    let (dir, out) = (env::var("CARGO_MANIFEST_DIR").unwrap(), env::var("OUT_DIR").unwrap());
    let mut rows = String::new();
    walk(&Path::new(&dir).join("sets"), "", &mut rows);
    fs::write(Path::new(&out).join("sets.rs"), format!("&[\n{rows}]")).unwrap();
    let mut rows = String::new();
    walk_all(&Path::new(&dir).join("bundle"), "", &mut rows);
    fs::write(Path::new(&out).join("bundle.rs"), format!("&[\n{rows}]")).unwrap();
    let mut rows = String::new();
    walk_all(&Path::new(&dir).join(UNITS), "", &mut rows);
    fs::write(Path::new(&out).join("units.rs"), format!("&[\n{rows}]")).unwrap();
    for d in ["sets", "bundle", UNITS] {
        println!("cargo:rerun-if-changed={d}");
    }
}
