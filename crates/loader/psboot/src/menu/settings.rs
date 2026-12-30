//! Settings: what a boot does by itself, the corner's icons, how the menu looks and what the keyboard types. Each is
//! kept where another tool finds it: the Boot Loader Interface's variables as `bootctl` sets them, else psboot/config.
use super::hot::keys_page;
use super::items::{Found, items, listed};
use super::{LINKS, SETTINGS, console, notes, shell, versions};
use crate::{Picked, Place, Root, Want, bli, keep, log, themes, ui};
use psboot_core::{config, option};
use psboot_formats::loader::{DISABLED, FOREVER, SAVED, is_saved, timeout_text};
use psboot_rt::efivar;

const START: &str = "Startup";
const LOOK: &str = "Screen and keyboard";

/// What a row of Settings is.
enum Set {
    Wait,
    Default,
    Found(Found, Place),
    Theme,
    Keymap,
    Rotate,
    Keys,
}

fn row(section: &str, icon: &str, title: &str, value: String, root: &str) -> ui::Item {
    ui::Item {
        title: title.into(),
        root: root.into(),
        value,
        section: section.into(),
        look: ui::Look::system(icon, title, ui::accent::SYSTEM),
        ..Default::default()
    }
}

fn rows(roots: &[Root]) -> Vec<(ui::Item, Set)> {
    let wait = row(START, "clock", "Boot menu", waits(wait_now()), "How long it waits before the default starts");
    let default = || row(START, "play", "Default system", default_title(roots), "What starts by itself");
    let start = [(wait, Set::Wait)].into_iter().chain(efivar::there().then(|| (default(), Set::Default)));
    let corner = items(Place::Corner).into_iter().map(|f| (tool(&f.item), Set::Found(f, Place::Corner)));
    let more = items(SETTINGS).into_iter().map(|f| (f.item.clone(), Set::Found(f, SETTINGS)));
    let (links, more): (Vec<_>, Vec<_>) = more.partition(|(i, _)| i.section == LINKS);
    let look = [
        (ui::Item { section: LOOK.into(), ..themes::item() }, Set::Theme),
        (
            row(LOOK, "rotate", "Rotation", turned(&option("rotate").unwrap_or_default()), "How the menu is turned"),
            Set::Rotate,
        ),
        (
            row(
                LOOK,
                "keyboard",
                "Keyboard layout",
                layout(&option("keymap").unwrap_or_default()),
                "What the keys type, a passphrase too",
            ),
            Set::Keymap,
        ),
        (row(LOOK, "file", "Keys", String::new(), "What each key does in the boot menu"), Set::Keys),
    ];
    start.chain(corner).chain(links).chain(look).chain(more).collect()
}

/// A corner icon as a row: what it says of itself, at the end.
fn tool(i: &ui::Item) -> ui::Item {
    let i = i.clone();
    ui::Item { value: i.root, root: String::new(), section: LINKS.into(), tool: false, off: false, ..i }
}

/// Settings, until Esc or an item changed what there is to boot.
pub(super) fn settings(roots: &[Root]) -> Picked {
    log!("Settings");
    let mut default = 0;
    loop {
        let all = rows(roots);
        let shown: Vec<ui::Item> = all.iter().map(|s| s.0.clone()).collect();
        let said = |i: &ui::Item| (i.title.clone(), i.value.clone());
        let news = || !rows(roots).iter().map(|s| said(&s.0)).eq(shown.iter().map(said));
        let menu = ui::Menu {
            title: "Settings",
            entries: &shown,
            default,
            back: true,
            shell: console().is_some(),
            notes: &notes,
            news: &news,
            ..Default::default()
        };
        let i = match ui::choose(menu) {
            ui::Choice::News(i, ..) => {
                default = i;
                continue;
            }
            ui::Choice::Boot(i) => i,
            ui::Choice::Shell(i) => {
                default = i;
                shell();
                continue;
            }
            _ => return Picked::Nothing,
        };
        default = i;
        match all.get(i).map(|s| &s.1) {
            Some(Set::Found(f, place)) => match f.plugin.picked(*place, f.n) {
                Picked::Nothing => {}
                done => return done,
            },
            Some(Set::Wait) => wait(),
            Some(Set::Default) => default_system(roots),
            Some(Set::Theme) => themes::picker(),
            Some(Set::Rotate) => rotate(),
            Some(Set::Keymap) => keymap(),
            Some(Set::Keys) => keys_page(),
            None => return Picked::Nothing,
        }
    }
}

