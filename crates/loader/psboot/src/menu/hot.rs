//! The menu's keys: an entry's own key, Power's, and what the others say.
use super::items::{Found, items};
use super::{At, Pick, Resume, console};
use crate::{Place, bli, keys, log, policy, themes, title, ui};

/// What `l`, `w`, `a` or `s` looks for that a plugin's item is, ' ' none of them.
pub(super) fn kind(i: &ui::Item) -> char {
    match (i.os, i.role) {
        (ui::Os::Linux, _) => 'l',
        (ui::Os::Windows, _) => 'w',
        (ui::Os::MacOs, _) => 'a',
        (_, ui::Role::Shell) => 's',
        _ => ' ',
    }
}

/// The [`kind`] of each of a menu's items: its roots' entries `at`, Linux but for EFI programs, then the plugins'
/// items.
pub(super) fn kinds(shown: &[ui::Item], at: &[At]) -> Vec<char> {
    at.iter().map(|a| if a.program { ' ' } else { 'l' }).chain(shown.iter().skip(at.len()).map(kind)).collect()
}

/// The item of `kinds` (the entries' and items', not Advanced) an entry's own key held for the hidden menu stands
/// for, as systemd-boot looks: a number past them the last, a kind's the first from the `default` on.
pub(super) fn shortcut(h: ui::Hot, default: usize, at: &[At], kinds: &[char]) -> Option<usize> {
    match typed_key(h, (default + kinds.len()).saturating_sub(1), at, kinds) {
        ui::Typed::Go(i) => Some(i),
        _ => None,
    }
}

/// Power's item a key stands for, when the menu has it: the firmware's setup, restart, shut down.
fn power_item(h: ui::Hot) -> Option<Found> {
    items(Place::Power).into_iter().find(|f| f.item.role == power_role(h))
}

pub(super) fn power_role(h: ui::Hot) -> ui::Role {
    match h {
        ui::Hot::Firmware => ui::Role::Firmware,
        ui::Hot::Restart => ui::Role::Restart,
        _ => ui::Role::PowerOff,
    }
}

/// A typed key on item `sel` of a menu that is up, its entries at `at` and every item's kind in `kinds`.
pub(super) fn typed_key(h: ui::Hot, sel: usize, at: &[At], kinds: &[char]) -> ui::Typed {
    use ui::{Hot, Typed};
    let say = |s: String| {
        log!("{s}");
        Typed::Note(s)
    };
    match h {
        Hot::Preferred | Hot::Default => {
            at.get(sel).map_or(Typed::Nothing, |a| say(bli::prefer(&a.name, h == Hot::Preferred)))
        }
        Hot::Longer | Hot::Shorter => say(keys::timeout(h == Hot::Longer)),
        Hot::Version => Typed::Note(keys::version()),
        Hot::Entry(n) => Typed::Go(n.min(kinds.len().saturating_sub(1))),
        Hot::Next(c) => {
            let n = kinds.len();
            (1..=n).map(|i| (sel + i) % n).find(|&i| kinds[i] == c).map_or(Typed::Nothing, Typed::Go)
        }
        Hot::Status | Hot::Help => Typed::End,
        Hot::Themes if themes::offered() => Typed::End,
        Hot::Themes => Typed::Nothing,
        Hot::Firmware | Hot::Restart | Hot::Off if power_item(h).is_some() => Typed::End,
        Hot::Firmware => Typed::Note("The firmware has no setup to restart into.".into()),
        Hot::Restart | Hot::Off => Typed::Nothing,
    }
}

/// The page of the menu's keys.
pub(super) fn keys_page() {
    ui::read(title(), "Keys", &ui::keys(policy().edit, console().is_some()))
}

/// A typed key that ended the menu: its page, then the menu as it was (`r`); or Power's item, the
/// firmware's setup after a question as in systemd-boot.
pub(super) fn ended(h: ui::Hot, r: Resume, at: &[At]) -> Pick {
    match (h, power_item(h)) {
        (ui::Hot::Help, _) => keys_page(),
        (ui::Hot::Themes, _) => themes::picker(console().is_some()),
        (ui::Hot::Status, _) => {
            let entries: Vec<(&str, &str)> = at.iter().map(|a| (a.name.as_str(), a.title.as_str())).collect();
            ui::read(title(), "Status", &keys::status(&entries));
        }
        (ui::Hot::Firmware, Some(f))
            if !ui::confirm_to(title(), "Restart into the firmware's setup?", "", "restart", false) =>
        {
            drop(f)
        }
        (_, Some(f)) => return Pick::Item(f.plugin, Place::Power, f.n),
        (_, None) => {}
    }
    Pick::More(vec![], r)
}
