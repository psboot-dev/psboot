//! What the menu of psboot-stub left to this one: `psboot.open=`, on psboot's kernel's command line alone.
use crate::{Opts, bli, scratch};
use std::path::Path;

/// What to do first, for the menu to come after it.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Open {
    /// An entry that psboot-stub does not start, or an item's id; no menu.
    Boot(String),
    /// The editor of an entry.
    Edit(String),
    Advanced,
    Unlock,
    Shell,
    Themes,
}

/// It, and the partition of the entry by its GUID.
type Asked = (Open, Option<String>);

fn parsed(s: &str) -> Option<Asked> {
    let (what, of) = s.split_once(':').unwrap_or((s, ""));
    let (part, id) = of.split_once('/').map_or((None, of), |(p, id)| (Some(format!("PARTUUID={p}")), id));
    let open = match (what, id.is_empty()) {
        ("boot", false) => Open::Boot(id.into()),
        ("edit", false) => Open::Edit(id.into()),
        ("advanced", true) => Open::Advanced,
        ("unlock", true) => Open::Unlock,
        ("shell", true) => Open::Shell,
        ("themes", true) => Open::Themes,
        _ => return None,
    };
    Some((open, part))
}

fn asked() -> Option<Asked> {
    parsed(&psboot_rt::kernel_option("open")?)
}

/// `o` for it: the entry without a menu, or the menu without a countdown, which also comes when psboot starts `again`.
fn apply_to(o: &mut Opts, (open, part): Asked, again: bool) {
    o.root = part.or(o.root.take());
    (o.entry, o.menu) = match open {
        Open::Boot(id) if !again => (Some(id), Some(0)),
        _ => (None, Some(bli::FOREVER)),
    };
}

pub(crate) fn apply(o: &mut Opts) {
    if let Some(asked) = asked() {
        apply_to(o, asked, again());
    }
}

fn again() -> bool {
    Path::new(scratch::AGAIN).exists()
}

/// What the menu opens as it first shows.
pub(crate) fn first() -> Option<Open> {
    asked().map(|a| a.0).filter(|_| !again())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_stub_asks_for() {
        let of = |s: &str, again| {
            let mut o = Opts { menu: Some(5), ..Default::default() };
            apply_to(&mut o, parsed(s)?, again);
            Some((o.root, o.entry, o.menu))
        };
        let (root, id) = (Some("PARTUUID=a-1".to_string()), |s: &str| Some(s.to_string()));
        assert_eq!(of("boot:a-1/b.conf", false), Some((root.clone(), id("b.conf"), Some(0))));
        assert_eq!(of("boot:a-1/b.conf", true), Some((root.clone(), None, Some(bli::FOREVER))));
        assert_eq!(of("boot:auto-windows", false), Some((None, id("auto-windows"), Some(0))));
        assert_eq!(of("edit:a-1/b.conf", false), Some((root, None, Some(bli::FOREVER))));
        assert_eq!(of("advanced", false), Some((None, None, Some(bli::FOREVER))));
        assert_eq!([of("boot:", false), of("advanced:x", false), of("more", false)], [None, None, None]);
    }
}
