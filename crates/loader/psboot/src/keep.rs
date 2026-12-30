//! What is picked in Settings, kept in psboot/config when the command line's `save` could write it too.
use crate::log;
use crate::opts::Policy;
use psboot_core::config;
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
    match (p.locked, p.console, console) {
        (true, ..) => Err("Secure Boot"),
        (_, false, _) => Err("loader.conf's editor no"),
        (.., false) => Err("no command line"),
        _ => Ok(()),
    }
}

/// Whether the kernel's command line gives `psboot.<key>=`: an empty word takes it back, none does not.
pub(crate) fn on_kernel(key: &str) -> bool {
    psboot_rt::kernel_option(key.trim_start_matches("psboot.")).is_some_and(|v| !v.trim().is_empty())
}

/// Saves `words`, all or none; why not when not.
pub(crate) fn save(words: &[Word]) -> Result<(), String> {
    saves(&crate::policy(), crate::menu::console().is_some())?;
    if let Some((f, d)) = config::save_words(words).map_err(|e| e.to_string())? {
        log!("{} on {}: {}", f.display(), d.display(), config::words().join(" "));
    }
    Ok(())
}

/// [`save`] for `words` that hold for this boot all the same, `what` a person calls them; false: not saved, which
/// [`note`] says why.
pub(crate) fn keep(what: &str, words: &[Word]) -> bool {
    let note = save(words).err().map(|why| format!("{what} for this boot only: {why}"));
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
        assert_eq!(saves(&Policy::new(false, false), true), Err("loader.conf's editor no"));
        assert_eq!(saves(&Policy::new(true, true), true), Err("Secure Boot"));
        assert_eq!(saves(&Policy::new(true, false), false), Err("Secure Boot"));
    }
}
