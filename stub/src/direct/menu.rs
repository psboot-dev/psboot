//! The boot menu, the one of psboot's Linux and by its code (psboot-ui), of the entries the firmware finds. Where
//! psboot's Linux may have more to show, it shows its own; what only that can do from here (Advanced, an entry's editor,
//! the command line, an entry that does not start from here) it is told to open. Where that is not there the menu shows
//! whatever comes in its way, has an editor and keys to enroll as systemd-boot, and does not offer the rest.
use super::all::{self, All};
use super::edit;
use super::enroll;
use super::find::{List, Source, auto, besides, from_top, program, resolve};
use super::load::load;
use super::loaders;
use super::locked;
use super::{Chosen, FOR_MENU, Here, Why, beside, given, other_conf, passing, psb, start, startable, told};
use crate::asks::Asks;
use crate::file::{File, names};
use crate::key::Key;
use crate::pe::{Pe, loaded};
use crate::{console, pad, tpm, vars};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;
use core::ptr::null;
use psboot_formats::bls::{Entry, System, kept_as, loader_id_by, options, root_of};
use psboot_formats::loader::{self, FOREVER, MENU_LEFT, open};
use psboot_formats::look::{self, Look, Looks};
use psboot_formats::programs::{self, OSX, POWEROFF, REBOOT, SHELL, TO_SETUP};
use psboot_formats::uki::LINUX;
use psboot_ui::{self as ui, Choice, Hot, Item, Listed, Menu, Os, Role};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::ResetType;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Boolean, Handle, Status};

pub(super) const TITLE: &str = "psboot";

const PAD: Why = "a menu for a game pad";

/// systemd-boot's watchdog for what it starts, in seconds, and its code.
pub(super) const WATCHDOG: (usize, u64) = (5 * 60, 0x10000);

/// psboot.open= for psboot's Linux: what to open first in its menu, of or on the entry `on`, or without that where the
/// kernel's command line does not take the name as it is.
fn opening(what: &str, on: Option<&str>) -> &'static [u8] {
    let word = match on {
        Some(on) if on.bytes().all(|b| b.is_ascii_graphic() && b != b'"') => format!("{what}:{on}"),
        Some(_) if [open::BOOT, open::EDIT].contains(&what) => open::MENU.into(),
        _ => what.into(),
    };
    format!("psboot.open={word}").leak().as_bytes()
}

/// What the menu says as it leaves `title` to psboot's Linux, its picture staying until that draws.
fn to_come(title: &str) -> String {
    format!("Opening {title}")
}

/// An entry as the menu has it.
struct Row {
    title: String,
    version: String,
    system: Option<System>,
    /// systemd-boot's name for it.
    id: String,
    /// Where it is: its partition in [`All::on`], or the programs beside psboot after these, and its place there.
    at: (usize, usize),
    program: bool,
}

impl Listed for Row {
    fn title(&self) -> &str {
        &self.title
    }

    fn version(&self) -> &str {
        if self.version.is_empty() { &self.id } else { &self.version }
    }

    fn system(&self) -> Option<&System> {
        self.system.as_ref()
    }

    fn off(&self) -> bool {
        false
    }
}

/// A file system as the firmware reads it.
struct Files<'a>(&'a BootServices, &'a File);

impl look::Tree for Files<'_> {
    fn read(&self, rel: &str, max: u64) -> Option<Vec<u8>> {
        self.1.open_at(&from_top(rel))?.read(max)
    }

    fn names(&self, rel: &str) -> Vec<String> {
        names(self.0, self.1, &from_top(rel), |_, _| true).unwrap_or_default()
    }
}

/// What the menu shows, and what is behind it.
struct Shown {
    all: All,
    /// The programs beside psboot.
    programs: List,
    rows: Vec<Row>,
    /// The rows' own items.
    items: Vec<Item>,
    /// The ids of systemd-boot's own entries.
    auto: Vec<String>,
    keys: Vec<enroll::Keys>,
}

/// How entry `e`, titled `title`, looks: from its root where the firmware reads that, else from its own partition, with
/// the logo kept on psboot's, `esp`. Read once for `seen`: by the two volumes, the logo's name and the UKI's os-release.
fn look(
    bs: &BootServices,
    all: &All,
    on: &all::On,
    esp: &File,
    (e, title): (&Entry, &str),
    seen: &mut Looks<(usize, Option<usize>, Option<String>, Option<String>)>,
) -> Look {
    let own = &on.part.root;
    let spec = root_of(&options(e)).map(String::from).or(on.auto.clone());
    let volume = spec.and_then(|s| all.volume(&s));
    let root = volume.and_then(|v| all.volumes[v].root.as_ref());
    let name = if e.program { None } else { kept_as(&options(e), || on.auto.clone()) };
    let mut l = seen.look((on.volume, volume, name.clone(), e.osrel.clone()), || {
        let mut l = Look::read(&Files(bs, own), &Files(bs, root.unwrap_or(own)), e.osrel.as_deref());
        l.icon = l.icon.or_else(|| Some(look::kept(&Files(bs, esp), &name?)?.into()));
        l
    });
    if l.name.is_empty() {
        l.name = title.into();
    }
    // The names a distribution's entries go by are its os-release's most of the time.
    if l.ids.is_empty() {
        l.ids.extend(e.sort_key.clone());
    }
    l
}

