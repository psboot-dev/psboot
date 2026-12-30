//! What a boot menu makes of the entries, on Linux and on the firmware: those that are versions of one system
//! ([`System`]), a rollback image or another kernel, are one item, and typed keys go to them.
use crate::bind::Hot;
use crate::menu::{Item, Os, Role, Typed};
use psboot_formats::bls::System;

/// An entry as [`Group`] takes it.
pub trait Listed {
    fn title(&self) -> &str;
    /// Its version, else its file.
    fn version(&self) -> &str;
    fn system(&self) -> Option<&System>;
    /// It cannot start: its item says why.
    fn off(&self) -> bool;
}

/// A system's entries, by their places in the list of all.
pub struct Group {
    /// The one its item boots.
    pub head: usize,
    pub all: Vec<usize>,
}

/// The entries `at` by their systems, each where its first entry is; the item of the one with `default` boots that.
pub fn grouped<T: Listed>(at: &[T], default: usize) -> Vec<Group> {
    let mut groups: Vec<Group> = vec![];
    for (i, a) in at.iter().enumerate() {
        let same = |g: &&mut Group| a.system().is_some() && at[g.head].system() == a.system();
        match groups.iter_mut().find(same) {
            Some(g) => g.all.push(i),
            None => groups.push(Group { head: i, all: vec![i] }),
        }
    }
    if let Some(g) = groups.iter_mut().find(|g| g.all.contains(&default)) {
        g.head = default;
    }
    groups
}

impl Group {
    /// Its item in the boot menu, `shown` and `at` being all the entries' own; `more`: there is more to pick from than
    /// its versions.
    pub fn item<T: Listed>(&self, shown: &[Item], at: &[T], more: bool) -> Item {
        let head = shown[self.head].clone();
        let titles: Vec<&str> = self.all.iter().map(|&i| at[i].title()).collect();
        let title = if titles.len() > 1 { common(&titles, &head.title) } else { head.title.clone() };
        // Another than the newest is what it says it boots.
        let root = match &at[self.head] {
            a if self.all[0] == self.head || a.off() => head.root.clone(),
            a => [a.version(), &head.root].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "),
        };
        Item { title, root, more: more || titles.len() > 1, ..head }
    }

    /// The rows of the menu to pick one of its versions.
    pub fn rows<T: Listed>(&self, shown: &[Item], at: &[T]) -> Vec<Item> {
        let alike = |a: &T| self.all.iter().filter(|&&i| at[i].title() == a.title()).count() > 1;
        let row = |&i: &usize| Item {
            value: if alike(&at[i]) { at[i].version().into() } else { String::new() },
            root: if at[i].off() { shown[i].root.clone() } else { String::new() },
            on: i == self.head,
            look: Default::default(),
            ..shown[i].clone()
        };
        self.all.iter().map(row).collect()
    }
}

/// The words of `title` that all of `titles` have: a system's name without what tells its versions apart.
fn common(titles: &[&str], title: &str) -> String {
    fn words(t: &str) -> impl Iterator<Item = &str> {
        t.split_whitespace().map(|w| w.trim_end_matches(','))
    }
    let shared: Vec<&str> = words(title).filter(|w| titles.iter().all(|t| words(t).any(|x| x == *w))).collect();
    if shared.is_empty() { title.into() } else { shared.join(" ") }
}

/// What `l`, `w`, `a` or `s` looks for that an item is, ' ' none of them.
pub fn kind(i: &Item) -> char {
    match (i.os, i.role) {
        (Os::Linux, _) => 'l',
        (Os::Windows, _) => 'w',
        (Os::MacOs, _) => 'a',
        (_, Role::Shell) => 's',
        _ => ' ',
    }
}

/// The item of `kinds` (the entries' and items', not Advanced) an entry's own key held for the hidden menu stands
/// for, as systemd-boot looks: a number past them the last, a kind's the first from the `default` on.
pub fn shortcut(h: Hot, default: usize, kinds: &[char]) -> Option<usize> {
    going(h, (default + kinds.len()).saturating_sub(1), kinds)
}

/// The item that `h` goes to from item `sel` of a menu, every item's kind in `kinds`.
fn going(h: Hot, sel: usize, kinds: &[char]) -> Option<usize> {
    let n = kinds.len();
    match h {
        Hot::Entry(i) => Some(i.min(n.saturating_sub(1))),
        Hot::Next(c) => (1..=n).map(|i| (sel + i) % n).find(|&i| kinds[i] == c),
        _ => None,
    }
}

/// Power's item that a key stands for: the firmware's setup, restart, shut down.
pub fn power_role(h: Hot) -> Role {
    match h {
        Hot::Firmware => Role::Firmware,
        Hot::Restart => Role::Restart,
        _ => Role::PowerOff,
    }
}