/// One of `all`, each a title and what is said of it, with the one `now` marked; the one picked.
fn one(title: &str, all: &[(String, &str)], now: Option<usize>) -> Option<usize> {
    let row = |(n, (title, root)): (usize, &(String, &str))| ui::Item {
        title: title.clone(),
        root: root.to_string(),
        on: Some(n) == now,
        ..Default::default()
    };
    let shown: Vec<ui::Item> = all.iter().enumerate().map(row).collect();
    let menu = ui::Menu { title, entries: &shown, default: now.unwrap_or(0), back: true, ..Default::default() };
    match ui::choose(menu) {
        ui::Choice::Boot(i) if i < all.len() => Some(i),
        _ => None,
    }
}

const MENU: &str = "psboot.menu";

/// psboot.menu= on the kernel's command line, but for psboot-stub's own word after a key.
fn kernel_menu() -> Option<u64> {
    psboot_rt::kernel_option("menu").and_then(|v| v.parse().ok()).filter(|s| *s != FOREVER)
}

/// psboot.menu= in psboot/config.
fn config_menu() -> Option<u64> {
    psboot_rt::option_in(&config::words().join(" "), "menu").and_then(|v| v.parse().ok())
}

/// The wait that psboot.menu= of `secs` is, whose 0 is no menu, whatever is held.
fn wait_of(secs: u64) -> u64 {
    if secs == 0 { DISABLED } else { secs }
}

/// The psboot.menu= for a wait; none for the hidden menu, which it has no word for.
fn word_of(wait: u64) -> Option<String> {
    (wait > 0).then(|| format!("{MENU}={}", if wait == DISABLED { 0 } else { wait }))
}

/// Seconds the menu waits at each boot: psboot.menu= comes first.
fn wait_now() -> u64 {
    config_menu().or_else(kernel_menu).map_or_else(bli::timeout_now, wait_of)
}

fn waits(secs: u64) -> String {
    match secs {
        FOREVER => "No countdown".into(),
        DISABLED => "Never shown".into(),
        0 => "Hidden".into(),
        1 => "1 second".into(),
        s => format!("{s} seconds"),
    }
}

/// The waits to pick from, with the one of `now`; `hidden`: the hidden menu that a key shows can be kept.
fn waits_from(now: u64, hidden: bool) -> Vec<u64> {
    let mut all = vec![0, 3, 5, 10, 30, FOREVER];
    all.retain(|s| *s > 0 || hidden);
    if let Err(at) = all.binary_search(&now) {
        all.insert(at, now);
    }
    all
}

/// Kept in LoaderConfigTimeout, with psboot/config's psboot.menu= out of its way. Without EFI variables, or with
/// psboot.menu= on the kernel's command line, in psboot/config's.
fn wait() {
    let (now, fixed) = (wait_now(), kernel_menu().is_some());
    let vars = !fixed && efivar::there();
    // Without variables the hidden menu is what no word leaves, unless loader.conf has another wait.
    let all = waits_from(now, vars || !fixed && bli::timeout_now() == 0);
    let said = |s: &u64| if *s == 0 { "A key held as the computer starts shows it" } else { "" };
    let shown: Vec<_> = all.iter().map(|s| (waits(*s), said(s))).collect();
    let Some(i) = one("Boot menu", &shown, all.iter().position(|s| *s == now)) else { return };
    let secs = all[i];
    log!("menu: {}", waits(secs));
    let word = word_of(secs).filter(|_| !vars);
    let mut kept = if vars && config_menu().is_none() { Ok(()) } else { keep::save(&[(MENU, word)]) };
    if vars && kept.is_ok() {
        kept = bli::put(&[("LoaderConfigTimeout", Some(&timeout_text(secs)))]);
    }
    match kept {
        Ok(()) if vars => crate::keys::start(secs),
        Ok(()) => {}
        Err(why) => ui::tell("Settings", "Cannot keep it", &why),
    }
}

/// What may start by itself.
struct Starts {
    title: String,
    /// What LoaderEntryDefault says for it.
    name: String,
    /// It is the one now.
    on: bool,
}

/// A system each, then the plugins' items that bootctl has a name for; `now`: what the default is.
fn defaults(roots: &[Root], now: &str) -> Vec<Starts> {
    let want = Want { name: now.into(), good: false, once: false };
    let (rows, all) = listed(roots.iter());
    let system = |g: &ui::Group| Starts {
        title: versions::item(g, &rows, &all).title,
        name: of_any_version(&all[g.head].name),
        on: g.all.iter().any(|&i| want.is(&all[i].id, &all[i].name, false)),
    };
    let more = items(Place::Entries).into_iter().filter(|f| !f.item.id.is_empty());
    let more = more.map(|f| Starts { on: f.item.id == now, title: f.item.title, name: f.item.id });
    ui::grouped(&all, 0).iter().map(system).chain(more).collect()
}

/// An entry's name as systemd suggests to name a default: `<machine ID>-<version>.conf` with any version.
fn of_any_version(id: &str) -> String {
    match id.split_once('-') {
        Some((m, _)) if m.len() == 32 && m.bytes().all(|b| b.is_ascii_hexdigit()) => format!("{m}-*"),
        _ => id.into(),
    }
}