unsafe fn shown(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol, asks: &Asks) -> Result<Shown, Why> {
    let alone = asks.alone.is_some();
    let starts = unsafe { loaders::shown(st, asks) };
    let all = unsafe { all::all(bs, &given(bs, li, asks), starts.as_deref(), alone) }?;
    if all.on.is_empty() && !alone {
        return Err("no entries that the firmware finds");
    }
    other_conf(li, asks, all.order.first().map(|&i| &all.on[i].part))?;
    let esp = unsafe { File::root(bs, li.device_handle) }.ok_or("psboot's partition does not read")?;
    let own = all.loaders.iter().filter(|f| f.dev == li.device_handle).map(|f| f.loader.id.clone());
    let auto: Vec<String> = own.chain(auto(st, &esp, li, &asks.conf)).collect();
    let edit = edits(asks);
    let (mut rows, mut items, mut looks) = (vec![], vec![], Looks::default());
    for (n, on) in all.on.iter().enumerate() {
        for (at, (source, e)) in on.part.list.iter().enumerate() {
            let title =
                e.title.clone().unwrap_or_else(|| format!("{}\\{}", source.dir, source.name).replace('\\', "/"));
            // The root by what the firmware knows of it, whichever name it goes by.
            let node = |r: String| all.volume(&r).map_or(r, |v| format!("volume {v}"));
            let look = look(bs, &all, on, &esp, (e, &title), &mut looks);
            let system = System::of(&title, e, || on.auto.clone(), node);
            let dead = e.tries.is_some_and(|(left, _)| left == 0);
            let title = if dead { format!("{title} (failed)") } else { title };
            let root = all.volumes[on.volume].name().into();
            let osx = programs::shown(&source.name).filter(|_| source.name == OSX);
            items.push(Item {
                title: title.clone(),
                root,
                look: osx.map_or(look, |(title, icon)| Look::system(icon, title, ui::accent::SYSTEM)),
                os: if osx.is_some() { Os::MacOs } else { Os::None },
                edit: edit && (alone || !e.program),
                ..Default::default()
            });
            let (version, id) = (e.version.clone().unwrap_or_default(), loader_id_by(&source.name, e));
            rows.push(Row { title, version, system, id, at: (n, at), program: e.program });
        }
    }
    let programs = auto.iter().filter_map(|id| program(id)).collect();
    let keys = if alone { enroll::offered(st, bs, asks, &esp) } else { vec![] };
    Ok(Shown { all, programs, rows, items, auto, keys })
}

/// Whether there is an editor, as [`Policy`](psboot's) has it.
fn edits(asks: &Asks) -> bool {
    !asks.sb && asks.conf.editor
}

/// And a command line, which only psboot's Linux has.
fn commands(asks: &Asks) -> bool {
    edits(asks) && asks.alone.is_none()
}

/// What an item after the entries does.
enum More {
    /// Of [`All::loaders`].
    Loader(usize),
    Program(usize),
    /// Of [`Shown::keys`].
    Enroll(usize),
    /// The LUKS volumes, opened here.
    Unlock,
    /// psboot's Linux, to open this, and what a person calls it.
    Open(&'static str, &'static str),
}

const UNLOCK: &str = "Unlock encrypted volumes";

fn item(id: &str, title: &str, icon: &str) -> Item {
    Item {
        id: id.into(),
        title: title.into(),
        look: Look::system(icon, title, ui::accent::SYSTEM),
        ..Default::default()
    }
}

