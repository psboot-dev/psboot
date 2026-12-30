//! What psboot's options say of an entry started from here, and its arguments.
use super::Why;
use alloc::string::String;
use alloc::vec::Vec;
use psboot_formats::bls::{self, Entry};
use psboot_formats::loader::{self, boolean, passed};

/// psboot's options that say nothing of a boot without a menu, or of one on UEFI.
const IDLE: [&str; 14] = [
    "menu",
    "wait",
    "quiet",
    "logo_log",
    "screen_top_offset",
    "theme",
    "text_theme",
    "ui",
    "rotate",
    "keymap",
    "kexec_device_timeout",
    "disk_first",
    "uefi",
    "direct",
];

/// The word a signed psboot.efi's command line has (psboot-build): under Secure Boot the OS gets it too.
pub const LOCKDOWN: &str = "lockdown=integrity";

/// What psboot's options say of an entry started from here.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Options {
    /// psboot.entry=.
    pub(super) entry: Option<String>,
    /// The arguments for every entry; [`LOCKDOWN`] is one.
    pub(super) pass: Vec<String>,
    /// psboot.count=always: psboot's Linux names the file it counted in the arguments.
    pub(super) counted: bool,
    /// SMBIOS' arguments for a kernel, as it gives them.
    pub(super) more: Option<String>,
    /// There is no psboot's Linux to leave an entry to.
    pub(super) alone: bool,
}

/// The options in `words`, if they allow it, the last word of a key counting and an empty one taking it back; `alone`
/// they always do. `sb`: under Secure Boot.
pub(super) fn allowed<'a>(words: impl Iterator<Item = &'a str>, sb: bool, alone: bool) -> Result<Options, Why> {
    let (mut on, mut other, mut dashes) = (true, Vec::new(), false);
    let mut o = Options { alone, ..Default::default() };
    for w in words {
        let (k, v) = w.split_once('=').map_or((w, None), |(k, v)| (k, Some(v)));
        dashes |= w == "--";
        match k.strip_prefix("psboot.") {
            Some("entry") => o.entry = v.map(String::from).or(o.entry),
            Some("direct") => on = v.map_or(Some(true), boolean).unwrap_or(on),
            Some("count") => o.counted = !alone && v == Some("always"),
            Some(k) if IDLE.contains(&k) => {}
            Some(k) => {
                other.retain(|o| *o != k);
                other.extend((v != Some("")).then_some(k));
            }
            None if passed(k, v.is_some(), dashes) => o.pass.push(w.into()),
            None => {}
        }
    }
    match (on, !other.is_empty()) {
        _ if alone => Ok(o),
        (false, _) => Err(""),
        (_, true) => Err("an option for psboot"),
        // The firmware would start any kernel; psboot's Linux, locked down, only a signed one.
        _ if !sb && o.pass.iter().any(|w| w == LOCKDOWN) => Err("a lockdown without Secure Boot"),
        _ => Ok(o),
    }
}

