//! The menu's keys: an entry's own key, Power's, and what the others say.
use super::items::{Found, items};
use super::{At, Pick, Resume, console};
use crate::{Place, bli, keys, policy, themes, title, ui};

/// The [`ui::kind`] of each of a menu's items: its roots' entries `at`, Linux but for EFI programs, then the plugins'
/// items.
pub(super) fn kinds(shown: &[ui::Item], at: &[At]) -> Vec<char> {
    at.iter().map(|a| if a.program { ' ' } else { 'l' }).chain(shown.iter().skip(at.len()).map(ui::kind)).collect()
}

/// Power's item of this role, when the menu has it.
fn power_item(role: ui::Role) -> Option<Found> {
    items(Place::Power).into_iter().find(|f| f.item.role == role)
}

/// A menu's entries, and the plugins' items after them that go by an id.
struct Keys<'a>(&'a [At], &'a [Found]);

impl ui::Keys for Keys<'_> {
    fn prefer(&self, sel: usize, preferred: bool) -> Option<String> {
        let item = || self.1.get(sel.wrapping_sub(self.0.len())).map(|f| &f.item.id).filter(|id| !id.is_empty());
        self.0.get(sel).map(|a| &a.name).or_else(item).map(|id| bli::prefer(id, preferred))
    }

    fn timeout(&self, longer: bool) -> String {
        keys::timeout(longer)
    }

    fn version(&self) -> String {
        keys::version()
    }

    fn themes(&self) -> bool {
        true
    }

    fn power(&self, role: ui::Role) -> bool {
        power_item(role).is_some()
    }
}

/// A typed key on item `sel` of a menu that is up, its entries at `at`, the items after them that systemd-boot has too
/// in `more`, and every item's kind in `kinds`.
pub(super) fn typed_key(h: ui::Hot, sel: usize, at: &[At], more: &[Found], kinds: &[char]) -> ui::Typed {
    ui::typed_key(h, sel, kinds, &Keys(at, more))
}

/// The page of the menu's keys.
pub(super) fn keys_page() {
    ui::read(title(), "Keys", &ui::keys(policy().edit, console().is_some(), false))
}

/// A typed key that ended the menu: its page, then the menu as it was (`r`); or Power's item, the
/// firmware's setup after a question as in systemd-boot.
pub(super) fn ended(h: ui::Hot, r: Resume, at: &[At]) -> Pick {
    match (h, power_item(ui::power_role(h))) {
        (ui::Hot::Help, _) => keys_page(),
        (ui::Hot::Themes, _) => themes::picker(),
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
