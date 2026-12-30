//! A directory as Rust text, for a build script to write and its crate to `include!`.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// `&[(path, st_mode, bytes)]` of what is in `dir`, by path: directories too, and links with their target as the bytes;
/// with the modes git keeps, whatever the checkout's umask.
pub fn table(dir: &Path) -> String {
    let mut rows = String::new();
    walk(dir, "", &mut rows);
    format!("&[\n{rows}]")
}

fn walk(dir: &Path, rel: &str, rows: &mut String) {
    let mut names: Vec<String> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    for n in names {
        let (p, rel) = (dir.join(&n), format!("{rel}{n}"));
        if p.is_symlink() {
            let to = fs::read_link(&p).unwrap().into_os_string().into_string().unwrap();
            rows.push_str(&format!("({rel:?}, 0o120777, {to:?}.as_bytes()),\n"));
        } else if p.is_dir() {
            rows.push_str(&format!("({rel:?}, 0o40755, &[]),\n"));
            walk(&p, &format!("{rel}/"), rows);
        } else {
            let x = fs::metadata(&p).unwrap().permissions().mode() & 0o111 != 0;
            let mode = if x { "0o100755" } else { "0o100644" };
            rows.push_str(&format!("({rel:?}, {mode}, include_bytes!({p:?}) as &[u8]),\n"));
        }
    }
}
