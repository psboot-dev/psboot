//! The boot menu, the one of psboot's Linux and by its code (psboot-ui), of the entries the firmware finds. Where
//! psboot's Linux may have more to show, it shows its own; what only that can do from here (Advanced, an entry's editor,
//! the command line, an entry that does not start from here) it is told to open.
use super::all::{self, All};
use super::find::{List, auto, from_top, program};
use super::load::load;
use super::{Chosen, Here, Why, beside, other_conf, pick, start, startable, state};
use crate::console::{Asks, Key, MENU};
use crate::file::{File, names};
use crate::pe::{Pe, loaded};
use crate::{console, pad, tpm, vars};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;
use core::ptr::null;
use psboot_formats::bls::{Entry, System, kept_as, loader_id_by, options, root_of};
use psboot_formats::loader::{self, FOREVER, MENU_ASKED};
use psboot_formats::look::{self, Look, Looks};
use psboot_formats::programs::{self, SHELL};
use psboot_ui::{self as ui, Choice, Hot, Item, Listed, Menu, Os, Role};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::runtime::ResetType;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Handle, Status};

const TITLE: &str = "psboot";
const WINDOWS: &str = "auto-windows";
const TO_SETUP: &str = "auto-reboot-to-firmware-setup";

/// systemd-boot's watchdog for what it starts, in seconds, and its code.
const WATCHDOG: (usize, u64) = (5 * 60, 0x10000);

/// psboot.open= for psboot's Linux: what to open first in its menu.
fn open(what: &str) -> &'static [u8] {
    if what.contains(char::is_whitespace) {
        return MENU;
    }
    format!("psboot.open={what}").leak().as_bytes()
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
    let all = unsafe { all::all(bs, li.device_handle, &state(bs, asks.sb)) }?;
    if all.on.is_empty() {
        return Err("no entries that the firmware finds");
    }
    other_conf(li, asks, all.order.first().map(|&i| &all.on[i].part))?;
    let esp = unsafe { File::root(bs, li.device_handle) }.ok_or("psboot's partition does not read")?;
    let mut auto = auto(st, &esp, li, &asks.conf);
    if all.windows && asks.conf.auto[0] != Some(false) {
        auto.insert(0, WINDOWS.into());
    }
    let edit = commands(asks);
    let (mut rows, mut items, mut looks) = (vec![], vec![], Looks::default());
    for (n, on) in all.on.iter().enumerate() {
        for (at, (source, e)) in on.part.list.iter().enumerate() {
            let title =
                e.title.clone().unwrap_or_else(|| format!("{}\\{}", source.dir, source.name).replace('\\', "/"));
            // The root by what the firmware knows of it, whichever name it goes by.
            let node = |r: String| all.volume(&r).map_or(r, |v| format!("volume {v}"));
            let look = look(bs, &all, on, &esp, (e, &title), &mut looks);
            let system = System::of(&title, e, || on.auto.clone(), node, |_| None);
            let dead = e.tries.is_some_and(|(left, _)| left == 0);
            let title = if dead { format!("{title} (failed)") } else { title };
            let root = all.volumes[on.volume].name().into();
            items.push(Item { title: title.clone(), root, look, edit: edit && !e.program, ..Default::default() });
            let (version, id) = (e.version.clone().unwrap_or_default(), loader_id_by(&source.name, e));
            rows.push(Row { title, version, system, id, at: (n, at), program: e.program });
        }
    }
    let programs = auto.iter().filter_map(|id| program(id)).collect();
    Ok(Shown { all, programs, rows, items, auto })
}

/// Whether there is an editor and a command line, as [`Policy`](psboot's) has them.
fn commands(asks: &Asks) -> bool {
    !asks.sb && asks.conf.editor
}

