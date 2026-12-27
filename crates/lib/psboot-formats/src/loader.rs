//! What loader.conf and the Boot Loader Interface's variables ask of a boot, as systemd-boot takes them, and what
//! follows: whether a menu shows and which entry boots. Text in, a decision out: psboot reads the files and variables
//! from Linux, psboot-stub from UEFI.
use crate::bls::{key_values, named};
use alloc::string::String;
use alloc::vec::Vec;

/// A timeout of menu-force: the menu waits.
pub const FOREVER: u64 = u64::MAX;

/// A timeout of menu-disabled, as it is read: no menu, whatever key is held.
pub const DISABLED: u64 = u64::MAX - 1;

/// The pseudo-entry for the one booted last.
pub const SAVED: &str = "@saved";

/// loader.conf's keys for the items it may take away, in the order of `Conf::auto`.
const AUTO: [&str; 4] = ["auto-entries", "auto-firmware", "auto-reboot", "auto-poweroff"];

/// loader.conf's `reboot-on-error`: what follows an entry that did not start.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum OnError {
    /// Restart.
    Yes,
    /// Back to psboot's menu.
    No,
    /// Restart when the entry's boot was counted and it had tries left before it; the default, as systemd-boot's.
    Auto,
}

impl OnError {
    /// Whether to restart after an entry that did not start, `tries_left` before its boot was counted, if it was.
    pub fn restarts(self, tries_left: Option<u32>) -> bool {
        self == OnError::Yes || (self == OnError::Auto && tries_left.is_some_and(|l| l > 0))
    }
}

/// loader.conf's `secure-boot-enroll`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Off,
    Manual,
    IfSafe,
    Force,
}

/// loader.conf's secure-boot-enroll, -action and -timeout-sec.
pub struct Enroll {
    pub mode: Mode,
    pub shut_down: bool,
    /// Seconds to change one's mind where it is not safe; none: not asked.
    pub wait: Option<u64>,
}

pub struct Conf {
    pub preferred: Option<String>,
    pub default: Option<String>,
    pub menu: Option<u64>,
    /// `editor`: false takes the editor and the command line away.
    pub editor: bool,
    pub enroll: Enroll,
    /// auto-entries, auto-firmware, auto-reboot and auto-poweroff, where it says: psboot shows them all.
    pub auto: [Option<bool>; 4],
    pub on_error: OnError,
    pub beep: bool,
    /// `log-level`, as [`level`] numbers it.
    pub level: Option<u8>,
}

impl Default for Conf {
    fn default() -> Self {
        Conf {
            preferred: None,
            default: None,
            menu: None,
            editor: true,
            enroll: Enroll { mode: Mode::IfSafe, shut_down: false, wait: Some(15) },
            auto: [None; 4],
            on_error: OnError::Auto,
            beep: false,
            level: None,
        }
    }
}

impl Conf {
    /// Of loader.conf's `text`. A value it does not know keeps what an earlier line said.
    pub fn parse(text: &str) -> Conf {
        let mut c = Conf::default();
        for (k, v) in key_values(text) {
            match k {
                "preferred" => c.preferred = Some(v.into()),
                "default" => c.default = Some(v.into()),
                "timeout" => c.menu = timeout(v).or(c.menu),
                "editor" => c.editor = boolean(v).unwrap_or(c.editor),
                "beep" => c.beep = boolean(v).unwrap_or(c.beep),
                "log-level" => c.level = level(v).or(c.level),
                "reboot-on-error" => {
                    c.on_error = match (v, boolean(v)) {
                        ("auto", _) => OnError::Auto,
                        (_, Some(true)) => OnError::Yes,
                        (_, Some(false)) => OnError::No,
                        _ => c.on_error,
                    }
                }
                "secure-boot-enroll" => {
                    c.enroll.mode = match v {
                        "off" => Mode::Off,
                        "manual" => Mode::Manual,
                        "if-safe" => Mode::IfSafe,
                        "force" => Mode::Force,
                        _ => c.enroll.mode,
                    }
                }
                "secure-boot-enroll-action" => c.enroll.shut_down = v == "shutdown",
                "secure-boot-enroll-timeout-sec" => match (v, v.parse()) {
                    ("hidden", _) | (_, Ok(0)) => c.enroll.wait = None,
                    (_, Ok(s)) => c.enroll.wait = Some(s),
                    _ => {}
                },
                k => {
                    if let Some(n) = AUTO.iter().position(|a| *a == k) {
                        c.auto[n] = boolean(v).or(c.auto[n]);
                    }
                }
            }
        }
        c
    }
}