/// The items after the entries, as psboot's Linux has them.
fn more(s: &Shown, alone: bool) -> Vec<(Item, More)> {
    let mut v = vec![];
    if s.all.locked {
        let does = if alone { More::Unlock } else { More::Open(open::UNLOCK, "the encrypted volumes") };
        v.push((item("", UNLOCK, "locked"), does));
    }
    for (n, f) in s.all.loaders.iter().enumerate() {
        let l = &f.loader;
        let os = if l.icon == "windows" { Os::Windows } else { Os::None };
        v.push((Item { root: f.disk.clone(), os, ..item(&l.id, &l.title, &l.icon) }, More::Loader(n)));
    }
    for (n, (source, _)) in s.programs.iter().enumerate() {
        let Some((title, icon)) = programs::shown(&source.name) else { continue };
        let role = if source.name == SHELL { Role::Shell } else { Role::None };
        v.push((Item { role, ..item(&source.name, title, icon) }, More::Program(n)));
    }
    for (n, k) in s.keys.iter().enumerate() {
        v.push((item(&format!("secure-boot-keys-{}", k.name), &k.title(), "locked"), More::Enroll(n)));
    }
    v.push((item("", "Advanced", "advanced"), More::Open(open::ADVANCED, "Advanced")));
    v
}

/// The Boot Loader Interface's variables.
struct Efi<'a>(&'a SystemTable);

impl loader::Vars for Efi<'_> {
    fn there(&self) -> bool {
        true
    }

    fn get(&self, name: &str) -> Option<String> {
        unsafe { vars::text(self.0, name) }
    }

    fn set(&self, name: &str, text: Option<&str>) -> Result<(), String> {
        unsafe { vars::keep(self.0, name, text) }.map_err(|s| format!("the firmware says {:#x}", s.0))
    }
}

/// What the typed keys go by.
struct Keys<'a> {
    st: &'a SystemTable,
    /// systemd-boot's names of the entries, boot loaders and programs, by their items; empty for another item.
    ids: Vec<&'a str>,
    secs: &'a Cell<u64>,
    /// psboot.menu= is given.
    given: bool,
    version: &'a str,
    auto: &'a [String],
    alone: bool,
}

impl ui::Keys for Keys<'_> {
    fn prefer(&self, sel: usize, preferred: bool) -> Option<String> {
        self.ids.get(sel).filter(|id| !id.is_empty()).map(|id| loader::prefer(&Efi(self.st), id, preferred))
    }

    fn timeout(&self, longer: bool) -> String {
        let mut secs = self.secs.get();
        let said = loader::step_timeout(&Efi(self.st), &mut secs, longer, self.given);
        self.secs.set(secs);
        said
    }

    fn version(&self) -> String {
        loader::version(&Efi(self.st), self.version, None)
    }

    fn themes(&self) -> bool {
        !self.alone && !ui::themes::installed().is_empty()
    }

    fn modes(&self) -> bool {
        true
    }

    fn power(&self, role: Role) -> bool {
        let id = match role {
            Role::Firmware => TO_SETUP,
            Role::Restart => REBOOT,
            _ => POWEROFF,
        };
        self.auto.iter().any(|a| a == id)
    }
}

/// What was picked.
enum Pick {
    /// The entry of this row.
    Boot(usize),
    /// The same once its lines were changed here.
    Edit(usize),
    /// Of [`All::loaders`].
    Loader(usize),
    Program(usize),
    Unlock,
    /// As [`More::Open`], and the name of the entry it is of or was on ([`Up::name`]).
    Open(&'static str, &'static str, Option<String>),
    /// The menu again, on the item of this name ([`Up::named`]).
    Again(String),
    /// The same, with something to say.
    Said(String, String),
    /// The same after a new look at the disks: on its default without a name, and with the rest of the countdown.
    News(Option<String>, Option<u64>),
}

/// Why the menu is that of psboot's Linux whatever is attached: `esp` is psboot's partition.
pub(super) fn settled(bs: &BootServices, asks: &Asks, esp: &File) -> Option<Why> {
    let turn = || asks.words().filter_map(|w| w.strip_prefix("psboot.rotate=")).last().filter(|v| !v.is_empty());
    match () {
        _ if asks.alone.is_some() => None,
        _ if !console::has_screen(bs) => Some("the firmware has no screen"),
        _ if console::upright(bs) && turn().is_none() => {
            Some("a screen higher than wide, which Linux knows how to turn")
        }
        _ if esp.has("\\psboot\\connection.json") || plugged(bs, esp) => {
            Some("a menu with plugins, or with Bluetooth or Wi-Fi set up")
        }
        _ => None,
    }
}

/// Before anything of psboot-ui's shows.
pub(super) fn ready(asks: &Asks) {
    ui::seed();
    psboot_rt::set_kernel_cmdline(&asks.words().collect::<Vec<_>>().join(" "));
    psboot_rt::hush_by_default();
    ui::beeps(asks.conf.beep);
}

