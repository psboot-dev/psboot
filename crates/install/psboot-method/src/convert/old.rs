//! The old install: its default deployment, its /var, its image and the kernel arguments that were added to it.
use super::err;
use crate::bootc::{Backend, image_ref};
use crate::sys::{Res, log, with_mounted_as};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The old install's default deployment.
pub(super) struct Old {
    /// Relative to its root: ostree/deploy/<stateroot>/deploy/<checksum>.<serial>, or state/deploy/<id>.
    pub(super) deploy: PathBuf,
    /// Its /var, relative to its root.
    pub(super) var: PathBuf,
    pub(super) image: Option<String>,
    pub(super) options: String,
    pub(super) packages: String,
    /// The kernel arguments that were added to it ([`added_args`]), or why they cannot be told.
    pub(super) added: Res<Vec<String>>,
}

pub(super) fn old_install(root: &Path, b: Backend, entries: &[Entry]) -> Res<Old> {
    match b {
        Backend::Ostree => ostree_install(root),
        Backend::Composefs => composefs_install(root, entries),
    }
}

/// A composefs boot entry on the ESP: its sort-key, and the deployment its options name.
pub(super) type Entry = (Option<String>, String);

/// The deployment a composefs entry's options name, as state/deploy has it: `composefs=<id>` or
/// `composefs.digest=<algorithm>:<id>`.
fn composefs_id(options: &str) -> Option<String> {
    options.split_whitespace().find_map(|a| match a.split_once('=')? {
        ("composefs" | "composefs.digest", d) => d.trim_start_matches('?').rsplit(':').next().map(String::from),
        _ => None,
    })
}

/// The composefs entries in `dir`, an ESP's loader/entries.
fn composefs_entries(dir: &Path) -> Vec<Entry> {
    let mut v = vec![];
    let files = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    for f in files.filter(|f| f.extension().is_some_and(|x| x == "conf")) {
        let text = fs::read_to_string(f).unwrap_or_default();
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
        if let Some(id) = field("options ").as_deref().and_then(composefs_id) {
            v.push((field("sort-key "), id));
        }
    }
    v
}

/// The composefs entries on `esp`, which say which deployment is started by default.
pub(super) fn esp_entries(esp: &str) -> Vec<Entry> {
    let mut v = vec![];
    let read = with_mounted_as(esp, &["-o", "ro"], |m| {
        v = composefs_entries(&m.join("loader/entries"));
        Ok(())
    });
    if read.is_err() || v.is_empty() {
        log(&format!("{esp}: no composefs boot entry read there: the old install's newest deployment is taken"));
    }
    v
}

/// Picks the deployment that the loader starts by default from `deployments`, state/deploy's directories with the
/// time each was made. The loader's first entry is the one with the lowest sort-key, and an entry with a sort-key
/// comes before one without. A deployment that no entry names (an upgrade not started yet) is not picked. Among
/// equals, and when no entry names any deployment, the newest is picked.
fn default_deployment(mut deployments: Vec<(String, SystemTime)>, entries: &[Entry]) -> Option<String> {
    let rank = |id: &str| entries.iter().filter(|e| e.1 == id).map(|e| (e.0.is_none(), e.0.as_deref())).min();
    if deployments.iter().any(|d| rank(&d.0).is_some()) {
        deployments.retain(|d| rank(&d.0).is_some());
    }
    deployments.into_iter().min_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then(b.1.cmp(&a.1))).map(|d| d.0)
}

/// The highest version BLS entry's deployment, as ostree boots by default.
fn ostree_install(root: &Path) -> Res<Old> {
    let dir = root.join("boot/loader/entries");
    let mut best: Option<(u64, String)> = None;
    for e in fs::read_dir(&dir).map_err(err(&dir))?.flatten() {
        let text = fs::read_to_string(e.path()).unwrap_or_default();
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
        let (Some(v), Some(o)) = (field("version "), field("options ")) else { continue };
        let v = v.parse().unwrap_or(0);
        if best.as_ref().is_none_or(|b| v > b.0) {
            best = Some((v, o));
        }
    }
    let options = best.ok_or_else(|| format!("no ostree boot entries in {}", dir.display()))?.1;
    let link = options
        .split_whitespace()
        .find_map(|a| a.strip_prefix("ostree="))
        .ok_or_else(|| format!("no ostree= in the default entry: {options}"))?;
    let root = fs::canonicalize(root).map_err(err(root))?;
    let at = root.join(link.trim_start_matches('/'));
    let deploy = fs::canonicalize(&at).map_err(err(&at))?;
    let deploy = deploy.strip_prefix(&root).map_err(|_| format!("{link} leads out of the root"))?.to_path_buf();
    let stateroot = match deploy.iter().map(|c| c.to_string_lossy()).collect::<Vec<_>>()[..] {
        [ref o, ref d, ref s, ref d2, _] if o == "ostree" && d == "deploy" && d2 == "deploy" => s.to_string(),
        _ => return Err(format!("{} is not an ostree deployment", deploy.display())),
    };
    let mut o = root.join(&deploy).into_os_string();
    o.push(".origin");
    let origin = fs::read_to_string(&o).unwrap_or_default();
    let packages = origin
        .lines()
        .filter(|l| l.starts_with("requested=") || l.starts_with("remove=") || l.starts_with("override-"))
        .collect::<Vec<_>>()
        .join(" ");
    let var = Path::new("ostree/deploy").join(stateroot).join("var");
    let added = image_args(&root.join(&deploy)).and_then(|image| added_args(&options, &image));
    Ok(Old { deploy, var, image: image_ref(&origin), options, packages, added })
}