/// `e`'s arguments as psboot's Linux gives them, with those for every entry (`o.pass`). `own`: its UKI's command line,
/// which alone counts under Secure Boot (`sb`): nothing is added to it, as psboot's Linux adds nothing.
pub(super) fn arguments(e: &Entry, implied: bool, o: &Options, own: Option<&str>, sb: bool) -> Result<String, Why> {
    let given = if implied { String::new() } else { e.options.join(" ") };
    let lockdown = o.pass.iter().any(|w| w == LOCKDOWN);
    match own {
        Some(own) if sb && !own.trim().is_empty() => return Ok(if lockdown { String::new() } else { given }),
        // psboot's Linux gives it the entry's and the word, which its stub may not take.
        Some(_) if lockdown && !o.alone => return Err("a UKI without a command line of its own"),
        _ => {}
    }
    let mut v = match own {
        // One from the network, which no entry file has the line of.
        Some(own) if implied => own.split_whitespace().map(String::from).collect(),
        _ => bls::options(e),
    };
    let more = loader::lacking(&v, &o.pass);
    if more.is_empty() {
        return Ok(given);
    }
    loader::add(&mut v, more);
    Ok(v.join(" "))
}
#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;
    use psboot_formats::bls::parse_with;

    /// The entry and the arguments for every one.
    fn of(words: &str, sb: bool) -> Result<(String, String), Why> {
        allowed(words.split_whitespace(), sb, false).map(|o| (o.entry.unwrap_or_default(), o.pass.join(" ")))
    }

    #[test]
    fn options_that_allow_it() {
        let a = |s: &str| of(s, false);
        let ok = |entry: &str, pass: &str| Ok((entry.into(), pass.into()));
        assert_eq!([a(""), a("quiet loglevel=3 psboot.menu=0 psboot.theme=x")], [ok("", ""), ok("", "")]);
        assert_eq!(a("psboot.direct=0 psboot.direct psboot.entry=a psboot.entry=b"), ok("b", ""));
        assert_eq!(a("psboot.uefi=0 psboot.count=always"), ok("", ""));
        // Arguments for every entry, but what is psboot's own start's.
        assert_eq!(a("root=/dev/x rw nomodeset quiet a=1 psboot.wait=3 -- x"), ok("", "nomodeset a=1 x"));
        // Taken back: nothing to say.
        assert_eq!(a("psboot.direct=1 psboot.direct=0 x"), Err(""));
        // Another option of psboot's.
        let not = ["psboot.root=a", "psboot.plugin=1", "psboot.shell", "psboot.uefi.entry=a"];
        assert!(not.iter().all(|w| a(w).is_err_and(|e| !e.is_empty())));
        assert_eq!(a("psboot.remote=1 psboot.remote="), ok("", ""));
        assert!(a("psboot.remote= psboot.remote=1").is_err());
        assert!(allowed(["psboot.count=always"].into_iter(), false, false).is_ok_and(|o| o.counted));
        let alone = allowed("psboot.direct=0 psboot.root=a psboot.count=always x".split(' '), false, true).unwrap();
        assert_eq!((alone.counted, alone.pass), (false, vec!["x".to_string()]));
    }

    fn pass(words: &str) -> Options {
        Options { pass: words.split_whitespace().map(String::from).collect(), ..Default::default() }
    }

    #[test]
    fn arguments_for_every_entry() {
        let e =
            |options: &[&str]| Entry { options: options.iter().map(|o| o.to_string()).collect(), ..Default::default() };
        let of =
            |options: &[&str], own| arguments(&e(options), options.is_empty(), &pass("x y x a"), own, false).unwrap();
        // As psboot's Linux: each once, and the kernel's, not init's.
        assert_eq!(of(&["a  b", "c"], None), "a b c x y");
        assert_eq!(of(&["a -- b"], None), "a x y -- b");
        assert_eq!(of(&[], None), "x y a");
        // A UKI gets them after its own, which given ones replace; under Secure Boot its own are all it takes.
        let uki = |o: &Options, sb| arguments(&e(&["own line"]), true, o, Some("own line"), sb).unwrap();
        assert_eq!([uki(&pass("x"), false), uki(&pass(""), false), uki(&pass("x"), true)], ["own line x", "", ""]);
        // One from the network, whose line no entry file has.
        assert_eq!(arguments(&e(&[]), true, &pass("x"), Some("own line"), false).as_deref(), Ok("own line x"));
    }

    #[test]
    fn a_signed_psboots_lockdown() {
        assert_eq!(of("quiet loglevel=3 lockdown=integrity", true), Ok((String::new(), LOCKDOWN.into())));
        assert!(of("lockdown=integrity", false).is_err());

        let lockdown = |on| pass(if on { LOCKDOWN } else { "" });
        // As psboot's Linux: once, and the kernel's, not init's.
        let linux = |options: &str, on| {
            let e = parse_with(&format!("linux /k\n{options}"), || None, |_| {}).unwrap().unwrap();
            arguments(&e, e.options.is_empty(), &lockdown(on), None, true).unwrap()
        };
        assert_eq!(linux("options a  b\noptions c", true), "a b c lockdown=integrity");
        assert_eq!(linux("options a -- b", true), "a lockdown=integrity -- b");
        assert_eq!(linux("options lockdown=integrity a", true), "lockdown=integrity a");
        assert_eq!([linux("", true), linux("", false)], ["lockdown=integrity", ""]);
        assert_eq!(linux("options a  b", false), "a  b");

        // A UKI's own line is all it gets, with the word or not; one without a line is for psboot's Linux.
        let e = Entry { options: vec!["a".into()], ..Default::default() };
        let uki = |own, on| arguments(&e, false, &lockdown(on), Some(own), true);
        assert!(["x lockdown=integrity", "x", "x -- y"].iter().all(|own| uki(own, true).as_deref() == Ok("")));
        assert!(uki("", true).is_err() && uki(" ", true).is_err());
        assert_eq!(uki("x", false).as_deref(), Ok("a"));
        // Without psboot's Linux it is left to nothing: the entry's and the word, as that gives them.
        let alone = allowed([LOCKDOWN].into_iter(), false, true).unwrap();
        let uki = |own, sb| arguments(&e, false, &alone, Some(own), sb);
        assert_eq!([uki("", true).as_deref(), uki("x", false).as_deref()], [Ok("a lockdown=integrity"); 2]);
    }
}