/// The menu, where nothing is [`settled`], or why what is attached now leaves it to psboot's Linux.
pub(super) unsafe fn show(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &mut Asks,
    key: &mut Key,
    h: Here,
) -> Result<&'static [u8], Why> {
    let alone = asks.alone.is_some();
    if !alone && unsafe { pad::there(bs) } {
        return Err(PAD);
    }
    let Here { choice, esp, .. } = h;
    let (usb, pad) = (Cell::new(all::count(bs)[1]), Cell::new(false));
    drop(esp);
    ready(asks);
    let given = asks.words().any(|w| w.starts_with("psboot.menu="));
    // Gone before the look at every disk, which hangs on some machine: the next start is an ordinary one then. Back for
    // psboot's Linux, whose menu it is after all.
    let once = asks.asked.menu_once.take().and_then(|_| unsafe { vars::text(st, vars::MENU_ONCE) });
    let keep = |text| _ = unsafe { vars::keep(st, vars::MENU_ONCE, text) };
    if once.is_some() {
        keep(None);
    }
    let first = unsafe { shown(st, bs, li, asks) };
    let mut s = first.inspect_err(|_| {
        if once.is_some() {
            keep(once.as_deref())
        }
    })?;
    // From here on this is the menu: no key brings another, and the firmware does not restart the machine under it.
    key.off = true;
    let _ = unsafe { (bs.set_watchdog_timer)(0, WATCHDOG.1, 0, null()) };
    psboot_rt::log!("menu through the firmware");
    let version = Pe::whole(unsafe { loaded(li) }).section(b".psbver").and_then(|v| str::from_utf8(v).ok());
    let version = version.unwrap_or(env!("CARGO_PKG_VERSION")).trim_end_matches('\0');
    let held = key.first.and_then(|(scan, c)| ui::typed_before(scan, c));
    let timeout = Cell::new(if choice.hidden { 0 } else { choice.menu });
    let mut resume = Resume {
        secs: Some(choice.menu).filter(|&s| !key.pressed && s != 0 && s != FOREVER),
        held: held.filter(|h| choice.hidden && matches!(h, Hot::Entry(_) | Hot::Next(_))),
        ..Default::default()
    };
    // psboot's Linux shows its menu, for `why`, on the entry of this name.
    let give_way = |why: &str, on: Option<&str>| {
        unsafe { vars::not_direct(st, why) };
        opening(open::MENU, on)
    };
    loop {
        for (var, to) in
            [("LoaderEntryPreferred", &mut asks.asked.preferred), ("LoaderEntryDefault", &mut asks.asked.default)]
        {
            *to = unsafe { vars::text(st, var) };
        }
        let m = Up { st, bs, asks, s: &s, version, given, timeout: &timeout, usb: &usb, pad: &pad };
        let mut changed = None;
        let (on, at) = match m.menu(core::mem::take(&mut resume)) {
            Pick::Open(what, title, on) => {
                psboot_rt::log!("{}", to_come(title));
                unsafe { vars::not_direct(st, MENU_LEFT) };
                return Ok(opening(what, on.as_deref()));
            }
            Pick::Again(on) => {
                resume = Resume { on: Some(on), ..Default::default() };
                continue;
            }
            Pick::Said(on, said) => {
                resume = Resume { on: Some(on), said: Some(said), ..Default::default() };
                continue;
            }
            Pick::News(on, secs) => {
                resume = Resume { on, secs, ..Default::default() };
                let leave =
                    |why| Ok(give_way(&unsafe { passing(st, bs, li, asks, key.menu, why) }, resume.on.as_deref()));
                if !alone && (pad.get() || unsafe { pad::there(bs) }) {
                    return leave(PAD);
                }
                match unsafe { shown(st, bs, li, asks) } {
                    Ok(new) => s = new,
                    Err(why) if alone => return Err(why),
                    Err(why) => return leave(why),
                }
                continue;
            }
            Pick::Unlock => {
                resume = Resume { on: Some(UNLOCK.into()), ..Default::default() };
                if unsafe { locked::unlock(bs, true) } {
                    // On the default, which may be in there.
                    resume.on = None;
                    s = unsafe { shown(st, bs, li, asks) }?;
                }
                continue;
            }
            Pick::Loader(n) => {
                let f = &s.all.loaders[n];
                let title = &f.loader.title;
                let said = say(&format!("Restarting for {title}"));
                let why = unsafe { loaders::start(st, bs, asks, f.dev, &f.loader) };
                drop(said);
                ui::tell(TITLE, &format!("Cannot start {title}"), &why);
                resume = Resume { on: Some(f.loader.id.clone()), ..Default::default() };
                continue;
            }
            Pick::Edit(row) => {
                let at = s.rows[row].at;
                changed = unsafe { m.edit(li, row) };
                if changed.is_none() {
                    resume = Resume { on: Some(m.name(row)), ..Default::default() };
                    continue;
                }
                at
            }
            Pick::Boot(row) => s.rows[row].at,
            Pick::Program(n) => (s.all.on.len(), n),
        };
        let (name, title) = match s.rows.iter().position(|r| r.at == (on, at)) {
            Some(row) => (m.name(row), s.rows[row].title.clone()),
            None => {
                let id = &s.programs[at].0.name;
                (id.clone(), programs::shown(id).map_or(&id[..], |(title, _)| title).into())
            }
        };
        let own = || s.all.on.get(on)?.part.list.get(at);
        let ask = changed.as_ref().or_else(own).and_then(|(_, e)| e.confirm.as_deref()).filter(|_| alone);
        if ask.is_some_and(|ask| !ui::confirm_to(TITLE, &format!("Boot {title}?"), ask, "boot", true)) {
            resume = Resume { on: Some(name), ..Default::default() };
            continue;
        }
        let said = say(&format!("Starting {title}"));
        let came = unsafe { booted(st, bs, image, li, asks, s, (on, at), changed) };
        drop(said);
        let (status, why) = match came {
            Ok(came) => came,
            Err(why) if alone => {
                s = unsafe { shown(st, bs, li, asks) }?;
                ui::tell(TITLE, &format!("Cannot boot {title}"), &told(why));
                resume.on = Some(name);
                continue;
            }
            Err(why) => {
                unsafe { vars::not_direct(st, why) };
                return Ok(opening(open::BOOT, Some(&name)));
            }
        };
        // What came back, or did not start, may have changed anything.
        match unsafe { shown(st, bs, li, asks) } {
            Ok(new) => s = new,
            Err(why) if alone => return Err(why),
            Err(_) => return Ok(give_way(&why, Some(&name))),
        }
        psboot_rt::log!("{why}");
        if status != Status::SUCCESS {
            ui::tell(TITLE, &format!("{title} ended with an error"), &format!("Its status is {:#x}.", status.0));
        }
    }
}

