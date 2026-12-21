//! docs/contracts.md's tables against the code they state.
use psboot_formats::kernel_bundle;
use psboot_images::installer;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const DOC: &str = include_str!("../../../../docs/contracts.md");

/// The rows of the first table under `## <heading>`, each a list of its cells.
fn table(heading: &str) -> Vec<Vec<String>> {
    let start = DOC.find(&format!("\n## {heading}\n")).unwrap_or_else(|| panic!("no section {heading}"));
    let rows = DOC[start..].lines().skip_while(|l| !l.starts_with('|')).take_while(|l| l.starts_with('|'));
    let cells = |l: &str| l.replace("\\|", "\u{0}").split('|').map(|c| c.trim().replace('\u{0}', "|")).collect();
    let mut rows: Vec<Vec<String>> = rows.map(|l| cells(l.trim_matches('|'))).collect();
    rows.drain(..2.min(rows.len()));
    rows
}

/// The words in backticks in `cell`.
fn quoted(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

#[test]
fn the_kernel_bundles_files() {
    assert!(DOC.contains(&format!("`/var/{}/`", kernel_bundle::DIR)));
    let listed: Vec<String> = table("Kernel bundle, 1").iter().map(|r| r[0].trim_matches('`').to_string()).collect();
    for f in kernel_bundle::FILES.iter().chain([&kernel_bundle::ESP]) {
        assert!(listed.iter().any(|l| l == f), "{f} is not in the kernel bundle's table");
    }
}

#[test]
fn the_installer_protocols_paths_and_keys() {
    for p in [installer::CANCEL, installer::CONF, installer::LOG] {
        assert!(DOC.contains(p.trim_start_matches('/')), "{p}");
    }
    // Every key psboot_images::settings names, and no other.
    let source = include_str!("../../../lib/psboot-images/src/settings.rs");
    let mut keys: Vec<&str> = source
        .lines()
        .filter_map(|l| l.strip_prefix("pub const ")?.split_once(": &str = \"")?.1.strip_suffix("\";"))
        .collect();
    let start = DOC.find("| Key | Meaning |").unwrap();
    let rows = DOC[start..].lines().skip(2).take_while(|l| l.starts_with('|'));
    let mut listed: Vec<&str> = rows.flat_map(|l| quoted(l.split('|').nth(1).unwrap())).collect();
    keys.sort();
    listed.sort();
    assert_eq!(listed, keys);
}

#[test]
fn the_sets_and_their_programs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/psboot-build/sets");
    let mut sets = BTreeMap::new();
    for e in fs::read_dir(&dir).unwrap() {
        let e = e.unwrap();
        let set = fs::read_to_string(e.path().join("set")).unwrap();
        let programs: Vec<String> = set
            .lines()
            .map(|l| l.split('#').next().unwrap().split_whitespace().collect::<Vec<_>>())
            .filter_map(|w| match w[..] {
                ["bin" | "conf", var, to] => Some(format!("`{var}`: `{to}`")),
                _ => None,
            })
            .collect();
        sets.insert(format!("`{}`", e.file_name().to_string_lossy()), programs.join(", "));
    }
    let listed: BTreeMap<String, String> =
        table("psboot-build's sets, 1").into_iter().map(|r| (r[0].clone(), r[1].clone())).collect();
    assert_eq!(listed, sets);
}

#[test]
fn the_installer_protocols_lines() {
    let rows = table("Installer protocol, 1");
    for (what, line) in [("Step", installer::step("TEXT")), ("Warning", installer::warning("TEXT"))] {
        let row = rows.iter().find(|r| r[0] == what).unwrap_or_else(|| panic!("no row {what}"));
        assert!(row[1].starts_with(&format!("`<program>: {line}`")), "{what}: {}", row[1]);
    }
}