/// The strings of the TOML array `key = [...]` in `t`. There are none when `t` has no such key. It is an error when
/// the value is not an array of plain strings, because this reader leaves strings with escapes to bootc.
fn toml_strings(t: &str, key: &str) -> Res<Vec<String>> {
    let Some(at) = t.lines().position(|l| l.split('=').next().is_some_and(|k| k.trim() == key)) else {
        return Ok(vec![]);
    };
    let rest = t.lines().skip(at).collect::<Vec<_>>().join("\n");
    let bad = || format!("{key} is not an array of plain strings");
    let array = rest.split_once('=').and_then(|(_, v)| v.trim_start().strip_prefix('[')).ok_or_else(bad)?;
    let (mut c, mut out) = (array.chars(), vec![]);
    loop {
        match c.next().ok_or_else(bad)? {
            ']' => return Ok(out),
            '#' => drop(c.by_ref().find(|&x| x == '\n')),
            q @ ('"' | '\'') => {
                let s: String = c.by_ref().take_while(|&x| x != q).collect();
                if q == '"' && s.contains('\\') {
                    return Err(bad());
                }
                out.push(s);
            }
            x if x == ',' || x.is_whitespace() => {}
            _ => return Err(bad()),
        }
    }
}

/// The kernel arguments the image of the deployment at `dep` sets on this machine: its kargs.d's and its install
/// configuration's.
fn image_args(dep: &Path) -> Res<Vec<String>> {
    if !dep.join("usr/lib").is_dir() {
        return Err(format!("{} has no /usr/lib to read its image's from", dep.display()));
    }
    let mut args = vec![];
    for dir in ["usr/lib/bootc/kargs.d", "usr/lib/bootc/install"] {
        let files = fs::read_dir(dep.join(dir)).into_iter().flatten().flatten().map(|e| e.path());
        for f in files.filter(|f| f.extension().is_some_and(|x| x == "toml")) {
            let t = fs::read_to_string(&f).map_err(err(&f))?;
            let read = |key| toml_strings(&t, key).map_err(|e| format!("{}: {e}", f.display()));
            let arches = read("match-architectures")?;
            if arches.is_empty() || arches.iter().any(|a| a == std::env::consts::ARCH) {
                args.extend(read("kargs")?);
            }
        }
    }
    Ok(args)
}

/// The arguments in `options`, the old install's default entry's, that neither the install set (the root, how it is
/// mounted, ostree's deployment, where its ESP is mounted) nor `image`, its image's arguments, has. They were added by
/// hand or by a tool of the system's.
fn added_args(options: &str, image: &[String]) -> Res<Vec<String>> {
    if options.contains(['"', '\'']) {
        return Err("one of its arguments is quoted".into());
    }
    let esp = |a: &str| {
        let at = a.strip_prefix("systemd.mount-extra=").and_then(|m| m.split(':').nth(1));
        at.is_some_and(|at| at == "/boot" || at == "/boot/efi")
    };
    let installs = |a: &str| a == "rw" || esp(a) || ["root=", "rootflags=", "ostree="].iter().any(|p| a.starts_with(p));
    let mut added: Vec<String> = vec![];
    for a in options.split_whitespace().filter(|a| !installs(a) && !image.iter().any(|i| i == a)) {
        if !added.iter().any(|x| x == a) {
            added.push(a.into());
        }
    }
    Ok(added)
}