/// What an item after the entries does.
enum More {
    Program(usize),
    Open(&'static str),
}

/// The items after the entries, as psboot's Linux has them.
fn more(s: &Shown) -> Vec<(Item, More)> {
    let item = |id: &str, title: &str, icon: &str| Item {
        id: id.into(),
        title: title.into(),
        look: Look::system(icon, title, ui::accent::SYSTEM),
        ..Default::default()
    };
    let mut v = vec![];
    if s.auto.iter().any(|id| id == WINDOWS) {
        v.push((Item { os: Os::Windows, ..item(WINDOWS, "Windows", "windows") }, More::Open("boot:auto-windows")));
    }
    if s.all.locked {
        v.push((item("", "Unlock encrypted volumes", "locked"), More::Open("unlock")));
    }
    for (n, (source, _)) in s.programs.iter().enumerate() {
        let Some((title, icon)) = programs::shown(&source.name) else { continue };
        let role = if source.name == SHELL { Role::Shell } else { Role::None };
        v.push((Item { role, ..item(&source.name, title, icon) }, More::Program(n)));
    }
    v.push((item("", "Advanced", "advanced"), More::Open("advanced")));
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
    /// systemd-boot's names of the entries, by their items.
    ids: Vec<&'a str>,
    secs: &'a Cell<u64>,
    /// psboot.menu= is given.
    given: bool,
    version: &'a str,
    auto: &'a [String],
}

impl ui::Keys for Keys<'_> {
    fn prefer(&self, sel: usize, preferred: bool) -> Option<String> {
        self.ids.get(sel).map(|id| loader::prefer(&Efi(self.st), id, preferred))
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
        !ui::themes::installed().is_empty()
    }

    fn power(&self, role: Role) -> bool {
        let id = match role {
            Role::Firmware => TO_SETUP,
            Role::Restart => "auto-reboot",
            _ => "auto-poweroff",
        };
        self.auto.iter().any(|a| a == id)
    }
}

/// What was picked.
enum Pick {
    /// The entry of this row.
    Boot(usize),
    Edit(usize),
    Program(usize),
    /// psboot's Linux, to open this.
    Open(&'static str),
    /// The menu again, on item `.0`, what there is to boot looked at anew.
    Again(usize, Option<u64>),
}

pub(super) unsafe fn show(
    st: &SystemTable,
    bs: &BootServices,
    image: Handle,
    li: &LoadedImageProtocol,
    asks: &mut Asks,
    key: &mut Key,
    h: Here,
) -> Result<&'static [u8], Why> {
    if !console::has_screen(bs) || asks.words().any(|w| w == "psboot.ui=text") {
        return Err("a menu in text");
    }
    if asks.conf.beep {
        return Err("a menu that beeps");
    }
    if unsafe { pad::there(bs) } {
        return Err("a menu for a game pad");
    }
    if h.esp.has("\\psboot\\connection.json") || plugged(bs, &h.esp) {
        return Err("a menu with plugins, or with Bluetooth or Wi-Fi set up");
    }
    ui::seed();
    let words: Vec<&str> = asks.words().collect();
    psboot_rt::set_kernel_cmdline(&words.join(" "));
    psboot_rt::hush_by_default();
    let given = words.iter().any(|w| w.starts_with("psboot.menu="));
    let mut s = unsafe { shown(st, bs, li, asks) }?;
    // From here on this is the menu: no key brings another, the firmware does not restart the machine under it, and it
    // is asked for once.
    key.off = true;
    unsafe {
        let _ = (bs.set_watchdog_timer)(0, WATCHDOG.1, 0, null());
        if asks.asked.menu_once.is_some() {
            let _ = vars::keep(st, "LoaderConfigTimeoutOneShot", None);
        }
    }
    psboot_rt::log!("menu through the firmware");
    let version = Pe::whole(unsafe { loaded(li) }).section(b".psbver").and_then(|v| str::from_utf8(v).ok());
    let version = version.unwrap_or(env!("CARGO_PKG_VERSION")).trim_end_matches('\0');
    let held = key.first.and_then(|(scan, c)| ui::typed_before(scan, c));
    let timeout = Cell::new(if h.choice.hidden { 0 } else { h.choice.menu });
    let mut resume = Resume {
        secs: Some(h.choice.menu).filter(|&s| !key.pressed && s != 0 && s != FOREVER),
        held: held.filter(|h| matches!(h, Hot::Entry(_) | Hot::Next(_))),
        ..Default::default()
    };
    loop {
        for (var, to) in
            [("LoaderEntryPreferred", &mut asks.asked.preferred), ("LoaderEntryDefault", &mut asks.asked.default)]
        {
            *to = unsafe { vars::text(st, var) };
        }
        let m = Up { st, bs, asks, s: &s, version, given, timeout: &timeout };
        let (on, at) = match m.menu(core::mem::take(&mut resume)) {
            Pick::Open(what) => return Ok(unsafe { to_linux(st, MENU_ASKED, what) }),
            Pick::Edit(row) => return Ok(unsafe { to_linux(st, MENU_ASKED, &format!("edit:{}", m.name(row))) }),
            Pick::Again(sel, secs) => {
                resume = Resume { sel: Some(sel), secs, ..Default::default() };
                match unsafe { shown(st, bs, li, asks) } {
                    Ok(new) => s = new,
                    Err(why) => return Ok(unsafe { to_linux(st, why, "menu") }),
                }
                continue;
            }
            Pick::Boot(row) => s.rows[row].at,
            Pick::Program(n) => (s.all.on.len(), n),
        };
        let name = match on < s.all.on.len() {
            true => m.name(s.rows.iter().position(|r| r.at == (on, at)).unwrap_or(0)),
            false => s.programs[at].0.name.clone(),
        };
        let started = unsafe { booted(st, bs, image, li, asks, s, (on, at)) };
        // What came back, or did not start, may have changed anything.
        match started.map(|why| (why, unsafe { shown(st, bs, li, asks) })) {
            Ok((why, Ok(new))) => {
                s = new;
                ui::tell(TITLE, &why, "");
            }
            Ok((why, Err(_))) => return Ok(unsafe { to_linux(st, &why, "menu") }),
            Err(why) => return Ok(unsafe { to_linux(st, why, &format!("boot:{name}")) }),
        }
    }
}