/// The value of `key` in loader.conf's `text`, the last that `f` takes.
pub fn last<'a, T>(text: &'a str, key: &str, f: impl Fn(&'a str) -> Option<T>) -> Option<T> {
    key_values(text).filter(|(k, _)| *k == key).filter_map(|(_, v)| f(v)).last()
}

/// The words of psboot's config `text`: a word that starts with a `#` makes the rest of its line a comment.
pub fn config_words(text: &str) -> impl Iterator<Item = &str> + Clone {
    text.lines().flat_map(|l| l.split_whitespace().take_while(|w| !w.starts_with('#')))
}

/// systemd-boot's timeout: seconds, or menu-force (the menu waits), menu-hidden (0: none, unless a key is held)
/// and menu-disabled ([`DISABLED`]).
pub fn timeout(t: &str) -> Option<u64> {
    match t {
        "menu-force" => Some(FOREVER),
        "menu-hidden" => Some(0),
        "menu-disabled" => Some(DISABLED),
        n => n.parse().ok(),
    }
}

/// systemd's boolean words, the case aside.
pub fn boolean(v: &str) -> Option<bool> {
    let is = |words: [&str; 6]| words.iter().any(|w| v.eq_ignore_ascii_case(w));
    match () {
        () if is(["1", "yes", "y", "true", "t", "on"]) => Some(true),
        () if is(["0", "no", "n", "false", "f", "off"]) => Some(false),
        () => None,
    }
}

/// A `log-level`'s number, as the kernel's.
pub fn level(name: &str) -> Option<u8> {
    let names = ["emerg", "alert", "crit", "err", "warning", "notice", "info", "debug"];
    names.iter().position(|n| *n == name).map(|l| l as u8)
}

/// What the interface's variables ask.
#[derive(Clone, Default)]
pub struct Asked {
    /// LoaderEntryOneShot.
    pub entry: Option<String>,
    /// LoaderConfigTimeoutOneShot, as [`Asked::once`] reads it.
    pub menu_once: Option<u64>,
    /// LoaderEntryPreferred.
    pub preferred: Option<String>,
    /// LoaderEntryDefault.
    pub default: Option<String>,
    /// LoaderConfigTimeout.
    pub menu: Option<u64>,
    /// LoaderEntryLastBooted.
    pub last: Option<String>,
}

impl Asked {
    /// LoaderConfigTimeoutOneShot shows the menu: with no time, the menu waits.
    pub fn once(text: &str) -> Option<u64> {
        timeout(text).map(|t| if t == 0 || t == DISABLED { FOREVER } else { t })
    }
}

/// An entry asked for: by the id systemd-boot gives it, which may be a glob, or by psboot's.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub name: String,
    /// Not one out of tries (LoaderEntryPreferred).
    pub good: bool,
    /// For this boot only: it may also be to restart or shut down.
    pub once: bool,
}

impl Want {
    /// Whether it is the entry with psboot's `id` and systemd-boot's `loader_id` ([`named`]); `dead`: out of tries.
    pub fn is(&self, id: &str, loader_id: &str, dead: bool) -> bool {
        named(id, loader_id, &self.name) && !(self.good && dead)
    }
}

/// What a boot does.
#[derive(Debug, PartialEq)]
pub struct Choice {
    /// The entry asked for by name.
    pub entry: Option<String>,
    /// `entry` is for this boot only.
    pub once: bool,
    /// Where the menu starts when no entry is named, the first of them there is, in systemd-boot's order: the
    /// preferred entry that has tries left, the variable's before loader.conf's, then the default one.
    pub default: Vec<Want>,
    /// Seconds the menu waits; 0: no menu.
    pub menu: u64,
    /// The 0 is systemd-boot's hidden menu, which a held key shows, not psboot.menu='s.
    pub hidden: bool,
}

/// Of psboot's own options, `entry` (psboot.entry=) and `menu` (psboot.menu=), the variables and loader.conf: the
/// entry once before psboot.entry=; the timeout once before psboot.menu=, and the variable's and loader.conf's
/// after it.
pub fn choose(entry: Option<String>, menu: Option<u64>, a: &Asked, c: &Conf) -> Choice {
    let want = |name: &Option<String>, good| {
        let name = if name.as_deref() == Some(SAVED) { a.last.clone() } else { name.clone() };
        name.map(|name| Want { name, good, once: false })
    };
    let wants = [want(&a.preferred, true), want(&c.preferred, true), want(&a.default, false), want(&c.default, false)];
    // Nothing says: systemd-boot's own 0.
    let (own, theirs) = (a.menu_once.or(menu), a.menu.or(c.menu).unwrap_or(0));
    let t = own.unwrap_or(theirs);
    Choice {
        entry: a.entry.clone().or(entry),
        once: a.entry.is_some(),
        default: wants.into_iter().flatten().collect(),
        menu: if t == DISABLED { 0 } else { t },
        hidden: own.is_none() && theirs == 0,
    }
}

