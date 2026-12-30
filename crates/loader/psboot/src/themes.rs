//! Theme in Settings: the themes installed, by name, and text mode's looks. The one picked is used at once and kept
//! in psboot/config when the command line's `save` could write it too.
use crate::opts::Policy;
use crate::{log, ui};
use psboot_core::config;
use std::fs;
use std::sync::Mutex;
use ui::themes::Text;

const KEY: &str = "psboot.theme";
const TEXT_KEY: &str = "psboot.text_theme";
const UI_KEY: &str = "psboot.ui";

/// Why the theme picked last was not saved: a line under the menu.
static NOTE: Mutex<Option<String>> = Mutex::new(None);

/// What a row of the picker stands for.
#[derive(Clone, Debug, PartialEq)]
enum Look {
    /// psboot's own look.
    Own,
    Theme(String),
    Text(Text),
}

impl Look {
    fn now() -> Look {
        match (ui::themes::in_text(), ui::themes::current()) {
            (Some(t), _) => Look::Text(t),
            (None, Some(n)) => Look::Theme(n),
            (None, None) => Look::Own,
        }
    }

    fn title(&self) -> String {
        match self {
            Look::Own => "Default".into(),
            Look::Theme(n) => ui::themes::shown(n),
            Look::Text(Text::SystemdBoot) => "Text, like systemd-boot".into(),
            Look::Text(Text::Grub) => "Text, like GRUB 2".into(),
        }
    }

    fn pick(&self) {
        match self {
            Look::Own => ui::themes::pick(None),
            Look::Theme(n) => ui::themes::pick(Some(n)),
            Look::Text(t) => ui::themes::pick_text(*t),
        }
    }
}

pub(crate) fn item() -> ui::Item {
    let look = ui::Look::system("theme", "Theme", ui::accent::SYSTEM);
    ui::Item {
        title: "Theme".into(),
        root: "How the menu looks".into(),
        value: Look::now().title(),
        look,
        ..Default::default()
    }
}

pub(crate) fn note() -> Option<String> {
    NOTE.lock().unwrap().clone()
}

/// The picker's items, psboot's own look first and text mode's last, and what each is; the one in use, `now`, is
/// marked and its place returned.
fn listed(installed: &[ui::themes::Installed], now: &Look) -> (Vec<ui::Item>, Vec<Look>, usize) {
    let themes = installed.iter().map(|t| (Look::Theme(t.name.clone()), "", if t.burg { "BURG" } else { "" }));
    let all: Vec<_> = [(Look::Own, "psboot's own look", "")]
        .into_iter()
        .chain(themes)
        .chain(Text::ALL.map(|t| (Look::Text(t), "No pictures, on the console", "")))
        .collect();
    let at = all.iter().position(|l| l.0 == *now).unwrap_or(0);
    let item = |(n, (look, root, value)): (usize, &(Look, &str, &str))| ui::Item {
        title: look.title(),
        root: root.to_string(),
        value: value.to_string(),
        on: n == at,
        ..Default::default()
    };
    (all.iter().enumerate().map(item).collect(), all.iter().map(|l| l.0.clone()).collect(), at)
}

/// Whether the theme picked may be saved: as the command line's `save`, which `console` says is there; why not
/// when not.
fn saves(p: &Policy, console: bool) -> Result<(), &'static str> {
    match (p.locked, p.console && console) {
        (true, _) => Err("Secure Boot"),
        (false, false) => Err("no command line"),
        (false, true) => Ok(()),
    }
}

/// The words that keep `look` in psboot/config, by their keys, none for a key to leave out; a key named `elsewhere`
/// (the kernel's command line, /etc/psboot/theme) gets an empty word instead. Text mode leaves the theme for a
/// picture, and one picked after it (`was_text`) takes text mode's words out.
fn words(look: &Look, was_text: bool, elsewhere: impl Fn(&str) -> bool) -> Vec<(&'static str, Option<String>)> {
    let set = |k: &'static str, v: &str| (k, Some(format!("{k}={v}")));
    let unset = |k: &'static str| (k, elsewhere(k).then(|| format!("{k}=")));
    let theme = match look {
        Look::Text(t) => return vec![set(UI_KEY, "text"), set(TEXT_KEY, t.name())],
        Look::Theme(n) => set(KEY, n),
        Look::Own => unset(KEY),
    };
    let text = if was_text { vec![unset(UI_KEY), unset(TEXT_KEY)] } else { vec![] };
    [vec![theme], text].concat()
}