const AUTOMATIC: &str = "Automatic";
const LAST: &str = "The last one started";

fn default_title(roots: &[Root]) -> String {
    match bli::default_now() {
        None => AUTOMATIC.into(),
        Some(d) if is_saved(&d) => LAST.into(),
        Some(d) => defaults(roots, &d).into_iter().find(|s| s.on).map_or(d, |s| s.title),
    }
}

/// Kept in LoaderEntryDefault, as `bootctl set-default` does.
fn default_system(roots: &[Root]) {
    let now = bli::default_now();
    let systems = defaults(roots, now.as_deref().unwrap_or_default());
    let mut all = vec![(AUTOMATIC.into(), "loader.conf's, else GRUB's or Limine's, else the first"), (LAST.into(), "")];
    all.extend(systems.iter().map(|s| (s.title.clone(), "")));
    let at = match now.as_deref() {
        None => Some(0),
        Some(d) if is_saved(d) => Some(1),
        _ => systems.iter().position(|s| s.on).map(|n| n + 2),
    };
    let Some(i) = one("Default system", &all, at) else { return };
    let name = match i {
        0 => None,
        1 => Some(SAVED),
        i => Some(systems[i - 2].name.as_str()),
    };
    log!("default: {}", name.unwrap_or("none"));
    if let Err(e) = bli::put(&[("LoaderEntryDefault", name), ("LoaderEntryPreferred", None)]) {
        ui::tell("Settings", "Cannot keep it", &e);
    }
}

const TURNS: [&str; 5] = ["", "0", "90", "180", "270"];

fn turned(degrees: &str) -> String {
    match degrees {
        "" => "Automatic".into(),
        "0" => "None".into(),
        "90" => "90° right".into(),
        "180" => "Upside down".into(),
        "270" => "90° left".into(),
        d => d.into(),
    }
}

fn rotate() {
    let now = option("rotate").unwrap_or_default();
    let all: Vec<_> =
        TURNS.iter().map(|t| (turned(t), if t.is_empty() { "As the screen says it is mounted" } else { "" })).collect();
    let Some(i) = one("Rotation", &all, TURNS.iter().position(|t| *t == now)) else { return };
    log!("rotation: {}", all[i].0);
    keep::option("Rotation", "psboot.rotate", Some(TURNS[i]).filter(|t| !t.is_empty()));
}

fn layout(name: &str) -> String {
    match name {
        "" | "us" => "English (US)",
        "gb" => "English (UK)",
        "de" => "German",
        "dvorak" => "English (Dvorak)",
        "es" => "Spanish",
        "fr" => "French",
        "it" => "Italian",
        n => n,
    }
    .into()
}

fn keymap() {
    let now = option("keymap").filter(|n| !n.is_empty()).unwrap_or_else(|| "us".into());
    let mut names = ui::keymap::installed();
    names.push("us".into());
    names.sort_by_key(|n| layout(n));
    let all: Vec<_> = names.iter().map(|n| (layout(n), "")).collect();
    let Some(i) = one("Keyboard layout", &all, names.iter().position(|n| *n == now)) else { return };
    log!("keyboard layout: {}", names[i]);
    keep::option("Keyboard layout", "psboot.keymap", Some(names[i].as_str()).filter(|n| *n != "us"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corner_icon_as_a_row() {
        let wifi = ui::Item { title: "Wi-Fi".into(), root: "Home".into(), tool: true, off: true, ..Default::default() };
        let r = tool(&wifi);
        assert_eq!((r.value.as_str(), r.root.as_str(), r.tool, r.off), ("Home", "", false, false));
    }

    #[test]
    fn the_waits() {
        assert_eq!(waits_from(5, true), [0, 3, 5, 10, 30, FOREVER]);
        assert_eq!(waits_from(7, false), [3, 5, 7, 10, 30, FOREVER]);
        assert_eq!(waits_from(DISABLED, true), [0, 3, 5, 10, 30, DISABLED, FOREVER]);
        for s in waits_from(DISABLED, true) {
            assert_eq!(psboot_formats::loader::timeout(&timeout_text(s)), Some(s));
        }
    }

    #[test]
    fn no_menu_is_not_the_hidden_one() {
        assert_eq!([0, 5, FOREVER].map(wait_of), [DISABLED, 5, FOREVER]);
        assert_eq!(word_of(0), None);
        assert_eq!([DISABLED, 5].map(|s| word_of(s).unwrap()), ["psboot.menu=0", "psboot.menu=5"]);
    }

    #[test]
    fn a_default_that_outlives_an_update() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(of_any_version(&format!("{id}-7.3.1.conf")), format!("{id}-*"));
        assert_eq!(of_any_version("ostree-2.conf"), "ostree-2.conf");
        assert_eq!(of_any_version("fedora.conf"), "fedora.conf");
    }
}
