//! The themes installed, the one picked, and where they are.
use crate::tree::screen::Loaded;
use crate::{files, option};
use psboot_rt::log;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};

/// The theme picked in the menu for this boot: `Some(None)` is psboot's own look.
static PICKED: Mutex<Option<Option<String>>> = Mutex::new(None);
/// Whether text mode was picked in the menu for this boot, and its look: `Some(None)` is a picture.
static PICKED_TEXT: Mutex<Option<Option<Text>>> = Mutex::new(None);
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

/// How psboot's menu looks in text mode.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Text {
    /// As systemd-boot's.
    #[default]
    SystemdBoot,
    /// As GRUB 2's.
    Grub,
}

impl Text {
    pub const ALL: [Text; 2] = [Text::SystemdBoot, Text::Grub];

    /// Its name in `psboot.text_theme=`.
    pub fn name(self) -> &'static str {
        match self {
            Text::SystemdBoot => "systemd-boot",
            Text::Grub => "grub",
        }
    }

    fn named(name: &str) -> Option<Text> {
        Text::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// The look in text mode that was picked or that `psboot.text_theme=` names.
fn chosen_text() -> Option<Text> {
    let picked = *PICKED_TEXT.lock().unwrap_or_else(|e| e.into_inner());
    text_of(picked, || option("text_theme"))
}

/// The look picked, none with a theme picked after it; with nothing picked the one `given` names.
fn text_of(picked: Option<Option<Text>>, given: impl FnOnce() -> Option<String>) -> Option<Text> {
    picked.unwrap_or_else(|| {
        let given = given().filter(|n| !n.is_empty())?;
        let named = Text::named(&given);
        if named.is_none() {
            static SAID: Once = Once::new();
            SAID.call_once(|| log!("psboot.text_theme={}: not systemd-boot or grub", shown(&given)));
        }
        named
    })
}

/// How the menu looks in text mode.
pub(crate) fn text() -> Text {
    chosen_text().unwrap_or_default()
}

/// Its look where text mode is to be used though there may be a screen for a picture: picked in the menu, else with
/// `psboot.ui=text`.
pub fn in_text() -> Option<Text> {
    let picked = *PICKED_TEXT.lock().unwrap_or_else(|e| e.into_inner());
    picked.unwrap_or_else(|| (option("ui").as_deref() == Some("text")).then(text))
}

/// Has the menu use text mode in this look from now on, until [`pick`].
pub fn pick_text(look: Text) {
    *PICKED_TEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Some(look));
    PICKS.fetch_add(1, Ordering::Relaxed);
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
    installed_in(&themes())
}

/// The themes in `dir`, by name, [`MAX`] at most: a directory with theme.toml, or a BURG theme's with a file
/// `theme`.
pub fn installed_in(dir: &Path) -> Vec<Installed> {
    let installed = |(name, kind): (String, files::Kind)| {
        let d = Some(dir.join(&name)).filter(|_| kind == files::Kind::Dir && name_ok(&name))?;
        let psboot = files::is_file(&d.join("theme.toml"));
        (psboot || files::is_file(&d.join("theme"))).then_some(Installed { name, burg: !psboot })
    };
    files::list(dir).into_iter().filter_map(installed).take(MAX).collect()
}

/// Has the menu use theme `name` from now on, psboot's own look for `None`, where there is a screen; a name that
/// cannot be one is not taken.
pub fn pick(name: Option<&str>) {
    if name.is_some_and(|n| !name_ok(n)) {
        return;
    }
    *PICKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.map(String::from));
    *PICKED_TEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(None);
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
    let file = files::real(Path::new(FILE), Path::new("/"))?;
    Some(String::from_utf8(files::head(&file, 4096).ok()?.0).ok()?.trim().to_string())
}

pub(super) fn themes() -> PathBuf {
    files::share("themes")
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
    let text = |b| String::from_utf8(b).map_err(std::io::Error::other);
    match file.and_then(|p| files::read(&p, super::TOML_MAX)).and_then(text) {
        Ok(t) => Kind::Toml(t),
        Err(_) if files::is_file(&dir.join("theme")) => Kind::Burg,
        Err(e) => Kind::Neither(e),
    }
}

/// The BURG theme [`Theme::load`] would take, for the text menu; none for any other theme, or with a look of
/// psboot's own chosen.
pub(crate) fn burg_named() -> Option<Arc<Loaded>> {
    if chosen_text().is_some() {
        return None;
    }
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
    use std::fs;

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
    fn a_theme_picked_takes_the_command_lines_text_look_out() {
        let grub = || Some("grub".to_string());
        assert_eq!(text_of(None, grub), Some(Text::Grub));
        assert_eq!(text_of(Some(Some(Text::SystemdBoot)), grub), Some(Text::SystemdBoot));
        assert_eq!(text_of(Some(None), grub), None);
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