fn elsewhere(key: &str) -> bool {
    let named = |t: Option<String>| t.is_some_and(|t| !t.trim().is_empty());
    named(psboot_rt::kernel_option(key.trim_start_matches("psboot.")))
        || key == KEY && named(fs::read_to_string(ui::themes::FILE).ok())
}

/// The themes to pick from until one is picked or Esc; `console`: the command line is there.
pub(crate) fn picker(console: bool) {
    let was = Look::now();
    let (shown, looks, at) = listed(&ui::themes::installed(), &was);
    let menu = ui::Menu { title: "Theme", entries: &shown, default: at, back: true, ..Default::default() };
    let ui::Choice::Boot(i) = ui::choose(menu) else { return };
    let Some(look) = looks.get(i) else { return };
    look.pick();
    log!("theme: {}", look.title());
    let save = || -> std::io::Result<()> {
        let mut saved = None;
        for (key, word) in words(look, matches!(was, Look::Text(_)), elsewhere) {
            saved = config::save_word(key, word.as_deref())?.or(saved);
        }
        if let Some((f, d)) = saved {
            log!("{} on {}: {}", f.display(), d.display(), config::words().join(" "));
        }
        Ok(())
    };
    let note = match saves(&crate::policy(), console) {
        Err(why) => Some(format!("Theme for this boot only: {why}")),
        Ok(()) => save().err().map(|e| format!("Theme not saved: {e}")),
    };
    if let Some(n) = &note {
        log!("{n}");
    }
    *NOTE.lock().unwrap() = note;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::themes::Installed;

    #[test]
    fn the_list() {
        let t = |name: &str, burg| Installed { name: name.into(), burg };
        let all = [t("burg", true), t("dark", false), t("x\x1by", false)];
        let (shown, looks, at) = listed(&all, &Look::Theme("dark".into()));
        let titles: Vec<&str> = shown.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Default", "burg", "dark", "xy", "Text, like systemd-boot", "Text, like GRUB 2"]);
        assert_eq!(shown.iter().map(|i| i.on).collect::<Vec<_>>(), [false, false, true, false, false, false]);
        assert_eq!(shown[1].value, "BURG");
        assert_eq!((&looks[0], &looks[3], at), (&Look::Own, &Look::Theme("x\x1by".into()), 2));
        assert_eq!(listed(&all, &Look::Text(Text::Grub)).2, 5);
        // None picked, or one that is not there: psboot's own look is the one in use.
        for now in [Look::Own, Look::Theme("gone".into())] {
            let (shown, _, at) = listed(&all, &now);
            assert_eq!((shown[0].on, at), (true, 0));
        }
    }

    #[test]
    fn saved_only_where_save_could() {
        assert_eq!(saves(&Policy::new(false, true), true), Ok(()));
        assert_eq!(saves(&Policy::new(false, true), false), Err("no command line"));
        assert_eq!(saves(&Policy::new(false, false), true), Err("no command line"));
        assert_eq!(saves(&Policy::new(true, true), true), Err("Secure Boot"));
        assert_eq!(saves(&Policy::new(true, false), false), Err("Secure Boot"));
    }

    #[test]
    fn what_is_saved() {
        let of = |look, was_text, elsewhere: &'static [&str]| -> Vec<String> {
            let all = words(&look, was_text, |k| elsewhere.contains(&k));
            all.into_iter().map(|(k, w)| w.unwrap_or(format!("-{k}"))).collect()
        };
        let dark = || Look::Theme("dark".into());
        assert_eq!(of(dark(), false, &[KEY]), ["psboot.theme=dark"]);
        assert_eq!(of(Look::Own, false, &[]), ["-psboot.theme"]);
        assert_eq!(of(Look::Own, false, &[KEY]), ["psboot.theme="]);
        assert_eq!(of(Look::Text(Text::Grub), false, &[]), ["psboot.ui=text", "psboot.text_theme=grub"]);
        assert_eq!(of(dark(), true, &[UI_KEY]), ["psboot.theme=dark", "psboot.ui=", "-psboot.text_theme"]);
    }
}
