use crate::{Plugin, bli, cmdline, kexec, log, plugins};
use std::fs;

/// What may change what boots. Locked down (Secure Boot) kexec takes only signed kernels, which boot as they
/// are, and there is no editor or command line; loader.conf's `editor no` takes those two away, as in systemd-boot.
/// What the two run refuses on its own too when locked down: a second lock, which nothing reaches.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Policy {
    pub locked: bool,
    /// `e`: an entry changed for this boot.
    pub edit: bool,
    /// `c`: the command line.
    pub console: bool,
    /// psboot.shell, sh, and modules loaded by hand.
    pub shell: bool,
    /// Kernel arguments from psboot's command line, psboot/config and PsbootOptionsOneShot.
    pub extra_args: bool,
    /// A kernel typed at the command line or handed over by a plugin.
    pub typed_boot: bool,
}

impl Policy {
    pub const fn new(locked: bool, editor: bool) -> Policy {
        let free = !locked;
        Policy {
            locked,
            edit: editor && free,
            console: editor && free,
            shell: free,
            extra_args: free,
            typed_boot: free,
        }
    }
}

pub(crate) fn policy() -> Policy {
    Policy::new(kexec::locked_down(), bli::editor())
}

/// psboot's kernel's own, quiet for its logo (psboot-build's UKI has them): the entry's say how quiet its boot is.
const NOT_PASSED: [&str; 2] = ["quiet", "loglevel"];

/// The kernel's words with a value about psboot's own start (its root, init, initrd, image): no entry takes them.
const ROOT_AND_INIT: [&str; 9] =
    ["root", "rootflags", "rootfstype", "rootwait", "rootdelay", "init", "rdinit", "initrd", "BOOT_IMAGE"];

/// An entry asked for: by the id systemd-boot gives it, which may be a glob, or by psboot's.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Want {
    pub name: String,
    /// Not one out of tries (LoaderEntryPreferred).
    pub good: bool,
    /// For this boot only: it may also be to restart or shut down.
    pub once: bool,
}

/// What the command line asks of the boot loader ([`OWN`] names every option); a plugin reads its own with
/// [`psboot_core::option`]. `pass` is for the entry's kernel.
#[derive(Default)]
pub struct Opts {
    pub root: Option<String>,
    pub(crate) entry: Option<String>,
    /// `entry` is for this boot only (LoaderEntryOneShot).
    pub(crate) once: bool,
    /// What the menu starts on, the first of them there is: LoaderEntryPreferred, LoaderEntryDefault and
    /// loader.conf's ([`bli`]).
    pub(crate) default: Vec<Want>,
    /// Seconds the boot menu waits; 0: no menu, [`bli::FOREVER`]: no countdown; none: nothing says yet, and
    /// [`bli::apply`] makes it systemd-boot's own, the hidden menu.
    pub(crate) menu: Option<u64>,
    /// The 0 is systemd-boot's timeout, not psboot.menu=: a key held as psboot starts shows the menu.
    pub(crate) hidden: bool,
    pub wait: Option<u64>,
    pub(crate) shell: bool,
    pub(crate) pass: Vec<String>,
}

impl Opts {
    pub(crate) fn menu_secs(&self) -> u64 {
        self.menu.unwrap_or(0)
    }
}

pub(crate) fn opts() -> Opts {
    let allowed = policy();
    let (all, kernel) = (cmdline(), psboot_rt::kernel_cmdline());
    // Locked down, the disk's words come first ([`cmdline`]) and add no kernel arguments: only psboot's options.
    let unsigned = match allowed.locked {
        true => all.split_whitespace().count().saturating_sub(kernel.split_whitespace().count()),
        false => 0,
    };
    let added = stub_added(&kernel, stub_added_var().as_deref());
    parsed(&all, unsigned, added, allowed.shell)
}

/// The options and the entry's arguments in the words of `all`: the first `unsigned` ones are the disk's when locked
/// down, the `added` ones after them psboot-stub's.
fn parsed(all: &str, unsigned: usize, added: usize, shell: bool) -> Opts {
    let stub = unsigned..unsigned + added;
    let (mut o, mut dashes) = (Opts::default(), false);
    for (n, arg) in all.split_whitespace().enumerate() {
        let (k, v) = psboot_rt::key_value(arg);
        dashes |= n >= unsigned && arg == "--";
        match (own(k), v) {
            _ if stub.contains(&n) => {}
            (Some("root"), Some(v)) => o.root = Some(v.into()),
            (Some("entry"), Some(v)) => o.entry = Some(v.into()),
            (Some("menu"), Some(v)) => o.menu = v.parse().ok().or(o.menu),
            (Some("wait"), Some(v)) => o.wait = v.parse().ok(),
            (Some("shell"), v) => o.shell = psboot_rt::switch(v).map_or(o.shell, |on| on && shell),
            (Some(_), _) => {}
            // "--" would hand the rest to systemd.
            (None, None) if ["--", "rw", "ro", "rootwait"].contains(&k) => {}
            (None, Some(_)) if ROOT_AND_INIT.contains(&k) => {}
            // After "--" the system's, whatever a plugin says.
            (None, _)
                if !dashes && (NOT_PASSED.contains(&k) || plugins().iter().any(|p| p.not_passed().contains(&k))) => {}
            (None, _) if n >= unsigned => o.pass.push(arg.into()),
            (None, _) => {}
        }
    }
    o
}

