//! Entries that are versions of one system ([`disk::System`]), a rollback image or another kernel, as one item of the
//! boot menu, and the menu to pick one of them.
use super::hot::{ended, kinds, typed_key};
use super::{At, Pick, Resume, console, shell};
use crate::{Plugin, disk, log, plugins, ui};
use ui::{Group, Listed};

/// The plugins' other ways to start an entry of `a`'s system.
fn variants(a: &At) -> Vec<(&'static dyn Plugin, usize, ui::Item)> {
    let Some(s) = &a.system else { return vec![] };
    let of = |p: &&'static dyn Plugin| {
        let plugin = *p;
        p.variants(s).into_iter().enumerate().map(move |(n, item)| (plugin, n, item))
    };
    plugins().iter().flat_map(of).collect()
}

impl Listed for At {
    fn title(&self) -> &str {
        &self.title
    }

    fn version(&self) -> &str {
        if self.version.is_empty() { &self.name } else { &self.version }
    }

    fn system(&self) -> Option<&disk::System> {
        self.system.as_ref()
    }

    fn off(&self) -> bool {
        self.off.is_some()
    }
}

/// The item of `g` in the boot menu.
pub(crate) fn item(g: &Group, shown: &[ui::Item], at: &[At]) -> ui::Item {
    g.item(shown, at, !variants(&at[g.head]).is_empty())
}

/// What to boot of `g`: its versions, then the plugins' [`variants`] of the one its item boots. `n` is its place in
/// the boot menu, to be back on.
pub(super) fn pick(g: &Group, n: usize, title: &str, shown: &[ui::Item], at: &[At]) -> Pick {
    let mine: Vec<At> = g.all.iter().map(|&i| at[i].clone()).collect();
    let mut rows = g.rows(shown, at);
    let more = variants(&at[g.head]);
    rows.extend(more.iter().map(|(_, _, item)| item.clone()));
    log!("{title}: {} versions", rows.len());
    let kinds = kinds(&rows, &mine);
    let hot = |h, sel| typed_key(h, sel, &mine, &[], &kinds);
    let choice = ui::choose(ui::Menu {
        title,
        entries: &rows,
        default: g.all.iter().position(|&i| i == g.head).unwrap_or(0),
        back: true,
        shell: console().is_some(),
        hot: &hot,
        ..Default::default()
    });
    match choice {
        ui::Choice::Boot(i) => match (mine.get(i), more.get(i.wrapping_sub(mine.len()))) {
            (Some(a), _) => Pick::Entry(a.clone()),
            (None, Some(&(plugin, v, _))) => Pick::Variant(at[g.head].clone(), plugin, v),
            (None, None) => Pick::Again,
        },
        ui::Choice::Edit(i) => mine.get(i).map_or(Pick::Again, |a| Pick::Edit(a.clone())),
        ui::Choice::Hot(h, _) => ended(h, Resume { picked: Some(n), touched: true, ..Default::default() }, at),
        ui::Choice::Shell(_) => shell(),
        _ => Pick::Again,
    }
}