/// What a typed key asks of what the menu runs on.
pub trait Keys {
    /// d (`preferred`) and D on entry `sel`: what to say; none when it is no entry.
    fn prefer(&self, sel: usize, preferred: bool) -> Option<String>;
    /// t (`longer`) and T: what to say.
    fn timeout(&self, longer: bool) -> String;
    /// v's line.
    fn version(&self) -> String;
    /// Whether there are themes to pick from.
    fn themes(&self) -> bool;
    /// Whether the firmware's console modes can be gone through.
    fn modes(&self) -> bool {
        false
    }
    /// Whether Power has the item of this role.
    fn power(&self, role: Role) -> bool;
}

/// A typed key on item `sel` of a menu that is up, every item's [`kind`] in `kinds`.
pub fn typed_key(h: Hot, sel: usize, kinds: &[char], keys: &dyn Keys) -> Typed {
    let say = |s: String| {
        psboot_rt::log!("{s}");
        Typed::Note(s)
    };
    match h {
        Hot::Preferred | Hot::Default => keys.prefer(sel, h == Hot::Preferred).map_or(Typed::Nothing, say),
        Hot::Longer | Hot::Shorter => say(keys.timeout(h == Hot::Longer)),
        Hot::Version => Typed::Note(keys.version()),
        Hot::Entry(_) | Hot::Next(_) => going(h, sel, kinds).map_or(Typed::Nothing, Typed::Go),
        Hot::Status | Hot::Help => Typed::End,
        Hot::Themes if keys.themes() => Typed::End,
        Hot::Mode | Hot::FirstMode if keys.modes() => Typed::End,
        Hot::Themes | Hot::Mode | Hot::FirstMode => Typed::Nothing,
        Hot::Firmware | Hot::Restart | Hot::Off if keys.power(power_role(h)) => Typed::End,
        Hot::Firmware => Typed::Note("The firmware has no setup to restart into.".into()),
        Hot::Restart | Hot::Off => Typed::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct At {
        title: String,
        version: String,
        system: Option<System>,
    }

    impl Listed for At {
        fn title(&self) -> &str {
            &self.title
        }
        fn version(&self) -> &str {
            &self.version
        }
        fn system(&self) -> Option<&System> {
            self.system.as_ref()
        }
        fn off(&self) -> bool {
            false
        }
    }

    fn at(title: &str, root: Option<&str>) -> At {
        let system = root.map(|r| System { root: r.into(), ..Default::default() });
        At { title: title.into(), system, ..At::default() }
    }

    #[test]
    fn one_item_a_system() {
        let list =
            [at("a", Some("/dev/a")), at("b", None), at("c", Some("/dev/c")), at("d", Some("/dev/a")), at("e", None)];
        let of = |default| grouped(&list, default).into_iter().map(|g| (g.head, g.all)).collect::<Vec<_>>();
        assert_eq!(of(0), [(0, vec![0, 3]), (1, vec![1]), (2, vec![2]), (4, vec![4])]);
        assert_eq!(of(3)[0], (3, vec![0, 3]), "the default one is what it boots");
        assert_eq!(of(9)[0].0, 0);
    }

    #[test]
    fn the_tile_says_an_older_version() {
        let list =
            ["6.17.8", "6.17.7", "fedora.conf"].map(|v| At { version: v.into(), ..at("Fedora", Some("/dev/a")) });
        let shown = vec![Item { title: "Fedora".into(), root: "SSD".into(), ..Default::default() }; 3];
        let root = |default| grouped(&list, default)[0].item(&shown, &list, false).root;
        assert_eq!([root(0), root(1), root(2)], ["SSD", "6.17.7 · SSD", "fedora.conf · SSD"]);
    }

    #[test]
    fn a_name_without_the_versions() {
        let of = |titles: &[&str]| common(titles, titles[0]);
        assert_eq!(of(&["Bazzite 43 (ostree:0)", "Bazzite 43 (ostree:1)"]), "Bazzite 43");
        let fedora =
            ["Fedora Linux (6.17.8) 43 (Workstation Edition)", "Fedora Linux (0-rescue-ab) 43 (Workstation Edition)"];
        assert_eq!(of(&fedora), "Fedora Linux 43 (Workstation Edition)");
        assert_eq!(of(&["Debian GNU/Linux", "Debian GNU/Linux, with Linux 6.1 (recovery mode)"]), "Debian GNU/Linux");
        assert_eq!(of(&["Arch", "Fallback"]), "Arch");
    }

    #[test]
    fn an_entrys_own_key_held() {
        use Hot::{Entry, Next};
        let kinds = ['l', 'l', 'w', ' '];
        let key = |h, default| shortcut(h, default, &kinds);
        // The default itself when it is of the kind, else the next; a number past them the last.
        assert_eq!((key(Next('l'), 1), key(Next('l'), 2), key(Next('w'), 0)), (Some(1), Some(0), Some(2)));
        assert_eq!((key(Entry(1), 0), key(Entry(8), 0), key(Next('s'), 0)), (Some(1), Some(3), None));
        assert_eq!(shortcut(Entry(0), 0, &[]), Some(0));
    }
}
