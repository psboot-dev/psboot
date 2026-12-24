//! Entries that are versions of one system ([`disk::System`]), a rollback image or another kernel, as one item of the
//! boot menu, and the menu to pick one of them.
use super::hot::{ended, kinds, typed_key};
use super::{At, Pick, Resume, console, shell};
use crate::{Plugin, log, plugins, ui};

/// A system's entries, by their places in the list of all.
pub(crate) struct Group {
    /// The one its item boots.
    pub(super) head: usize,
    pub(super) all: Vec<usize>,
}

/// The entries `at` by their systems, each where its first entry is; the item of the one with `default` boots that.
pub(crate) fn grouped(at: &[At], default: usize) -> Vec<Group> {
    let mut groups: Vec<Group> = vec![];
    for (i, a) in at.iter().enumerate() {
        let same = |g: &&mut Group| a.system.is_some() && at[g.head].system == a.system;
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

/// The plugins' other ways to start an entry of `a`'s system.
fn variants(a: &At) -> Vec<(&'static dyn Plugin, usize, ui::Item)> {
    let Some(s) = &a.system else { return vec![] };
    let of = |p: &&'static dyn Plugin| {
        let plugin = *p;
        p.variants(s).into_iter().enumerate().map(move |(n, item)| (plugin, n, item))
    };
    plugins().iter().flat_map(of).collect()
}

impl Group {
    /// Its item in the boot menu, `shown` and `at` being all the entries' own.
    pub(crate) fn item(&self, shown: &[ui::Item], at: &[At]) -> ui::Item {
        let head = shown[self.head].clone();
        let titles: Vec<&str> = self.all.iter().map(|&i| at[i].title.as_str()).collect();
        let more = titles.len() > 1 || !variants(&at[self.head]).is_empty();
        let title = if titles.len() > 1 { common(&titles, &head.title) } else { head.title.clone() };
        // Another than the newest is what it says it boots.
        let root = match &at[self.head] {
            a if self.all[0] == self.head || a.off.is_some() => head.root.clone(),
            a => {
                let version = if a.version.is_empty() { &a.name } else { &a.version };
                [version, &head.root].into_iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
            }
        };
        ui::Item { title, root, more, ..head }
    }

    /// What to boot of it: its versions, then the plugins' [`variants`] of the one its item boots. `n` is its place in
    /// the boot menu, to be back on.
    pub(super) fn pick(&self, n: usize, title: &str, shown: &[ui::Item], at: &[At]) -> Pick {
        let mine: Vec<At> = self.all.iter().map(|&i| at[i].clone()).collect();
        let alike = |a: &At| mine.iter().filter(|b| b.title == a.title).count() > 1;
        let row = |(&i, a): (&usize, &At)| ui::Item {
            value: match alike(a) {
                true if a.version.is_empty() => a.name.clone(),
                true => a.version.clone(),
                false => String::new(),
            },
            root: a.off.unwrap_or_default().into(),
            on: i == self.head,
            look: Default::default(),
            ..shown[i].clone()
        };
        let mut rows: Vec<ui::Item> = self.all.iter().zip(&mine).map(row).collect();
        let more = variants(&at[self.head]);
        rows.extend(more.iter().map(|(_, _, item)| item.clone()));
        log!("{title}: {} versions", rows.len());
        let kinds = kinds(&rows, &mine);
        let hot = |h, sel| typed_key(h, sel, &mine, &kinds);
        let choice = ui::choose(ui::Menu {
            title,
            entries: &rows,
            default: self.all.iter().position(|&i| i == self.head).unwrap_or(0),
            back: true,
            shell: console().is_some(),
            hot: &hot,
            ..Default::default()
        });
        match choice {
            ui::Choice::Boot(i) => match (mine.get(i), more.get(i.wrapping_sub(mine.len()))) {
                (Some(a), _) => Pick::Entry(a.clone()),
                (None, Some(&(plugin, v, _))) => Pick::Variant(at[self.head].clone(), plugin, v),
                (None, None) => Pick::Again,
            },
            ui::Choice::Edit(i) => mine.get(i).map_or(Pick::Again, |a| Pick::Edit(a.clone())),
            ui::Choice::Hot(h, _) => ended(h, Resume { picked: Some(n), touched: true, ..Default::default() }, at),
            ui::Choice::Shell(_) => shell(),
            _ => Pick::Again,
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::System;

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
        let list: Vec<At> = ["6.17.8", "6.17.7", ""]
            .map(|v| At { version: v.into(), name: format!("fedora-{v}.conf"), ..at("Fedora", Some("/dev/a")) })
            .into();
        let shown = vec![ui::Item { title: "Fedora".into(), root: "SSD".into(), ..Default::default() }; 3];
        let root = |default| grouped(&list, default)[0].item(&shown, &list).root;
        assert_eq!([root(0), root(1), root(2)], ["SSD", "6.17.7 · SSD", "fedora-.conf · SSD"]);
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
}
