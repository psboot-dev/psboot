//! A platform's installer program ([`main_with`]): its command line, the commands every installer has, the words the
//! installer runs its own program with, and the copy in the runtime that does the platform's steps for the method.
use crate::config::{self, Config};
use crate::platform::{Platform, platform, set};
use crate::runtime::PLATFORM;
use crate::{Res, auto, kernel, log, me, method, store};
use std::path::Path;
use std::process::exit;
use std::sync::OnceLock;

/// sysexits.h's EX_USAGE. Not [`crate::EXIT_NO_NETWORK`].
const EXIT_USAGE: i32 = 64;

/// What a platform's installer program has beyond every installer's, beside its [`Platform`].
pub trait Program: Sync {
    /// Its command, which a usage error starts with: `ps5-install`.
    fn command(&self) -> &'static str;
    /// What `--help` prints, and a usage error after its message.
    fn usage(&self) -> &'static str;
    /// Its own options: each name, and whether it takes a value. Every installer has `-y`/`--yes`, `-h`/`--help`,
    /// `--to`, `--live`, `--settings`, `--net` and, for `kernel` alone, `--channel` ([`Args`]).
    fn options(&self) -> &'static [(&'static str, bool)] {
        &[]
    }
    /// psboot-registry's hooks: by default its lines in the log and its downloads' progress
    /// ([`crate::registry_hooks`]).
    fn registry_hooks(&self) -> psboot_registry::Hooks {
        crate::registry_hooks()
    }
    /// What the copy in the runtime says when a step the method asked for failed: by default `<command>: <error>` on
    /// stderr.
    fn step_failed(&self, e: &str) {
        eprintln!("{}: {e}", self.command());
    }
    /// The kernel bundle `kernel` fetches when the environment names none ([`crate::kernel`]).
    /// The platform's by default.
    fn kernel_bundle(&self, a: &Args) -> Option<String> {
        let _ = a;
        platform().kernel_bundle().map(|b| b.image)
    }
    /// Who signs it. The platform's by default; None: whoever the running bundle names, if any.
    fn kernel_signer(&self, a: &Args) -> Option<String> {
        let _ = a;
        platform().kernel_signer()
    }
    /// The bundles in place of it, which its signer signs too ([`Platform::kernel_variants`]). The platform's by default.
    fn kernel_variants(&self, a: &Args) -> Res<Vec<(String, String)>> {
        let _ = a;
        Ok(platform().kernel_variants())
    }
    /// Before every command but `kernel`: the platform's own config read. A failure ends the program.
    fn setup(&self, a: &Args) -> Res {
        let _ = a;
        Ok(())
    }
    /// What its options change of the installer's [`Config`].
    fn config(&self, a: &Args, c: &mut Config) {
        let _ = (a, c);
    }
    /// Its own commands: Some, with the result, for one of them. Any user runs it: a command that needs root says so
    /// with [`as_root`].
    fn run(&self, a: &Args, words: &[&str]) -> Option<Res>;
}

