//! A kexec boot loader: finds the roots and their BLS entries, shows a menu when there is a screen, kexecs
//! into the entry picked. Everything else, a machine's needs too, is a [`Plugin`].
mod bli;
#[cfg(feature = "bt")]
mod bluetooth;
mod boot;
#[cfg(feature = "commands")]
mod commands;
mod connection;
mod direct;
mod firmware;
#[cfg(feature = "handoff")]
mod handoff;
mod host;
#[cfg(any(feature = "install", feature = "live"))]
pub mod install;
mod keep;
mod keys;
#[cfg(any(feature = "install", feature = "live"))]
mod live;
mod measure;
mod menu;
mod mkdir;
#[cfg(feature = "net")]
mod network;
mod open;
mod opts;
#[cfg(feature = "plugins")]
mod plugins;
mod power;
mod program;
#[cfg(feature = "remote")]
mod remote;
mod scratch;
mod search;
#[cfg(feature = "plugins")]
mod so;
#[cfg(any(feature = "install", feature = "live"))]
mod stores;
mod stub;
mod themes;
mod typed;
#[cfg(feature = "uefi")]
mod uefi;
#[cfg(any(feature = "luks", feature = "lvm"))]
mod volumes;
#[cfg(feature = "wifi")]
mod wifi;

pub use boot::{Boot, entry_options, failed_boot};
use boot::{LATE, boot_entry, picked_on};
pub(crate) use boot::{arguments, entry_on, mount};
#[cfg(any(feature = "bt", feature = "net"))]
pub(crate) use host::has_modules;
pub use host::{Picked, Place, Plugin, Submenu, builtin, stop};
use host::{SETUP, each};
pub(crate) use host::{load_modules, plugins, title, uefi_stand_in};
pub use opts::Opts;
#[cfg(any(feature = "net", feature = "handoff"))]
pub(crate) use opts::signed_option;
pub(crate) use opts::{one_shot, opts, policy};
pub use power::{Power, power};
use power::{PowerMenu, power_button};
pub use psboot_core::{cmdline, config, disk, kexec, modules, option};
pub use psboot_formats::cpio;
pub(crate) use psboot_formats::loader::Want;
pub use psboot_rt::{MNT, MNT_C, boolean, kernel_cmdline, kernel_option, log, name, set_kernel_cmdline, set_name};
pub use psboot_ui as ui;
pub use search::find_root;
pub(crate) use search::{Behind, Step};
use search::{default_root, root_now, scan};

use disk::Root;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::sync::atomic::Ordering;

/// A root's entries ([`psboot_core::bls`]) and what their files say ([`psboot_formats::bls`]).
pub mod bls {
    pub use psboot_core::bls::*;
    pub use psboot_formats::bls::{Entry, counter, entry_files, loader_id, named, options};
}

/// Ends psboot for `msg`, what its plugins started first: the init may start it again.
pub fn fail(msg: impl std::fmt::Display) -> ! {
    ui::quiet(false);
    // For the shell, whose keyboard's driver nothing would load any more.
    if modules::disks_only() {
        modules::all();
        modules::settle(search::SETTLED);
    }
    log!("{msg}");
    host::stop_once();
    // When it is init, its end panics the kernel, which does not wait for the console.
    unsafe { libc::tcdrain(1) };
    exit(1)
}

/// This psboot's version, as its UKI's .psbver says it: the crate's or PSBOOT_RELEASE='s, with the build
/// PSBOOT_BUILD_ID= names (build/psboot.sh).
pub(crate) fn version() -> String {
    let release = option_env!("PSBOOT_RELEASE").filter(|r| !r.is_empty()).unwrap_or(env!("CARGO_PKG_VERSION"));
    psboot_core::version::version(release, option_env!("PSBOOT_BUILD_ID").unwrap_or_default())
}

/// Whether the psboot.efi `uki` is for `machine` and not older than this psboot, in `psbootctl update`'s order: one
/// a platform's psboot gives way to.
pub fn not_older(uki: &std::path::Path, machine: &str) -> bool {
    std::fs::File::open(uki).is_ok_and(|mut f| psboot_core::version::not_older(&mut f, machine, &version()))
}

/// The screen psboot keeps from its start: the kernel's lines and its own off the console unless psboot.quiet=0,
/// the log over the boot logo unless psboot.logo_log=0. Before what takes a while, as loading the drivers does.
/// Before that, psboot started by its /init to ask [`kexec::ASK_LOCKED`] answers and ends.
pub fn screen() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::process::id() != 1 && std::env::args_os().nth(1).is_some_and(|a| a == kexec::ASK_LOCKED) {
            exit(kexec::locked_answer(kexec::locked_down()));
        }
        psboot_rt::hush_by_default();
        ui::hush();
        let stubs = open::on_screen();
        ui::logo_log(stubs.is_some());
        if stubs == Some(true) {
            ui::ahead();
        }
    });
}

