//! What the menu of psboot-stub left to this one: `psboot.open=`, on psboot's kernel's command line alone.
use crate::{Opts, Want, bli, scratch};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// Why the entry to boot is not to be had: the menu comes in its place.
static GONE: OnceLock<String> = OnceLock::new();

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
    (o.on, o.entry, o.menu) = match open {
        Open::Boot(id) if !again => (part, Some(id), Some(0)),
        _ => (None, None, Some(bli::FOREVER)),
    };
}

pub(crate) fn apply(o: &mut Opts) {
    if let Some(asked) = asked() {
        apply_to(o, asked, again() || gone().is_some());
    }
}

fn again() -> bool {
    Path::new(scratch::AGAIN).exists()
}

/// The entry to boot, or the item, while nothing kept it from it: that one, whatever else asks for another.
pub(crate) fn picked() -> Option<Want> {
    match asked()?.0 {
        Open::Boot(name) if !again() && gone().is_none() => Some(Want { name, good: false, once: true }),
        _ => None,
    }
}

/// `why` what [`picked`] names is not to be had.
pub(crate) fn give_up(why: String) {
    let _ = GONE.set(why);
}

pub(crate) fn gone() -> Option<&'static str> {
    GONE.get().map(String::as_str)
}

/// What the menu opens as it first shows, once.
pub(crate) fn first() -> Option<Asked> {
    static OPENED: AtomicBool = AtomicBool::new(false);
    asked().filter(|_| !again() && !OPENED.swap(true, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_stub_asks_for() {
        let of = |s: &str, again| {
            let mut o = Opts { menu: Some(5), root: Some("UUID=1".into()), ..Default::default() };
            apply_to(&mut o, parsed(s)?, again);
            assert_eq!(o.root.as_deref(), Some("UUID=1"));
            Some((o.on, o.entry, o.menu))
        };
        let id = |s: &str| Some(s.to_string());
        assert_eq!(of("boot:a-1/b.conf", false), Some((id("PARTUUID=a-1"), id("b.conf"), Some(0))));
        assert_eq!(of("boot:a-1/b.conf", true), Some((None, None, Some(bli::FOREVER))));
        assert_eq!(of("boot:auto-efi-shell", false), Some((None, id("auto-efi-shell"), Some(0))));
        assert_eq!(of("edit:a-1/b.conf", false), Some((None, None, Some(bli::FOREVER))));
        assert_eq!(of("advanced", false), Some((None, None, Some(bli::FOREVER))));
        assert_eq!([of("boot:", false), of("advanced:x", false), of("more", false)], [None, None, None]);
    }

    #[test]
    fn every_word_of_the_stubs() {
        for w in psboot_formats::loader::open::ALL {
            assert!(parsed(w).is_some() || parsed(&format!("{w}:a-1/b.conf")).is_some(), "{w}");
        }
    }
}