/// `text` on the screen while this is kept: a console is empty without it, a picture stays until something else draws
/// there.
fn say(text: &str) -> ui::Busy {
    ui::busy(TITLE, text, "")
}

/// The entry at `at` of `s` started: what came of it once it is back, or why it does not start from here.
unsafe fn booted(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &Asks,
    s: Shown,
    (on, at): (usize, usize),
    changed: Option<(Source, Entry)>,
) -> Result<(Status, String), Why> {
    let Here { mut options, machine, esp, .. } = unsafe { super::here(st, bs, li, asks) }?;
    let mut ids: Vec<String> = vec![];
    for id in s.rows.into_iter().map(|r| r.id).chain(s.auto) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let mut on = match s.all.on.into_iter().nth(on) {
        Some(on) => on.part,
        None => unsafe { beside(bs, li, s.programs) }?,
    };
    if let Some(changed) = changed {
        // Its lines had those for every entry.
        options.pass.clear();
        on.list[at] = changed;
    }
    startable(&on, at, asks.alone.is_some())?;
    let ready = unsafe { load(st, bs, image, asks.sb, &options, (on.dev, &on.root), &on.list[at]) }?;
    psboot_rt::log!("booting {}", on.list[at].0.name);
    let _ = unsafe { (bs.set_watchdog_timer)(WATCHDOG.0, WATCHDOG.1, 0, null()) };
    if on.list[at].1.program && !st.stdout.is_null() {
        // It writes where the picture is.
        unsafe {
            let _ = ((*st.stdout).clear_screen)(st.stdout);
            let _ = ((*st.stdout).enable_cursor)(st.stdout, Boolean::TRUE);
        }
    }
    // Files are closed before it starts.
    drop(s.all.volumes);
    let c = Chosen { options, machine, esp, on, at, ids, loader: None };
    let came = unsafe { start(st, bs, asks, c, &ready) }.inspect_err(|_| unsafe { ready.forget(bs) });
    let _ = unsafe { (bs.set_watchdog_timer)(0, WATCHDOG.1, 0, null()) };
    came
}

/// Whether psboot's directory has a plugin, which may have items of its own in the menu.
fn plugged(bs: &BootServices, root: &File) -> bool {
    let has = |d: &str| names(bs, root, d, |n, is_dir| !is_dir && psb(n)).is_none_or(|v| !v.is_empty());
    has("\\psboot") || FOR_MENU.iter().any(|d| has(&format!("\\psboot\\{d}")))
}

const EDITOR: &str = "the editor";
const SHELL_TITLE: &str = "the command line";
const THEMES: &str = "the themes";