/// The drivers, as devices come: the disks' alone where psboot-stub found that a boot without a menu needs no others
/// (`psboot.disk_first`), until something else does ([`modules::all`]). Not when an entry did not start: the menu.
pub fn autoload() {
    let disk = kernel_option("disk_first").filter(|_| !Path::new(scratch::AGAIN).exists());
    match disk.as_deref() {
        Some("nvme") => modules::autoload_disks(true),
        Some(v) if boolean(v) == Some(true) => modules::autoload_disks(false),
        _ => modules::autoload(),
    }
}

/// First, before the options are read: the plugins are known, and the root of a boot that failed, when the init
/// starts psboot again, is unmounted.
fn setup(title: &'static str, plugins: Vec<&'static dyn Plugin>) {
    let _ = SETUP.set((title, plugins));
    screen();
    self::plugins().iter().filter_map(|p| p.layout()).for_each(bls::add_layout);
    psboot_blk::root::rank(|name| {
        let asked = self::plugins().iter().find_map(|p| p.disk_rank(name));
        asked.or_else(|| psboot_core::home::holds_own_dir(name).then_some(0))
    });
    ui::on_power(power_button);
    disk::umount(psboot_rt::MNT_C);
}

/// No menu, whatever is held and also with no root: psboot.menu= says none, an entry or a shell is asked for, or a
/// plugin says so.
fn never_menu(o: &Opts) -> bool {
    o.menu == Some(bli::DISABLED) || o.entry.is_some() || o.shell || plugins().iter().any(|p| p.no_menu())
}

/// No menu: one is not asked for, or [`never_menu`].
fn no_menu(o: &Opts) -> bool {
    o.menu == Some(0) || never_menu(o)
}

/// systemd-boot's hidden menu: a key held or pressed as psboot starts shows it, and it waits; an entry's own key
/// (`1` to `9`, `l`, `w`, `a`, `s`) boots that entry instead, which the menu finds (this returns the key), and
/// shows it where there is none. So do an entry that did not start ([`failed_boot`]) and no root to boot (`lost`).
fn held(o: &mut Opts, lost: bool, keys: ui::Listening) -> Option<ui::Hot> {
    let again = Path::new(scratch::AGAIN).exists();
    if !o.hidden || never_menu(o) {
        return None;
    }
    // With the disks' drivers alone the firmware was asked, and there is no keyboard yet.
    let key = if again || lost || modules::disks_only() { None } else { ui::held(keys) };
    let entry = key.flatten().filter(|h| matches!(h, ui::Hot::Entry(_) | ui::Hot::Next(_)));
    let why = match (again, lost, key) {
        (true, ..) => "back from an entry or a shell: the boot menu",
        (_, true, _) => "no root: the boot menu",
        (.., Some(_)) if entry.is_some() => "an entry's own key is held: that entry, else the boot menu",
        (.., Some(_)) => "a key is held: the boot menu",
        (.., None) => return None,
    };
    log!("{why}");
    o.menu = Some(bli::FOREVER);
    entry
}

/// The menu in place of the entry picked in psboot-stub's, for `why`: the options `o` without it, and their root.
fn in_the_menu(o: &mut Opts, why: String) -> Result<PathBuf, String> {
    log!("{why}: the boot menu");
    open::give_up(why);
    modules::all();
    *o = opts();
    default_root(o)
}

/// The options again, with the config found on the way and what bootctl, systemctl and PsbootOptionsOneShot
/// asked of this boot.
fn reread(dev: Option<&Path>) -> Opts {
    bli::read(dev);
    let mut o = opts();
    bli::apply(&mut o);
    o
}

/// The plugins' [`Plugin::menu`], once.
fn menu_comes() {
    static CAME: std::sync::Once = std::sync::Once::new();
    CAME.call_once(|| each(|p| p.menu()));
}