/// How many words at the start of psboot's kernel command line psboot-stub added (`lockdown=integrity` under Secure
/// Boot, `nr_cpus=1` on an arm64 spin-table machine): those `added` names, when the line starts with them.
fn stub_added(kernel: &str, added: Option<&str>) -> usize {
    let added: Vec<&str> = added.unwrap_or_default().split_whitespace().collect();
    match kernel.split_whitespace().take(added.len()).eq(added.iter().copied()) {
        true => added.len(),
        false => 0,
    }
}

/// psboot-stub's StubOptionsAdded, set this boot: volatile, for boot and runtime services.
fn stub_added_var() -> Option<String> {
    use psboot_rt::efivar::{PSBOOT, name, path};
    let v = fs::read(path(&name("StubOptionsAdded", PSBOOT))).ok()?;
    Some(psboot_chain::load::text(v.strip_prefix(&6u32.to_le_bytes()[..])?).0)
}

/// `psboot.<key>=` that says where the boot comes from or goes: locked down, only the kernel's command line's.
#[cfg(any(feature = "net", feature = "handoff"))]
pub(crate) fn signed_option(key: &str) -> Option<String> {
    if policy().locked { psboot_rt::kernel_option(key) } else { psboot_core::option(key) }
}

/// `key` without psboot.: one of psboot's own.
fn own(key: &str) -> Option<&str> {
    key.strip_prefix("psboot.")
}

/// psboot's own `psboot.<key>` options and the menu's.
#[cfg_attr(not(feature = "commands"), allow(dead_code))]
pub(crate) const OWN: [&str; 12] = [
    "root",
    "entry",
    "menu",
    "wait",
    "shell",
    "count",
    "theme",
    "ui",
    "rotate",
    "keymap",
    "kexec_device_timeout",
    "disk_first",
];

/// Every `psboot.<key>` option psboot/config takes: [`OWN`], then `plugins`'.
#[cfg_attr(not(feature = "commands"), allow(dead_code))]
pub(crate) fn options_of(plugins: &[&'static dyn Plugin]) -> Vec<&'static str> {
    OWN.into_iter().chain(plugins.iter().flat_map(|p| p.options().iter().copied())).collect()
}

#[cfg_attr(not(feature = "commands"), allow(dead_code))]
pub(crate) fn options() -> Vec<&'static str> {
    options_of(plugins())
}

/// PsbootOptionsOneShot's words ([`bli`]): psboot's join its command line for this boot, so the options and the
/// plugins see them; returns the others, kernel arguments for the entry booted: locked down, none.
pub(crate) fn one_shot(args: &str) -> Vec<String> {
    log!("{} for this boot: {args}", psboot_rt::efivar::OPTIONS_ONE_SHOT);
    let key = psboot_core::config::key;
    let (mine, more): (Vec<&str>, Vec<&str>) = args.split_whitespace().partition(|a| own(key(a)).is_some());
    mine.into_iter().for_each(psboot_core::config::once);
    let more: Vec<String> = more.into_iter().map(String::from).collect();
    if !policy().extra_args && !more.is_empty() {
        log!("Secure Boot: {} left out", more.join(" "));
        return vec![];
    }
    more
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policies() {
        let p = |locked, editor| {
            let p = Policy::new(locked, editor);
            (p.edit, p.console, p.shell, p.extra_args, p.typed_boot)
        };
        assert_eq!(p(false, true), (true, true, true, true, true));
        assert_eq!(p(false, false), (false, false, true, true, true));
        assert_eq!(p(true, true), (false, false, false, false, false), "locked down: no command line");
        assert_eq!(p(true, false), (false, false, false, false, false));
    }

    #[test]
    fn the_disks_words_do_not_steer_the_signed_ones() {
        let pass = |all: &str, unsigned| parsed(all, unsigned, 0, false).pass.join(" ");
        assert_eq!(pass("disk=1 -- quiet a=1", 2), "a=1");
        assert_eq!(pass("disk=1 -- a=1 -- quiet", 2), "a=1 quiet");
        assert_eq!(pass("a=1 -- quiet", 0), "a=1 quiet");
    }

    #[test]
    fn the_stubs_words_are_not_passed_on() {
        let added = Some("lockdown=integrity");
        assert_eq!(stub_added("lockdown=integrity quiet psboot.menu=5", added), 1);
        // A UKI's own .cmdline has it, not first, or it is the only one: the stub added nothing.
        assert_eq!(stub_added("quiet lockdown=integrity", added), 0);
        assert_eq!(stub_added("lockdown=integrity quiet", None), 0);
        assert_eq!(stub_added("lockdown=integrity quiet", Some("")), 0);
        assert_eq!(stub_added("lockdown=integrity", Some("lockdown=integrity nr_cpus=1")), 0);
        let both = Some("lockdown=integrity nr_cpus=1");
        assert_eq!(stub_added("lockdown=integrity nr_cpus=1 quiet nr_cpus=1", both), 2);
        assert_eq!(stub_added("nr_cpus=1 quiet", Some("nr_cpus=1")), 1);
    }

    #[test]
    fn one_shot_words() {
        let more = one_shot("psboot.hop=0 quiet psboot.uefi=0 loglevel=7");
        if policy().extra_args {
            assert_eq!(more, ["quiet", "loglevel=7"]);
        }
        let line = psboot_core::config::once_words().join(" ");
        assert_eq!(line, "psboot.hop=0 psboot.uefi=0");
        // Locked down, the kernel's own words win.
        let kernel = psboot_rt::kernel_cmdline();
        match policy().locked {
            true => assert!(cmdline().starts_with(&line) && cmdline().ends_with(&kernel)),
            false => assert!(cmdline().starts_with(&kernel) && cmdline().ends_with(&line)),
        }
        assert_eq!(psboot_core::option("uefi").as_deref(), Some("0"));
    }
}