/// The command line: the options every installer has, the program's own, and the words.
#[derive(Default)]
pub struct Args {
    pub yes: bool,
    pub help: bool,
    pub live: bool,
    pub to: Option<String>,
    pub channel: Option<String>,
    pub settings: Option<String>,
    pub net: Option<String>,
    /// What is not an option; after `method`, everything.
    pub words: Vec<String>,
    /// The program's own options as given, in order: a switch without a value.
    own: Vec<(&'static str, Option<String>)>,
}

impl Args {
    /// `argv` without the program's name, `own` the program's options ([`Program::options`]).
    pub fn parse(argv: impl IntoIterator<Item = String>, own: &'static [(&'static str, bool)]) -> Res<Args> {
        let mut a = Args::default();
        let mut argv = argv.into_iter();
        while let Some(arg) = argv.next() {
            if a.words.first().is_some_and(|w| w == "method") {
                a.words.push(arg);
                a.words.extend(argv);
                break;
            }
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
                _ => (arg.as_str(), None),
            };
            let mut value = || inline.clone().or_else(|| argv.next()).ok_or_else(|| format!("{name} needs a value"));
            let switch = || inline.is_none().then_some(true).ok_or_else(|| format!("{name} takes no value"));
            match name {
                "-y" | "--yes" => a.yes = switch()?,
                "--live" => a.live = switch()?,
                "-h" | "--help" => a.help = switch()?,
                "--to" => a.to = Some(value()?),
                "--channel" => a.channel = Some(value()?),
                "--settings" => a.settings = Some(value()?),
                "--net" => a.net = Some(value()?),
                "--" => {
                    a.words.extend(argv);
                    break;
                }
                n => match own.iter().find(|(o, _)| *o == n) {
                    Some(&(o, true)) => a.own.push((o, Some(value()?))),
                    Some(&(o, false)) => a.own.push((o, switch().map(|_| None)?)),
                    None if n.starts_with('-') && n.len() > 1 => return Err(format!("unknown option {n}")),
                    None => a.words.push(arg),
                },
            }
        }
        Ok(a)
    }

    /// Whether the program's switch `name` was given.
    pub fn switch(&self, name: &str) -> bool {
        self.own.iter().any(|(o, _)| *o == name)
    }

    /// The value of the program's option `name`, the last one given.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.own.iter().rev().find(|(o, _)| *o == name).and_then(|(_, v)| v.as_deref())
    }
}

static PROGRAM: OnceLock<&'static dyn Program> = OnceLock::new();

/// The message, then the program's usage, and exit status 64.
pub fn usage_error(msg: &str) -> ! {
    let p = PROGRAM.get().expect("main_with sets the program first");
    eprintln!("{}: {msg}\n\n{}", p.command(), p.usage());
    exit(EXIT_USAGE)
}

/// Root's, or the error a command that writes to drives gives another user.
pub fn as_root() -> Res {
    match unsafe { libc::geteuid() } {
        0 => Ok(()),
        _ => Err("run as root".into()),
    }
}

/// A platform's installer program, `platform` with `program`: as the copy in the runtime, the step the method asks
/// for; else the command its command line names, the program's own ([`Program::run`]) or one every installer has:
/// `store IMAGE --to DRIVE`, `kernel [ROOT] [--channel NAME]`, `kernel --to DIR`, `method ARGS...`, `auto ROOT`, `clock`,
/// and the words the installer runs its own program with ([`crate::dispatch`]). An error is a line of the log and exit status 1.
pub fn main_with(platform: &'static dyn Platform, program: &'static dyn Program) -> ! {
    let _ = PROGRAM.set(program);
    set(platform);
    // The copy in the runtime, which a method runs for the platform's steps: they need no configuration.
    if me() == Path::new(PLATFORM) {
        let step: Vec<String> = std::env::args().skip(1).collect();
        if step == ["env"] {
            platform.env().iter().for_each(|(k, v)| println!("{k}={v}"));
        } else if let Err(e) = platform.step(&step) {
            program.step_failed(&e);
            exit(1);
        }
        exit(0);
    }
    let a = Args::parse(std::env::args().skip(1), program.options()).unwrap_or_else(|e| usage_error(&e));
    if a.help {
        println!("{}", program.usage());
        exit(0);
    }
    let words: Vec<&str> = a.words.iter().map(String::as_str).collect();
    // In an OS too, which has no installer config. Writes where its user may; its downloads say no progress.
    if let ["kernel", ref root @ ..] = words[..]
        && root.len() < 2
    {
        psboot_registry::set_hooks(psboot_registry::Hooks { log, progress: |_, _, _| {}, tick: || {} });
        let (bundle, signer) = (program.kernel_bundle(&a), program.kernel_signer(&a));
        end(program.kernel_variants(&a).and_then(|variants| match &a.to {
            Some(_) if !root.is_empty() => Err("kernel: a root or --to, not both".into()),
            Some(_) if a.channel.is_some() => Err("kernel: --channel or --to, not both".into()),
            Some(dir) => kernel::for_psboot(Path::new(dir), bundle, &variants, signer),
            None => kernel::command(root.first().copied(), a.channel.as_deref(), bundle, &variants, signer),
        }));
    }
    if a.channel.is_some() {
        usage_error("--channel is for kernel");
    }
    if let ["signed", dir, image, identity] = words[..] {
        end(kernel::signed(Path::new(dir), image, identity));
    }
    psboot_registry::set_hooks(program.registry_hooks());
    if let Err(e) = program.setup(&a) {
        eprintln!("{}: {e}", program.command());
        exit(1);
    }
    let mut c = Config::from_env();
    c.settings = a.settings.clone().map_or(c.settings, Into::into);
    c.net = a.net.clone().or(c.net);
    program.config(&a, &mut c);
    config::set(c);
    let r = crate::dispatch(&words).or_else(|| program.run(&a, &words)).unwrap_or_else(|| match words[..] {
        // Root only for a partition, which it mounts.
        ["store", image] => match &a.to {
            Some(to) => store::command(image, to, a.live),
            None => usage_error("store needs --to DRIVE"),
        },
        _ if as_root().is_err() => as_root(),
        ["method", ref args @ ..] if !args.is_empty() => method::run(args),
        ["auto", root] => auto::run(root),
        ["clock"] => crate::clock::command(),
        [] => usage_error("no command"),
        _ => usage_error(&format!("unknown command: {}", a.words.join(" "))),
    });
    end(r)
}