/// Whether the default is the entry booted last, and LoaderEntryLastBooted is to be kept: systemd-boot writes it then
/// only.
pub fn saving(a: &Asked, c: &Conf) -> bool {
    a.default.as_deref().or(c.default.as_deref()) == Some(SAVED)
}

/// StubNotDirect where psboot-stub starts plain entries itself, but a person asked for the menu this once: by a key, or
/// by LoaderConfigTimeoutOneShot.
pub const MENU_ASKED: &str = "the menu was asked for, for this boot only";

/// Words of psboot's own command line that are its kernel's, quiet for its logo (psboot-build's UKI has them): an
/// entry's say how quiet its boot is.
const NOT_PASSED: [&str; 2] = ["quiet", "loglevel"];

/// The kernel's words with a value about psboot's own start (its root, init, initrd, image): no entry takes them.
const ROOT_AND_INIT: [&str; 9] =
    ["root", "rootflags", "rootfstype", "rootwait", "rootdelay", "init", "rdinit", "initrd", "BOOT_IMAGE"];

/// Whether a word of psboot's own command line that is no option of psboot's, `key` with a value or without, is for
/// every entry's kernel. `dashes`: after a `--`.
pub fn passed(key: &str, value: bool, dashes: bool) -> bool {
    match value {
        // "--" would hand the rest to systemd.
        false if ["--", "rw", "ro", "rootwait"].contains(&key) => false,
        true if ROOT_AND_INIT.contains(&key) => false,
        // After "--" the system's.
        _ => dashes || !NOT_PASSED.contains(&key),
    }
}

/// Those of `more`, arguments for every entry, that an entry's `options` lack, each once.
pub fn lacking<'a>(options: &[String], more: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for w in more {
        if !options.contains(w) && !v.contains(w) {
            v.push(w.clone());
        }
    }
    v
}