/// How the menu shows.
#[derive(Default)]
struct Resume {
    /// The item it was left on, by [`Up::named`]; none, or gone: the default.
    on: Option<String>,
    secs: Option<u64>,
    /// The key of an entry's own that asked for the menu.
    held: Option<Hot>,
    /// A note, for this time.
    said: Option<String>,
}

/// The menu that is up.
struct Up<'a> {
    st: &'a SystemTable,
    bs: &'a BootServices,
    asks: &'a Asks,
    s: &'a Shown,
    version: &'a str,
    given: bool,
    /// The countdown as t and T leave it.
    timeout: &'a Cell<u64>,
    /// The USB devices there were when a pad was last looked for.
    usb: &'a Cell<usize>,
    /// There was one then.
    pad: &'a Cell<bool>,
}

impl Up<'_> {
    /// Row `n` for psboot's Linux: the GUID of its partition and its name there.
    fn name(&self, n: usize) -> String {
        let r = &self.s.rows[n];
        format!("{}/{}", self.s.all.on[r.at.0].part.uuid, r.id)
    }

    /// What item `i` of the menu goes by, whatever comes or goes before it.
    fn named(&self, groups: &[ui::Group], items: &[Item], i: usize) -> String {
        let of = |i: &Item| if i.id.is_empty() { i.title.clone() } else { i.id.clone() };
        groups.get(i).map_or_else(|| of(&items[i]), |g| self.name(g.head))
    }

    /// A drive or a pad came or went.
    fn news(&self) -> bool {
        let [files, usb] = all::count(self.bs);
        if usb != self.usb.replace(usb) {
            self.pad.set(unsafe { pad::there(self.bs) });
        }
        files != self.s.all.files || self.pad.get() && self.asks.alone.is_none()
    }

    /// The row the menu starts on, or the item after the entries.
    fn default(&self) -> Result<usize, String> {
        let All { on, order, default, .. } = &self.s.all;
        let row = |at| self.s.rows.iter().position(|r| r.at == at).unwrap_or(0);
        match self.s.all.pick(&self.s.auto, &self.asks.choice(self.asks.words(), None)) {
            Some((n, at)) if n == on.len() => Err(besides(&self.s.all.loaders, &self.s.auto).swap_remove(at).0.name),
            Some(at) => Ok(row(at)),
            None => Ok(order.first().map_or(0, |&n| row((n, *default)))),
        }
    }

    fn keys<'b>(&'b self, ids: Vec<&'b str>) -> Keys<'b> {
        let Up { st, given, version, timeout, .. } = *self;
        Keys { st, ids, secs: timeout, given, version, auto: &self.s.auto, alone: self.asks.alone.is_some() }
    }

    fn kinds(&self, rows: impl Iterator<Item = usize>) -> Vec<char> {
        let kind = |r: &Row| match r.program {
            _ if r.id == OSX => 'a',
            true => ' ',
            false => 'l',
        };
        rows.map(|i| kind(&self.s.rows[i])).collect()
    }

    fn menu(&self, resume: Resume) -> Pick {
        let s = self.s;
        let start = self.default();
        let groups = ui::grouped(&s.rows, *start.as_ref().unwrap_or(&0));
        let mut entries: Vec<Item> = groups.iter().map(|g| g.item(&s.items, &s.rows, false)).collect();
        let (items, does): (Vec<Item>, Vec<More>) = more(s, self.asks.alone.is_some()).into_iter().unzip();
        entries.extend(items);
        let default = match &start {
            Ok(row) => groups.iter().position(|g| g.all.contains(row)),
            Err(id) => entries.iter().position(|i| i.id == *id),
        };
        let default = default.unwrap_or(0);
        let mut kinds = self.kinds(groups.iter().map(|g| g.head));
        kinds.extend(entries[groups.len()..].iter().map(ui::kind));
        let of = |i: usize| match (groups.get(i), does.get(i.wrapping_sub(groups.len()))) {
            (Some(g), _) => Pick::Boot(g.head),
            (_, Some(More::Loader(n))) => Pick::Loader(*n),
            (_, Some(More::Program(n))) => Pick::Program(*n),
            (_, Some(More::Enroll(n))) => self.enroll(*n),
            (_, Some(More::Unlock)) => Pick::Unlock,
            (_, Some(More::Open(..))) if self.asks.alone.is_some() => self.advanced(),
            (_, Some(More::Open(what, title))) => Pick::Open(what, title, None),
            _ => Pick::Again(String::new()),
        };
        // As psboot's Linux: an entry's own key held for the hidden menu boots that entry. Not Advanced, the last.
        if let Some(i) = resume.held.and_then(|h| ui::shortcut(h, default, &kinds[..kinds.len() - 1])) {
            return of(i);
        }
        let ids = groups.iter().map(|g| &s.rows[g.head].id[..]);
        let ids = ids.chain(entries[groups.len()..].iter().zip(&does).map(|(i, does)| match does {
            More::Loader(_) | More::Program(_) => &i.id[..],
            _ => "",
        }));
        let keys = self.keys(ids.collect());
        let notes = || {
            let sb = self.asks.sb.then(|| "Secure Boot: only signed kernels boot".into());
            let why = self.asks.alone.as_deref().filter(|why| !why.is_empty()).map(String::from);
            resume.said.iter().cloned().chain(sb).chain(why).collect()
        };
        let name = |i| self.named(&groups, &entries, i);
        let on = resume.on.as_ref().and_then(|on| {
            let has = |i: &usize| groups.get(*i).is_some_and(|g| g.all.iter().any(|&r| self.name(r) == *on));
            (0..entries.len()).find(|i| has(i) || name(*i) == *on)
        });
        let choice = ui::choose(Menu {
            title: TITLE,
            entries: &entries,
            row: true,
            default: on.unwrap_or(default),
            // Without an entry nothing starts by itself.
            secs: resume.secs.filter(|_| !groups.is_empty()),
            notes: &notes,
            shell: commands(self.asks),
            news: &|| self.news(),
            hot: &|h, sel| ui::typed_key(h, sel, &kinds, &keys),
            leaving: &|c| match c {
                Choice::Boot(i) | Choice::Waited(i) => match does.get(i.wrapping_sub(groups.len())) {
                    Some(More::Open(_, title)) if self.asks.alone.is_none() => Some(to_come(title)),
                    _ => None,
                },
                c => self.leaving(c),
            },
            ..Default::default()
        });
        match choice {
            Choice::Boot(i) | Choice::Waited(i) => of(i),
            Choice::More(i) => groups.get(i).map_or(Pick::Again(name(i)), |g| self.versions(g, &entries[i].title)),
            Choice::Edit(i) if self.asks.alone.is_some() => {
                groups.get(i).map_or(Pick::Again(name(i)), |g| Pick::Edit(g.head))
            }
            Choice::Edit(i) => Pick::Open(open::EDIT, EDITOR, Some(name(i))),
            Choice::Shell(i) => Pick::Open(open::SHELL, SHELL_TITLE, Some(name(i))),
            Choice::Hot(h, i) => self.ended(h, name(i)),
            // A countdown goes on to its default, as psboot's Linux.
            Choice::News(_, Some(left), _) => Pick::News(None, Some(left)),
            Choice::News(i, None, _) => Pick::News(Some(name(i)), None),
            Choice::Back => Pick::Again(name(default)),
        }
    }

    /// Advanced without psboot's Linux: how the machine restarts or shuts down.
    fn advanced(&self) -> Pick {
        let all = [
            (TO_SETUP, "Firmware setup", "advanced", Hot::Firmware),
            (REBOOT, "Restart", "restart", Hot::Restart),
            (POWEROFF, "Shut down", "power", Hot::Off),
        ];
        let all = all.into_iter().filter(|(id, ..)| self.s.auto.iter().any(|a| a == id));
        let (entries, does): (Vec<Item>, Vec<Hot>) = all.map(|(id, t, icon, h)| (item(id, t, icon), h)).unzip();
        let about = format!("Without {LINUX} there is no shell, no plugin, no LVM and no RAID.");
        match ui::choose(Menu { title: "Advanced", about: &about, entries: &entries, back: true, ..Default::default() })
        {
            Choice::Boot(i) if i < does.len() => self.ended(does[i], "Advanced".into()),
            _ => Pick::Again("Advanced".into()),
        }
    }

    /// The entry of row `n` as its lines are changed in the editor; None to go back to the menu.
    unsafe fn edit(&self, li: &LoadedImageProtocol, n: usize) -> Option<(Source, Entry)> {
        let (r, asks) = (&self.s.rows[n], self.asks);
        let on = &self.s.all.on[r.at.0].part;
        let of = &on.list[r.at.1];
        let pass = unsafe { super::here(self.st, self.bs, li, asks) }.map(|h| h.options.pass).unwrap_or_default();
        let had = edit::files(&on.root, of);
        let mut lines = edit::lines(&on.root, of, &had, &pass);
        let mut note = String::from("For this boot only");
        loop {
            let complete = |before: &str| edit::complete(self.bs, &on.root, before);
            let ui::Edited::Boot(l) = ui::edit_entry(TITLE, &r.title, &note, &lines, false, &complete) else {
                return None;
            };
            lines = l;
            match edit::edited(of, &lines, &had, |f| Some(resolve(&on.root, f).ok()??.0)) {
                Ok(e) => {
                    psboot_rt::log!("{} as edited: {}", r.title, lines.join("; "));
                    return Some(e);
                }
                Err(why) => note = why,
            }
        }
    }

    /// The versions of `g`.
    fn versions(&self, g: &ui::Group, title: &str) -> Pick {
        let s = self.s;
        let kinds = self.kinds(g.all.iter().copied());
        let keys = self.keys(g.all.iter().map(|&i| &s.rows[i].id[..]).collect());
        let choice = ui::choose(Menu {
            title,
            entries: &g.rows(&s.items, &s.rows),
            default: g.all.iter().position(|&i| i == g.head).unwrap_or(0),
            back: true,
            shell: commands(self.asks),
            hot: &|h, sel| ui::typed_key(h, sel, &kinds, &keys),
            leaving: &|c| self.leaving(c),
            ..Default::default()
        });
        match choice {
            Choice::Boot(i) => Pick::Boot(g.all[i]),
            Choice::Edit(i) if self.asks.alone.is_some() => Pick::Edit(g.all[i]),
            Choice::Edit(i) => Pick::Open(open::EDIT, EDITOR, Some(self.name(g.all[i]))),
            Choice::Shell(i) => Pick::Open(open::SHELL, SHELL_TITLE, Some(self.name(g.all[i]))),
            Choice::Hot(h, _) => self.ended(h, self.name(g.head)),
            _ => Pick::Again(self.name(g.head)),
        }
    }

    /// [`to_come`] for a key that leaves something to psboot's Linux.
    fn leaving(&self, c: &Choice) -> Option<String> {
        let title = match c {
            _ if self.asks.alone.is_some() => return None,
            Choice::Edit(_) => EDITOR,
            Choice::Shell(_) => SHELL_TITLE,
            Choice::Hot(Hot::Themes, _) => THEMES,
            _ => return None,
        };
        Some(to_come(title))
    }

    /// A typed key that ended the menu on the item `on`: its page, or the machine restarts or shuts down.
    fn ended(&self, h: Hot, on: String) -> Pick {
        match h {
            Hot::Help => ui::read(TITLE, "Keys", &ui::keys(edits(self.asks), commands(self.asks), true)),
            Hot::Themes => return Pick::Open(open::THEMES, THEMES, Some(on)),
            Hot::Status => {
                let facts = loader::Facts {
                    stands_in: false,
                    secure_boot: self.asks.sb,
                    locked: self.asks.sb,
                    tpm: unsafe { tpm::find(self.bs) }.is_some(),
                    secs: self.timeout.get(),
                    editor: self.asks.conf.editor,
                };
                let entries: Vec<(&str, &str)> = self.s.rows.iter().map(|r| (&r.id[..], &r.title[..])).collect();
                let version = loader::version(&Efi(self.st), self.version, None);
                ui::read(TITLE, "Status", &loader::status(&Efi(self.st), &version, &facts, &entries));
            }
            Hot::Firmware => {
                if ui::confirm_to(TITLE, "Restart into the firmware's setup?", "", "restart", false) {
                    match unsafe { vars::to_setup(self.st) } {
                        Ok(()) => self.reset(ResetType::COLD),
                        Err(s) => ui::tell(
                            TITLE,
                            "Cannot boot into the firmware's setup",
                            &format!("the firmware says {:#x}", s.0),
                        ),
                    }
                }
            }
            Hot::Mode | Hot::FirstMode => {
                let said = unsafe { console::step(self.st, self.bs, self.asks, h == Hot::Mode) };
                psboot_rt::log!("{said}");
                return Pick::Said(on, said);
            }
            Hot::Restart => self.reset(ResetType::COLD),
            Hot::Off => self.reset(ResetType::SHUTDOWN),
            _ => {}
        }
        Pick::Again(on)
    }

    /// The keys `n` enrolled, once that is confirmed.
    fn enroll(&self, n: usize) -> Pick {
        let k = &self.s.keys[n];
        if ui::confirm_to(TITLE, &format!("{}?", k.title()), enroll::RISK, "enroll", true) {
            let why = unsafe { enroll::enroll(self.st, self.asks, k) };
            psboot_rt::log!("{why}");
            ui::tell(TITLE, enroll::NOT_ENROLLED, &why);
        }
        Pick::Again(format!("secure-boot-keys-{}", k.name))
    }

    fn reset(&self, how: ResetType) {
        unsafe { ((*self.st.runtime_services).reset_system)(how, Status::SUCCESS, 0, null()) };
    }
}
