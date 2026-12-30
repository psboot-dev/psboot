//! Theme in Settings: the themes installed, by name, and text mode's looks. The one picked is used at once and kept
//! in psboot/config when the command line's `save` could write it too.
use crate::{keep, log, ui};
use std::fs;
use ui::themes::Text;

const KEY: &str = "psboot.theme";
const TEXT_KEY: &str = "psboot.text_theme";
const UI_KEY: &str = "psboot.ui";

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

/// The words that keep `look` in psboot/config, by their keys, none for a key to leave out; a key named `elsewhere`
/// (the kernel's command line, /etc/psboot/theme) gets an empty word instead. Text mode leaves the theme for a
/// picture, and one picked after it takes out text mode's look, which a console without a screen has too, and
/// `psboot.ui=` where that is `text` (`was_text`).
fn words(look: &Look, was_text: bool, elsewhere: impl Fn(&str) -> bool) -> Vec<(&'static str, Option<String>)> {
    let set = |k: &'static str, v: &str| (k, Some(format!("{k}={v}")));
    let unset = |k: &'static str| (k, elsewhere(k).then(|| format!("{k}=")));
    let theme = match look {
        Look::Text(t) => return vec![set(UI_KEY, "text"), set(TEXT_KEY, t.name())],
        Look::Theme(n) => set(KEY, n),
        Look::Own => unset(KEY),
    };
    [theme].into_iter().chain(was_text.then(|| unset(UI_KEY))).chain([unset(TEXT_KEY)]).collect()
}

fn elsewhere(key: &str) -> bool {
    keep::on_kernel(key) || key == KEY && fs::read_to_string(ui::themes::FILE).is_ok_and(|t| !t.trim().is_empty())
}

/// The themes to pick from until one is picked or Esc.
pub(crate) fn picker() {
    let was = Look::now();
    let (shown, looks, at) = listed(&ui::themes::installed(), &was);
    let menu = ui::Menu { title: "Theme", entries: &shown, default: at, back: true, ..Default::default() };
    let ui::Choice::Boot(i) = ui::choose(menu) else { return };
    let Some(look) = looks.get(i) else { return };
    look.pick();
    log!("theme: {}", look.title());
    keep::keep("Theme", &words(look, matches!(was, Look::Text(_)), elsewhere));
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
    fn what_is_saved() {
        let of = |look, was_text, elsewhere: &'static [&str]| -> Vec<String> {
            let all = words(&look, was_text, |k| elsewhere.contains(&k));
            all.into_iter().map(|(k, w)| w.unwrap_or(format!("-{k}"))).collect()
        };
        let dark = || Look::Theme("dark".into());
        assert_eq!(of(dark(), false, &[KEY]), ["psboot.theme=dark", "-psboot.text_theme"]);
        assert_eq!(of(Look::Own, false, &[]), ["-psboot.theme", "-psboot.text_theme"]);
        assert_eq!(of(Look::Own, false, &[KEY, TEXT_KEY]), ["psboot.theme=", "psboot.text_theme="]);
        assert_eq!(of(Look::Text(Text::Grub), false, &[]), ["psboot.ui=text", "psboot.text_theme=grub"]);
        assert_eq!(of(dark(), true, &[UI_KEY]), ["psboot.theme=dark", "psboot.ui=", "-psboot.text_theme"]);
    }
}