/// The deployment in state/deploy that `entries`, the ESP's, start by default ([`default_deployment`]).
fn composefs_install(root: &Path, entries: &[Entry]) -> Res<Old> {
    let dir = root.join("state/deploy");
    let mut all = vec![];
    for e in fs::read_dir(&dir).map_err(err(&dir))?.flatten().filter(|e| e.path().is_dir()) {
        let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        all.push((e.file_name().to_string_lossy().into_owned(), t));
    }
    let id = default_deployment(all, entries).ok_or_else(|| format!("no deployment in {}", dir.display()))?;
    let deploy = Path::new("state/deploy").join(&id);
    let origin = fs::read_to_string(root.join(&deploy).join(format!("{id}.origin"))).unwrap_or_default();
    // composefs writes the origin as `key = value`.
    let origin: String = origin
        .lines()
        .map(|l| match l.split_once('=') {
            Some((k, v)) => format!("{}={}\n", k.trim(), v.trim()),
            None => format!("{l}\n"),
        })
        .collect();
    let var = PathBuf::from("state/os/default/var");
    // Its image's own arguments are in the image, which is not mounted here.
    let added = Err("a composefs install's cannot be told from its image's here".into());
    Ok(Old { deploy, var, image: image_ref(&origin), options: String::new(), packages: String::new(), added })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composefs_default() {
        let at = |s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s);
        let deployments = || vec![("staged".to_string(), at(30)), ("old".into(), at(10)), ("new".into(), at(20))];
        let e = |key: Option<&str>, id: &str| (key.map(String::from), id.to_string());
        let default = |entries: &[Entry]| default_deployment(deployments(), entries);
        // An upgrade that was not started yet is the newest directory, and no entry names it.
        assert_eq!(
            default(&[e(Some("bootc-fedora-1"), "old"), e(Some("bootc-fedora-0"), "new")]).as_deref(),
            Some("new")
        );
        assert_eq!(
            default(&[e(Some("bootc-fedora-0"), "old"), e(Some("bootc-fedora-1"), "new")]).as_deref(),
            Some("old")
        );
        assert_eq!(default(&[e(None, "new"), e(Some("z"), "old")]).as_deref(), Some("old"));
        assert_eq!(default(&[e(None, "old"), e(None, "new")]).as_deref(), Some("new"));
        assert_eq!(default(&[e(Some("a"), "gone")]).as_deref(), Some("staged"));
        assert_eq!(default(&[]).as_deref(), Some("staged"));
        assert_eq!(default_deployment(vec![], &[e(Some("a"), "gone")]), None);

        assert_eq!(composefs_id("root=UUID=1 rw composefs=ab quiet").as_deref(), Some("ab"));
        assert_eq!(composefs_id("composefs.digest=v1-sha512-12:fed").as_deref(), Some("fed"));
        assert_eq!(composefs_id("root=UUID=1 ostree=/ostree/boot.1/default/a/0"), None);
        let d = std::env::temp_dir().join(format!("psboot-method-entries-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a.conf"), "title A\nsort-key bootc-fedora-0\noptions root=UUID=1 rw composefs=ab\n").unwrap();
        fs::write(d.join("other.conf"), "title Other\noptions root=UUID=2\n").unwrap();
        fs::write(d.join("b.conf.bak"), "options composefs=cd\n").unwrap();
        assert_eq!(composefs_entries(&d), [e(Some("bootc-fedora-0"), "ab")]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn arguments_added_by_hand() {
        let s = |v: &[&str]| Ok(v.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        let t =
            "# Why.\nkargs = [\n    \"console=tty0\", # ]\n    'idle=halt',\n]\nmatch-architectures = [\"x86_64\"]\n";
        assert_eq!(toml_strings(t, "kargs"), s(&["console=tty0", "idle=halt"]));
        assert_eq!(toml_strings(t, "match-architectures"), s(&["x86_64"]));
        assert_eq!(toml_strings(t, "other"), s(&[]));
        for bad in ["kargs = [\"a\", \"b", "kargs = [\"a\"", "kargs = \"a\"", "kargs = [\"a\\\"b\"]", "kargs = [1]"] {
            assert_eq!(toml_strings(bad, "kargs"), Err("kargs is not an array of plain strings".into()), "{bad}");
        }

        let d = std::env::temp_dir().join(format!("psboot-method-kargs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        assert!(image_args(&d).is_err());
        fs::create_dir_all(d.join("usr/lib/bootc/kargs.d")).unwrap();
        fs::create_dir_all(d.join("usr/lib/bootc/install")).unwrap();
        assert_eq!(image_args(&d), s(&[]));
        fs::write(d.join("usr/lib/bootc/kargs.d/10-a.toml"), t.replace("x86_64", std::env::consts::ARCH)).unwrap();
        fs::write(d.join("usr/lib/bootc/kargs.d/20-b.toml"), "kargs = [\"z\"]\nmatch-architectures = [\"other\"]\n")
            .unwrap();
        fs::write(d.join("usr/lib/bootc/install/00-i.toml"), "[install]\nkargs = [\"nosmt\"]\n").unwrap();
        let image = image_args(&d).unwrap();
        assert_eq!(image, ["console=tty0", "idle=halt", "nosmt"]);
        fs::write(d.join("usr/lib/bootc/kargs.d/30-c.toml"), "kargs = [\"a\\tb\"]\n").unwrap();
        assert!(image_args(&d).unwrap_err().ends_with("30-c.toml: kargs is not an array of plain strings"));
        fs::remove_dir_all(&d).unwrap();

        let options = "root=UUID=1 rw rootflags=compress=zstd:1 console=tty0 idle=halt nosmt \
                       ostree=/ostree/boot.1/default/ab/0 mitigations=off quiet quiet";
        assert_eq!(added_args(options, &image), s(&["mitigations=off", "quiet"]));
        let esp = "systemd.mount-extra=UUID=AB-CD:/boot/efi:vfat:umask=0077 systemd.mount-extra=UUID=AB-CD:/boot:vfat";
        let home = "systemd.mount-extra=LABEL=h:/var/home:ext4";
        assert_eq!(added_args(&format!("root=UUID=1 {esp} {home}"), &image), s(&[home]));
        assert_eq!(added_args("root=UUID=1 rw console=tty0", &image), s(&[]));
        assert!(added_args("root=UUID=1 a=\"b c\"", &image).is_err());
    }
}
