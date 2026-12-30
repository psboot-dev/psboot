//! What is picked in Settings, kept in psboot/config when the command line's `save` could write it too.
use crate::log;
use crate::opts::Policy;
use psboot_core::config;
use std::io;
use std::sync::Mutex;

/// A word of psboot/config by its key; without one, the key is taken out.
pub(crate) type Word = (&'static str, Option<String>);

/// Why what was picked last was not saved: a line under the menu.
static NOTE: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn note() -> Option<String> {
    NOTE.lock().unwrap().clone()
}

/// Whether a word may be saved: as the command line's `save`, which `console` says is there; why not when not.
fn saves(p: &Policy, console: bool) -> Result<(), &'static str> {
    match (p.locked, p.console && console) {
        (true, _) => Err("Secure Boot"),
        (false, false) => Err("no command line"),
        (false, true) => Ok(()),
    }
}

/// Whether the kernel's command line gives `psboot.<key>=`: an empty word takes it back, none does not.
pub(crate) fn on_kernel(key: &str) -> bool {
    psboot_rt::kernel_option(key.trim_start_matches("psboot.")).is_some_and(|v| !v.trim().is_empty())
}

/// Keeps `words`, `what` a person calls them; false: not saved, which [`note`] says why.
pub(crate) fn keep(what: &str, words: &[Word]) -> bool {
    let save = || -> io::Result<()> {
        let mut saved = None;
        for (key, word) in words {
            saved = config::save_word(key, word.as_deref())?.or(saved);
        }
        if let Some((f, d)) = saved {
            log!("{} on {}: {}", f.display(), d.display(), config::words().join(" "));
        }
        Ok(())
    };
    let note = match saves(&crate::policy(), crate::menu::console().is_some()) {
        Err(why) => Some(format!("{what} for this boot only: {why}")),
        Ok(()) => save().err().map(|e| format!("{what} for this boot only: {e}")),
    };
    if let Some(n) = &note {
        log!("{n}");
    }
    let kept = note.is_none();
    *NOTE.lock().unwrap() = note;
    kept
}

/// [`keep`] for `psboot.<key>=`, none for its default; one not saved holds for this boot.
pub(crate) fn option(what: &str, key: &'static str, value: Option<&str>) {
    let word = value.map(|v| format!("{key}={v}")).or_else(|| on_kernel(key).then(|| format!("{key}=")));
    if !keep(what, &[(key, word)]) {
        config::once(&format!("{key}={}", value.unwrap_or_default()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_only_where_save_could() {
        assert_eq!(saves(&Policy::new(false, true), true), Ok(()));
        assert_eq!(saves(&Policy::new(false, true), false), Err("no command line"));
        assert_eq!(saves(&Policy::new(false, false), true), Err("no command line"));
        assert_eq!(saves(&Policy::new(true, true), true), Err("Secure Boot"));
        assert_eq!(saves(&Policy::new(true, false), false), Err("Secure Boot"));
    }
}