/// psboot's Linux boots, for `why`, and opens `what`.
unsafe fn to_linux(st: &SystemTable, why: &str, what: &str) -> &'static [u8] {
    unsafe { vars::not_direct(st, why) };
    open(what)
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
) -> Result<String, Why> {
    let Here { options, machine, esp, .. } = unsafe { super::here(st, bs, li, asks) }?;
    let mut ids: Vec<String> = vec![];
    for id in s.rows.into_iter().map(|r| r.id).chain(s.auto) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let on = match s.all.on.into_iter().nth(on) {
        Some(on) => on.part,
        None => unsafe { beside(bs, li, s.programs) }?,
    };
    startable(&on, at)?;
    let ready = unsafe { load(st, bs, image, asks.sb, &options, (on.dev, &on.root), &on.list[at]) }?;
    psboot_rt::log!("booting {}", on.list[at].0.name);
    let _ = unsafe { (bs.set_watchdog_timer)(WATCHDOG.0, WATCHDOG.1, 0, null()) };
    let c = Chosen { options, machine, esp, on, at, ids };
    let came = unsafe { start(st, bs, asks, c, &ready) }.inspect_err(|_| unsafe { ready.forget(bs) });
    let _ = unsafe { (bs.set_watchdog_timer)(0, WATCHDOG.1, 0, null()) };
    came
}

/// Whether psboot's directory has a plugin, which may have items of its own in the menu.
fn plugged(bs: &BootServices, root: &File) -> bool {
    let psb = |n: &str, is_dir: bool| !is_dir && n.to_lowercase().ends_with(".psb");
    ["\\psboot", "\\psboot\\plugins"].iter().any(|d| names(bs, root, d, psb).is_none_or(|v| !v.is_empty()))
}

/// How the menu shows.
#[derive(Default)]
struct Resume {
    /// The item picked when it was left; none: the default.
    sel: Option<usize>,
    secs: Option<u64>,
    /// The key of an entry's own that asked for the menu.
    held: Option<Hot>,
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
}