/// Boots, `title` over the menu, with `plugins` (the [`builtin`] ones, and a machine's own). Returns only by
/// exiting, for the init to drop to a shell.
pub fn run(title: &'static str, plugins: Vec<&'static dyn Plugin>) -> ! {
    setup(title, plugins);
    let mut asked = opts();
    kexec::lock_down();
    if policy().locked {
        log!("locked down (Secure Boot): kexec boots only signed kernels, and there is no shell or command line");
    }
    // A menu psboot.menu= asks for loads its drivers while the root is looked for; the hidden one when it comes.
    let mut screen = (asked.menu.is_some() && !no_menu(&asked)).then(|| ui::start(|| load_modules("menu")));
    each(|p| p.early(&asked));
    let mut dev = match self::plugins().iter().find_map(|p| p.find_root(&asked)) {
        Some(d) => {
            modules::all();
            Ok(d)
        }
        None => search::disk_first().map_or_else(
            || {
                modules::all();
                default_root(&asked)
            },
            Ok,
        ),
    };
    // The root came behind the menu: on as if it had been found in time, with the roots the plugins brought then.
    let mut brought: Option<Vec<Root>> = None;
    // The options before anything in the menu changed them.
    let mut words;
    let (o, roots, args, chosen) = loop {
        if let Err(e) = &dev
            && open::picked().is_some()
        {
            dev = in_the_menu(&mut asked, e.clone());
        }
        match &dev {
            Ok(d) => each(|p| p.found(d)),
            Err(e) if never_menu(&asked) => fail(e),
            Err(_) if menu::looking() => {}
            Err(e) => log!("{e}: nothing boots by itself"),
        }
        if screen.is_some() {
            menu_comes();
        }
        fs::create_dir_all(MNT).ok();
        let keys = ui::listen();
        let disks_only = modules::disks_only();
        let mut roots = scan();
        // loader.conf as without an entry opened on another partition.
        let conf = if asked.on.is_some() { root_now(&asked) } else { dev.clone().ok() };
        let mut o = reread(conf.as_deref());
        // The root's own loader.conf asks for a menu, as one on psboot's partition would have before. Again also when
        // another thread had all drivers loaded meanwhile: what they bring was not there for all of the scan.
        if disks_only && (!no_menu(&o) || o.shell) {
            modules::all();
            roots = scan();
        }
        // Another system asked for by name may be on a disk that comes later.
        if let Ok(dev) = &dev
            && !menu::first_of(&roots, dev, &menu::wanted(&o))
            && modules::first()
        {
            modules::settle(modules::QUIET);
            roots = scan();
        }
        if let (Some(w), Ok(at)) = (open::picked(), &dev)
            && !menu::there(&roots, at, &w, asked.on.is_some())
        {
            let on = if asked.on.is_some() { format!(" on {}", at.display()) } else { String::new() };
            dev = in_the_menu(&mut asked, format!("psboot's Linux finds no entry {}{on}", w.name));
            continue;
        }
        words = cmdline();
        let key = held(&mut o, dev.is_err(), keys);
        ui::beeps(bli::beep());
        screen = if no_menu(&o) { None } else { screen.or_else(|| Some(ui::start(|| load_modules("menu")))) };
        if screen.is_some() {
            menu_comes();
        }
        roots.extend(brought.take().unwrap_or_else(|| self::plugins().iter().flat_map(|p| p.roots()).collect()));
        // A plugin's root that it then did not bring.
        if let Ok(dev) = &dev
            && disk::Kind::of(dev) != disk::Kind::Disk
            && !roots.iter().any(|r| &r.dev == dev)
        {
            fail(format!("no entries from {}", o.root.as_deref().unwrap_or("the root")));
        }
        let args: Vec<String> = self::plugins().iter().flat_map(|p| p.arguments(&roots)).collect();
        LATE.store(screen.is_none() && o.hidden && !never_menu(&o), Ordering::Relaxed);
        if let (None, Ok(dev)) = (&screen, &dev) {
            menu::pick_item(&roots, dev, &menu::wanted(&o));
        }
        let ended = screen.as_mut().map(|s| menu::choose(s, &mut o, &mut roots, dev.as_deref().ok(), &args, key));
        dev = match ended {
            Some(menu::Ended::Chosen(c)) => break (o, roots, args, Some(c)),
            Some(menu::Ended::Came(d)) => Ok(d),
            // No menu to look behind: the rest of the wait here.
            _ => match menu::take_behind() {
                Some(b) => b.wait(),
                None => break (o, roots, args, None),
            },
        };
        brought = Some(roots.into_iter().filter(|r| r.kind() != disk::Kind::Disk).collect());
    };
    psboot_core::firmware::release();
    let chosen = match (chosen, dev) {
        (Some(c), _) => c,
        (None, dev) => {
            let dev = dev.unwrap_or_else(|e| {
                // No screen to pick on: the first with entries, but none in place of psboot.root=.
                let first = roots.iter().find(|r| r.kind() == disk::Kind::Disk && !r.entries.is_empty());
                let Some(r) = first.filter(|_| o.root.is_none()) else { fail(e) };
                log!("{e}, and no menu to pick one: {}", r.dev.display());
                r.dev.clone()
            });
            if o.shell {
                mount(&dev).unwrap_or_else(|e| fail(format!("cannot mount {}: {e}", dev.display())));
                shell_on_root();
            }
            let wants = menu::wanted(&o);
            let dev = menu::root_with(&roots, &dev, &wants);
            let (list, at) = picked_on(&dev, &wants);
            let look = menu::look_of(&roots, &dev, &list, at);
            menu::Chosen { dev, list, at, edited: None, varied: false, look }
        }
    };
    // psboot.shell set in the menu, its root mounted.
    if o.shell {
        shell_on_root();
    }
    if args.is_empty() && cmdline() == words {
        direct::restart(&o, &roots, &chosen);
    }
    boot_entry(&o, &roots, &args, chosen)
}

/// psboot.shell: psboot ends for the init's shell, the root on /mnt.
fn shell_on_root() -> ! {
    fail("psboot.shell is set; root is mounted on /mnt")
}