/// `more` at the end of the kernel's arguments in `options`: before a `--`, after which they are init's.
pub fn add(options: &mut Vec<String>, more: impl IntoIterator<Item = String>) {
    let at = options.iter().position(|a| a == "--").unwrap_or(options.len());
    options.splice(at..at, more);
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn words_for_every_entry() {
        assert!(
            passed("mitigations", true, false) && passed("nomodeset", false, false) && passed("root", false, false)
        );
        assert!(["--", "rw", "ro", "rootwait", "quiet"].iter().all(|k| !passed(k, false, false)));
        assert!(["root", "init", "BOOT_IMAGE", "loglevel"].iter().all(|k| !passed(k, true, false)));
        assert!(passed("quiet", false, true) && !passed("root", true, true));
    }

    #[test]
    fn a_restart_after_an_entry_that_did_not_start() {
        // When asked for, or its boot was counted and tries are left.
        assert!(OnError::Yes.restarts(None) && OnError::Auto.restarts(Some(2)));
        assert!(!OnError::Auto.restarts(Some(0)) && !OnError::Auto.restarts(None) && !OnError::No.restarts(Some(2)));
    }

    #[test]
    fn loader_conf() {
        let c = Conf::parse;
        assert_eq!(c("secure-boot-enroll-timeout-sec 5\n").enroll.wait, Some(5));
        let e =
            c("secure-boot-enroll force\nsecure-boot-enroll-action shutdown\nsecure-boot-enroll-timeout-sec hidden\n")
                .enroll;
        assert_eq!((e.mode, e.shut_down, e.wait), (Mode::Force, true, None));
        let e = c("").enroll;
        assert_eq!((e.mode, e.shut_down, e.wait), (Mode::IfSafe, false, Some(15)));
        // A word it does not know keeps what an earlier line said, as systemd-boot does.
        assert_eq!(c("secure-boot-enroll off\nsecure-boot-enroll of\n").enroll.mode, Mode::Off);
        assert_eq!(c("secure-boot-enroll off\nsecure-boot-enroll if-safe\n").enroll.mode, Mode::IfSafe);
        assert_eq!(c("reboot-on-error yes").on_error, OnError::Yes);
        assert_eq!(c("reboot-on-error no").on_error, OnError::No);
        assert_eq!((c("reboot-on-error x").on_error, c("").on_error), (OnError::Auto, OnError::Auto));
        assert!(!c("editor no").editor && c("").editor && c("editor yes").editor);
        assert_eq!(c("auto-reboot no\nauto-entries off\n").auto, [Some(false), None, Some(false), None]);
        let l = c("beep yes\nlog-level warning\nlog-level loud\n");
        assert_eq!((l.beep, l.level), (true, Some(4)));
        assert_eq!((c("").beep, c("").level, c("beep x").beep), (false, None, false));
        // Lines as an entry's: quotes go, a comment and a key without a value say nothing.
        let q = c(" default\t\"a b\"\r\n#timeout 4\ntimeout '7'\ntimeout\ntimeouts 5\n");
        assert_eq!((q.default.as_deref(), q.menu), (Some("a b"), Some(7)));
        assert_eq!(c("timeout 5\ntimeout 5s\n").menu, Some(5));
        assert_eq!(last("k 1\nk x\nj 2\n", "k", |v| v.parse::<u32>().ok()), Some(1));
    }

    #[test]
    fn a_configs_words_and_comments() {
        let w = |t| config_words(t).collect::<Vec<_>>();
        assert_eq!(w("a=1 b\r\n# psboot.menu=5\n\tc #d e\n#f\ng#h"), ["a=1", "b", "c", "g#h"]);
        assert!(w("").is_empty() && w("#").is_empty());
    }

    #[test]
    fn timeouts() {
        assert_eq!(
            ["menu-force", "menu-hidden", "menu-disabled", "5", "x"].map(timeout),
            [Some(FOREVER), Some(0), Some(DISABLED), Some(5), None]
        );
        assert_eq!(
            ["0", "menu-disabled", "menu-force", "5", "x"].map(Asked::once),
            [Some(FOREVER), Some(FOREVER), Some(FOREVER), Some(5), None]
        );
    }

    #[test]
    fn what_was_asked_and_the_options() {
        let s = |s: &str| Some(String::from(s));
        let a = |entry: Option<&str>, menu_once, default: Option<&str>, menu| Asked {
            entry: entry.map(String::from),
            menu_once,
            preferred: None,
            default: default.map(String::from),
            menu,
            last: s("last.conf"),
        };
        let names = |c: &Choice| c.default.iter().map(|w| (w.name.clone(), w.good)).collect::<Vec<_>>();
        let named = |n: &str, good| (String::from(n), good);
        let none = Conf::default();
        let x = choose(s("cmdline"), Some(3), &a(Some("once"), None, Some("def"), Some(9)), &none);
        assert_eq!((x.entry.as_deref(), x.once, x.menu), (Some("once"), true, 3));
        assert_eq!(names(&x), [named("def", false)]);
        let x = choose(None, None, &a(None, None, None, Some(9)), &none);
        assert_eq!((x.entry, x.menu), (None, 9));
        assert_eq!(choose(None, Some(0), &a(None, Some(FOREVER), None, Some(9)), &none).menu, FOREVER);
        // loader.conf after the variables; @saved is the entry booted last.
        let c = Conf::parse("# c\ntimeout 4\ndefault @saved\n");
        let x = choose(None, None, &a(None, None, None, None), &c);
        assert_eq!((names(&x), x.menu), (vec![named("last.conf", false)], 4));
        let x = choose(s("cmdline"), Some(2), &a(None, None, Some("def"), None), &c);
        assert_eq!((x.entry.as_deref(), x.once, x.menu), (Some("cmdline"), false, 2));
        assert_eq!(names(&x), [named("def", false), named("last.conf", false)]);
        // The preferred entries first, which pass over one out of tries: the variable's, then loader.conf's.
        let c = Conf::parse("preferred conf-*\ndefault @saved\n");
        let x = choose(None, None, &Asked { preferred: s("@saved"), ..a(None, None, None, None) }, &c);
        assert_eq!(names(&x), [named("last.conf", true), named("conf-*", true), named("last.conf", false)]);
        assert!(x.default[1].is("", "conf-1.conf", false) && !x.default[1].is("", "conf-1.conf", true));
        assert!(x.default[2].is("", "last.conf", true) && !x.default[2].is("", "conf-1.conf", false));
        // systemd-boot's hidden menu is a 0 of the variable's or loader.conf's: not psboot.menu=0, not menu-disabled.
        let hidden = |menu, var, conf| {
            let x = choose(None, menu, &a(None, None, None, var), &Conf::parse(conf));
            (x.menu, x.hidden)
        };
        assert_eq!(hidden(None, None, "timeout 0"), (0, true));
        assert_eq!(hidden(None, Some(0), "timeout 5"), (0, true));
        assert_eq!(hidden(None, None, "timeout menu-disabled"), (0, false));
        assert_eq!(hidden(Some(0), None, "timeout menu-hidden"), (0, false));
        assert_eq!(hidden(None, None, ""), (0, true));
        let x = choose(None, None, &a(None, Some(FOREVER), None, Some(0)), &none);
        assert_eq!((x.menu, x.hidden), (FOREVER, false));
    }
}