fn end(r: Res) -> ! {
    if let Err(e) = r {
        log(&if crate::auto::cancelled(&e) { psboot_images::installer::stopped(&e) } else { e });
        exit(1);
    }
    exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &[(&str, bool)] = &[("--name", true), ("--check", false), ("--label", true)];

    #[test]
    fn args() {
        let p = |v: &[&str]| Args::parse(v.iter().map(|s| s.to_string()), OWN);
        let a = p(&["remove", "nvme0n1", "6", "--name", "psboot:fedora", "-y"]).unwrap();
        assert_eq!(
            (a.words.clone(), a.value("--name"), a.yes),
            (vec!["remove".to_string(), "nvme0n1".into(), "6".into()], Some("psboot:fedora"), true)
        );
        let a = p(&["auto", "LABEL=fedora", "--settings=/run/x.conf", "--net", "eth0", "--label=a", "--label", "b"]);
        let a = a.unwrap();
        assert_eq!(
            (a.settings.as_deref(), a.net.as_deref(), a.value("--label")),
            (Some("/run/x.conf"), Some("eth0"), Some("b"))
        );
        let a = p(&["store", "--to", "/dev/sda2", "--live", "--", "img"]).unwrap();
        assert_eq!((a.words, a.to.as_deref(), a.live), (vec!["store".into(), "img".into()], Some("/dev/sda2"), true));
        assert_eq!(p(&["-y", "method", "x", "--yes"]).unwrap().words, ["method", "x", "--yes"]);
        let a = p(&["update", "--check"]).unwrap();
        assert!(a.switch("--check") && !a.switch("--name") && a.value("--check").is_none());
        assert_eq!(p(&["update", "--check=1"]).err().as_deref(), Some("--check takes no value"));
        assert_eq!(p(&["update", "--yes=1"]).err().as_deref(), Some("--yes takes no value"));
        assert_eq!(p(&["auto", "--frob"]).err().as_deref(), Some("unknown option --frob"));
        assert_eq!(p(&["remove", "--name"]).err().as_deref(), Some("--name needs a value"));
        assert_eq!(p(&["--", "-x"]).unwrap().words, ["-x"]);
    }
}
