//! The menu's keys: an entry's own key, the power icon's, and what the others say.
use super::items::{Found, items};
use super::{At, Pick, Resume, console};
use crate::{Place, bli, keys, log, policy, themes, title, ui};

/// What `l`, `w`, `a` or `s` looks for that an item is, by its id as systemd-boot names it: a root's entry is
/// Linux unless it is an EFI program (`program`); a plugin's item counts as a program.
pub(super) fn kind(id: &str, program: bool) -> char {
    let of = |o: &str| id.strip_prefix(o).is_some_and(|n| n.is_empty() || n.starts_with('-'));
    match id {
        _ if !program => 'l',
        _ if of("auto-windows") => 'w',
        _ if of("auto-osx") => 'a',
        "auto-efi-shell" => 's',
        _ => ' ',
    }
}

/// The [`kind`] of each of a menu's items: its roots' entries `at`, then the plugins' items.
pub(super) fn kinds(shown: &[ui::Item], at: &[At]) -> Vec<char> {
    let items = shown.iter().skip(at.len()).map(|i| kind(&i.id, true));
    at.iter().map(|a| kind(&a.id, a.program)).chain(items).collect()
}

/// The item of `kinds` (the entries' and items', not Advanced) an entry's own key held for the hidden menu stands
/// for, as systemd-boot looks: a number past them the last, a kind's the first from the `default` on.
pub(super) fn shortcut(h: ui::Hot, default: usize, at: &[At], kinds: &[char]) -> Option<usize> {
    match typed_key(h, (default + kinds.len()).saturating_sub(1), at, kinds) {
        ui::Typed::Go(i) => Some(i),
        _ => None,
    }
}

/// The power icon's item a key stands for, when the menu has it: the firmware's setup, restart, shut down.
fn power_item(h: ui::Hot) -> Option<Found> {
    items(Place::Power).into_iter().find(|f| f.item.id == power_id(h))
}

/// The id of the power icon's item a key stands for.
pub(super) fn power_id(h: ui::Hot) -> &'static str {
    match h {
        ui::Hot::Firmware => "auto-reboot-to-firmware-setup",
        ui::Hot::Restart => "auto-reboot",
        _ => "auto-poweroff",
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

/// A typed key that ended the menu: its page, then the menu as it was (`r`); or the power icon's item, the
/// firmware's setup after a question as in systemd-boot.
pub(super) fn ended(h: ui::Hot, r: Resume, at: &[At]) -> Pick {
    match (h, power_item(h)) {
        (ui::Hot::Help, _) => ui::read(title(), "Keys", &ui::keys(policy().edit, console().is_some())),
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
