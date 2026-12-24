//! The themes installed, the one picked, and where they are.
use crate::tree::screen::Loaded;
use psboot_core::option;
use psboot_rt::{SHARE, log};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};

/// The theme picked in the menu for this boot: `Some(None)` is psboot's own look.
static PICKED: Mutex<Option<Option<String>>> = Mutex::new(None);
/// How many times a theme was picked: a screen kept from before loads its theme again.
static PICKS: AtomicU32 = AtomicU32::new(0);

/// The most themes [`installed`] lists, and the most characters of a name [`shown`] shows.
pub const MAX: usize = 64;
const SHOWN_MAX: usize = 40;

/// The file an image names its theme in, when no `psboot.theme=` does.
pub const FILE: &str = "/etc/psboot/theme";

/// A theme in /usr/share/psboot/themes: its directory's name, and whether it is a BURG theme.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub name: String,
    pub burg: bool,
}

/// Whether `name` can name a theme: one path component, one word on the command line, not starting with `@`
/// (psboot's own, as `@default`).
pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('@')
        && name != "."
        && name != ".."
        && name.len() <= 255
        && !name.contains('/')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// `name` for the screen: without control characters, cut after a few words.
pub fn shown(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    match clean.char_indices().nth(SHOWN_MAX) {
        Some((i, _)) => format!("{}…", &clean[..i]),
        None => clean,
    }
}

/// The themes in /usr/share/psboot/themes.
pub fn installed() -> Vec<Installed> {
    installed_in(&Path::new("/").join(SHARE).join("themes"))
}

/// The themes in `dir`, by name, [`MAX`] at most: a directory with theme.toml, or a BURG theme's with a file
/// `theme`.
pub fn installed_in(dir: &Path) -> Vec<Installed> {
    let mut found: Vec<Installed> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok().filter(|n| name_ok(n))?;
            let d = dir.join(&name);
            if !fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir()) {
                return None;
            }
            let psboot = d.join("theme.toml").is_file();
            (psboot || d.join("theme").is_file()).then_some(Installed { name, burg: !psboot })
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found.truncate(MAX);
    found
}

/// Has the menu use theme `name` from now on, psboot's own look for `None`; a name that cannot be one is not taken.
pub fn pick(name: Option<&str>) {
    if name.is_some_and(|n| !name_ok(n)) {
        return;
    }
    *PICKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.map(String::from));
    PICKS.fetch_add(1, Ordering::Relaxed);
}

/// The theme the menu is to use: none for psboot's own look.
pub fn current() -> Option<String> {
    wanted()
}

pub(crate) fn picks() -> u32 {
    PICKS.load(Ordering::Relaxed)
}

/// The theme's name: the one picked in the menu, else the one the command line or /etc/psboot/theme gives.
pub(super) fn wanted() -> Option<String> {
    if let Some(p) = PICKED.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return p;
    }
    let given = option("theme");
    if let Some(name) = given.as_deref().filter(|n| !n.is_empty() && !n.starts_with('@') && !name_ok(n)) {
        static SAID: Once = Once::new();
        SAID.call_once(|| log!("psboot.theme={}: not a theme's name", shown(name)));
    }
    given.or_else(named_in_file).filter(|w| name_ok(w))
}

/// The name in [`FILE`], which is a word.
fn named_in_file() -> Option<String> {
    let mut s = String::new();
    fs::File::open(FILE).ok()?.take(4096).read_to_string(&mut s).ok()?;
    Some(s.trim().to_string())
}

pub(super) fn themes() -> PathBuf {
    Path::new("/").join(SHARE).join("themes")
}

/// What the theme in a directory is.
pub(super) enum Kind {
    /// psboot's: theme.toml's text.
    Toml(String),
    /// BURG's: no theme.toml, a file `theme`.
    Burg,
    /// Neither: why theme.toml could not be read.
    Neither(std::io::Error),
}

pub(super) fn kind(dir: &Path) -> Kind {
    let file = super::in_theme(dir, "theme.toml").map_err(std::io::Error::other);
    match file.and_then(|p| psboot_rt::read_text(p, super::TOML_MAX)) {
        Ok(t) => Kind::Toml(t),
        Err(_) if dir.join("theme").is_file() => Kind::Burg,
        Err(e) => Kind::Neither(e),
    }
}

/// The BURG theme [`Theme::load`] would take, for the text menu; none for any other theme.
pub(crate) fn burg_named() -> Option<Arc<Loaded>> {
    let want = wanted()?;
    let themes = themes();
    if !matches!(kind(&themes.join(&want)), Kind::Burg) {
        return None;
    }
    Loaded::get(&themes, &want)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for good in ["dark", "Metro.v2", "a=b", "ünï", "a@b"] {
            assert!(name_ok(good), "{good}");
        }
        for bad in ["", ".", "..", "a/b", "/", "two words", "tab\there", "nl\n", "bell\x07", &"x".repeat(256)] {
            assert!(!name_ok(bad), "{bad:?}");
        }
        assert!(!name_ok("@default") && !name_ok("@x"));
        assert_eq!(shown("a\x1b[2Jb"), "a[2Jb");
        assert_eq!(shown(&"y".repeat(50)), format!("{}…", "y".repeat(40)));
        // Not taken: the theme does not change.
        let before = picks();
        pick(Some("../etc"));
        assert_eq!(picks(), before);
    }

    #[test]
    fn installed_themes() {
        let dir = std::env::temp_dir().join(format!("psboot-themes-{}", std::process::id()));
        for d in ["zeta", "alpha", "burg", "fonts", "bad name", "both"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::write(dir.join("zeta/theme.toml"), "").unwrap();
        fs::write(dir.join("alpha/theme.toml"), "").unwrap();
        fs::write(dir.join("burg/theme"), "").unwrap();
        fs::write(dir.join("both/theme"), "").unwrap();
        fs::write(dir.join("both/theme.toml"), "").unwrap();
        fs::write(dir.join("bad name/theme.toml"), "").unwrap();
        fs::write(dir.join("stray"), "").unwrap();
        fs::write(dir.join("theme.toml"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("alpha"), dir.join("link")).unwrap();
        let it = |name: &str, burg| Installed { name: name.into(), burg };
        assert_eq!(installed_in(&dir), [it("alpha", false), it("both", false), it("burg", true), it("zeta", false)]);
        for n in 0..70 {
            fs::create_dir_all(dir.join(format!("t{n:02}"))).unwrap();
            fs::write(dir.join(format!("t{n:02}/theme.toml")), "").unwrap();
        }
        let all = installed_in(&dir);
        assert_eq!((all.len(), all[63].name.as_str()), (MAX, "t60"));
        fs::remove_dir_all(&dir).unwrap();
        assert!(installed_in(&dir).is_empty());
    }
}
