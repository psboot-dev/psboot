//! `SHA256SUMS`: the files of a kernel bundle, as sha256sum writes them.
use crate::Res;

pub use psboot_formats::kernel_bundle::SUMS;
/// The most files it may list.
const FILES_MAX: usize = 256;
/// What a FAT name cannot have, besides `/`, `\` and control characters.
const NOT_FAT: &str = ":*?\"<>|";

/// A file `SHA256SUMS` lists: its path from the top of the artifact, its SHA-256 in lowercase hex.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub path: String,
    pub sha256: String,
}

/// sha256sum's lines (`<hex>  <path>`, or `<hex> *<path>`): a path with `./` first has it taken off; an absolute
/// one, one with an empty, `.` or `..` component, a backslash, or what FAT cannot name is refused, and so is the
/// whole list.
pub fn parse(text: &str) -> Res<Vec<Listed>> {
    let mut v: Vec<Listed> = vec![];
    for (n, l) in text.lines().enumerate() {
        let l = l.trim_end_matches('\r');
        if l.is_empty() {
            continue;
        }
        let at = |e: &str| format!("{SUMS}, line {}: {e}", n + 1);
        let (hex, rest) = l
            .split_at_checked(64)
            .filter(|(h, _)| h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| at("no SHA-256 first"))?;
        let path = rest
            .strip_prefix("  ")
            .or_else(|| rest.strip_prefix(" *"))
            .ok_or_else(|| at("no path after the SHA-256"))?;
        let path = path.strip_prefix("./").unwrap_or(path);
        path_ok(path).map_err(|e| at(&format!("{path}: {e}")))?;
        let key = path.to_lowercase();
        for o in &v {
            let other = o.path.to_lowercase();
            if other == key {
                return Err(at(&format!("{path} is listed twice")));
            }
            if key.starts_with(&format!("{other}/")) || other.starts_with(&format!("{key}/")) {
                return Err(at(&format!("{path} and {} are a file and a directory of it", o.path)));
            }
        }
        if v.len() == FILES_MAX {
            return Err(format!("{SUMS}: more than {FILES_MAX} files"));
        }
        v.push(Listed { path: path.into(), sha256: hex.to_ascii_lowercase() });
    }
    if v.is_empty() {
        return Err(format!("{SUMS} lists no file"));
    }
    Ok(v)
}

/// Why `path` is no path to write under a directory, an ESP's too, if it is not.
fn path_ok(path: &str) -> Res {
    if path.starts_with('/') {
        return Err("an absolute path".into());
    }
    if path.contains('\\') {
        return Err("a backslash".into());
    }
    if path.chars().any(|c| c.is_control() || NOT_FAT.contains(c)) {
        return Err("a character FAT has in no name".into());
    }
    for c in path.split('/') {
        match c {
            "" => return Err("an empty component".into()),
            "." | ".." => return Err(format!("a {c} component")),
            // FAT drops them.
            c if c.ends_with(['.', ' ']) => return Err(format!("{c} ends with a dot or a space")),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_as_sha256sum_writes_it() {
        let a = "a".repeat(64);
        let text = format!(
            "{a}  EFI/BOOT/BOOTAA64.EFI\r\n{}  ./m1n1/boot.bin\n\n{} *psboot/plugins/wifi.psb\n",
            "B".repeat(64),
            "c".repeat(64)
        );
        let l = parse(&text).unwrap();
        let got: Vec<(&str, &str)> = l.iter().map(|l| (l.path.as_str(), l.sha256.as_str())).collect();
        let (b, c) = ("b".repeat(64), "c".repeat(64));
        assert_eq!(
            got,
            [("EFI/BOOT/BOOTAA64.EFI", a.as_str()), ("m1n1/boot.bin", &b), ("psboot/plugins/wifi.psb", &c)]
        );
    }

    #[test]
    fn a_list_with_a_bad_line_is_refused() {
        let a = "a".repeat(64);
        let bad = |path: &str| parse(&format!("{a}  ok\n{a}  {path}\n")).unwrap_err();
        for (path, why) in [
            ("/EFI/BOOT/x.efi", "an absolute path"),
            ("EFI\\BOOT\\x.efi", "a backslash"),
            ("EFI//x.efi", "an empty component"),
            ("EFI/", "an empty component"),
            ("", "an empty component"),
            ("EFI/../x", "a .. component"),
            ("./.", "a . component"),
            ("EFI/./x", "a . component"),
            ("a:b", "a character FAT has in no name"),
            ("a\tb", "a character FAT has in no name"),
            ("EFI./x", "EFI. ends with a dot or a space"),
        ] {
            assert_eq!(bad(path), format!("SHA256SUMS, line 2: {}: {why}", path.strip_prefix("./").unwrap_or(path)));
        }
        assert_eq!(bad("OK"), "SHA256SUMS, line 2: OK is listed twice");
        assert_eq!(bad("ok/x"), "SHA256SUMS, line 2: ok/x and ok are a file and a directory of it");
        let short = parse(&format!("{}  x\n", "a".repeat(63))).unwrap_err();
        assert_eq!(short, "SHA256SUMS, line 1: no SHA-256 first");
        assert_eq!(parse(&format!("{}  x\n", "g".repeat(64))).unwrap_err(), "SHA256SUMS, line 1: no SHA-256 first");
        assert_eq!(parse(&format!("{a} x\n")).unwrap_err(), "SHA256SUMS, line 1: no path after the SHA-256");
        assert_eq!(parse(&format!("\\{a}  x\\\\y\n")).unwrap_err(), "SHA256SUMS, line 1: no SHA-256 first");
        assert_eq!(parse("\n").unwrap_err(), "SHA256SUMS lists no file");
        let many = |n: usize| (0..n).map(|n| format!("{a}  f{n}\n")).collect::<String>();
        assert_eq!(parse(&many(FILES_MAX + 1)).unwrap_err(), format!("SHA256SUMS: more than {FILES_MAX} files"));
        assert_eq!(parse(&many(FILES_MAX)).unwrap().len(), FILES_MAX);
    }
}