impl Up<'_> {
    /// Row `n` for psboot's Linux: the GUID of its partition and its name there.
    fn name(&self, n: usize) -> String {
        let r = &self.s.rows[n];
        format!("{}/{}", self.s.all.on[r.at.0].part.uuid, r.id)
    }

    /// The row the menu starts on, or the item after the entries.
    fn default(&self) -> Result<usize, String> {
        let All { on, order, default, .. } = &self.s.all;
        let lists: Vec<&List> = order.iter().map(|&i| &on[i].part.list).collect();
        let row = |at| self.s.rows.iter().position(|r| r.at == at).unwrap_or(0);
        for w in self.asks.choice(self.asks.words(), None).default {
            match pick(&lists, &self.s.programs, None, core::slice::from_ref(&w)) {
                Ok(Some((n, at))) if n < lists.len() => return Ok(row((order[n], at))),
                Ok(Some(_)) => return Err(w.name),
                Err(_) if w.name == WINDOWS && self.s.auto.contains(&w.name) => return Err(w.name),
                _ => {}
            }
        }
        Ok(row((order[0], *default)))
    }

    fn keys<'b>(&'b self, ids: Vec<&'b str>) -> Keys<'b> {
        let Up { st, given, version, timeout, .. } = *self;
        Keys { st, ids, secs: timeout, given, version, auto: &self.s.auto }
    }

    fn kinds(&self, rows: impl Iterator<Item = usize>) -> Vec<char> {
        rows.map(|i| if self.s.rows[i].program { ' ' } else { 'l' }).collect()
    }

    fn menu(&self, resume: Resume) -> Pick {
        let s = self.s;
        let start = self.default();
        let groups = ui::grouped(&s.rows, *start.as_ref().unwrap_or(&0));
        let mut entries: Vec<Item> = groups.iter().map(|g| g.item(&s.items, &s.rows, false)).collect();
        let (items, does): (Vec<Item>, Vec<More>) = more(s).into_iter().unzip();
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
            (_, Some(More::Program(n))) => Pick::Program(*n),
            (_, Some(More::Open(what))) => Pick::Open(what),
            _ => Pick::Again(0, None),
        };
        // As psboot's Linux: an entry's own key held boots that entry. Not Advanced, the last.
        if let Some(i) = resume.held.and_then(|h| ui::shortcut(h, default, &kinds[..kinds.len() - 1])) {
            return of(i);
        }
        let keys = self.keys(groups.iter().map(|g| &s.rows[g.head].id[..]).collect());
        let there = all::count(self.bs);
        let notes = || self.asks.sb.then(|| "Secure Boot: only signed kernels boot".into()).into_iter().collect();
        let choice = ui::choose(Menu {
            title: TITLE,
            entries: &entries,
            row: true,
            default: resume.sel.filter(|&i| i < entries.len()).unwrap_or(default),
            secs: resume.secs,
            notes: &notes,
            shell: commands(self.asks),
            news: &|| all::count(self.bs) != there,
            hot: &|h, sel| ui::typed_key(h, sel, &kinds, &keys),
            ..Default::default()
        });
        match choice {
            Choice::Boot(i) | Choice::Waited(i) => of(i),
            Choice::More(i) => groups.get(i).map_or(Pick::Again(i, None), |g| self.versions(g, i, &entries[i].title)),
            Choice::Edit(i) => groups.get(i).map_or(Pick::Again(i, None), |g| Pick::Edit(g.head)),
            Choice::Shell(_) => Pick::Open("shell"),
            Choice::Hot(h, i) => self.ended(h, i),
            Choice::News(i, left, touched) => Pick::Again(i, left.filter(|_| !touched)),
            Choice::Back => Pick::Again(default, None),
        }
    }

    /// The versions of `g`, item `n` of the menu.
    fn versions(&self, g: &ui::Group, n: usize, title: &str) -> Pick {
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
            ..Default::default()
        });
        match choice {
            Choice::Boot(i) => Pick::Boot(g.all[i]),
            Choice::Edit(i) => Pick::Edit(g.all[i]),
            Choice::Shell(_) => Pick::Open("shell"),
            Choice::Hot(h, _) => self.ended(h, n),
            _ => Pick::Again(n, None),
        }
    }

    /// A typed key that ended the menu on item `n`: its page, or the machine restarts or shuts down.
    fn ended(&self, h: Hot, n: usize) -> Pick {
        match h {
            Hot::Help => ui::read(TITLE, "Keys", &ui::keys(commands(self.asks), commands(self.asks))),
            Hot::Themes => return Pick::Open("themes"),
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
            Hot::Restart => self.reset(ResetType::COLD),
            Hot::Off => self.reset(ResetType::SHUTDOWN),
            _ => {}
        }
        Pick::Again(n, None)
    }

    fn reset(&self, how: ResetType) {
        unsafe { ((*self.st.runtime_services).reset_system)(how, Status::SUCCESS, 0, null()) };
    }
}
