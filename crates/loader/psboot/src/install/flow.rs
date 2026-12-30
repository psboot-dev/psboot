//! The screens of an install, a step at a time: the system, its desktop, the drive, a check of it all, the running
//! installer and its end. Esc goes a step back.
use super::api::{Installer, Target};
use super::child::{Doing, run_child};
use super::free;
use super::hand::{self, Hand};
use super::model::{
    Change, Found, Image, Part, Shown, about, bar, contents, images, model, part_about, part_title, settings_text,
    size, store_parts, systems, targets, tile, what,
};
use super::screens::{Line, Screens, line};
use crate::live::{self, Offer, Try};
use crate::{log, ui};
use psboot_blk::drives::Drive;
use psboot_blk::free::Room;
use psboot_images::known::Known;
use psboot_images::registry::Reference;
use psboot_images::settings::{Backend, Filesystem};
use psboot_images::store::DIR;

/// The partition table of `drive` repaired once agreed to, where the installer finds a copy of it damaged: whether
/// it is whole, or was. The partitions are the ones psboot read, from the whole copy.
pub(crate) fn repaired(s: &mut dyn Screens, i: &dyn Installer, drive: &Drive) -> bool {
    let Some(why) = i.damaged(drive) else { return true };
    let name = model(drive);
    let what = format!(
        "{why}: a write of it was cut short. The damaged copy is written again from the whole one. The partitions \
         stay as they are, and nothing else on the drive changes. Until then the drive is not changed."
    );
    if !s.agree(&format!("Repair {name} first?"), &what, line("Repair the partition table", "", "warning")) {
        return false;
    }
    log!("repair: the partition table of {}", drive.name);
    match i.repair(&drive.name) {
        Ok(child) => run_child(s, i, child, &format!("Repairing the partition table of {name}"), Doing::Repair),
        Err(e) => {
            s.tell("The installer did not start", &e);
            false
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Nothing,
    /// An install or a removal failed or was stopped: the drives' partitions may not be the ones the menu read.
    Failed,
    /// The installed system is among the entries once the disks are read again.
    Boot,
    Restart,
}

/// The drives and their image stores read again, after a store.
pub(crate) fn again(look: &dyn Fn() -> Found, old: &Found) -> Found {
    Found { changed: old.changed, ..look() }
}

/// The screens, from the image to the install's end; `look` reads the drives and the stores, `connect` looks for the
/// network and gives its interface. `live` boots an image to try it, and says why not; None: none is offered to try.
pub(crate) fn flow(
    s: &mut dyn Screens,
    i: &dyn Installer,
    look: &dyn Fn() -> Found,
    connect: &dyn Fn() -> Option<String>,
    live: Option<Boots>,
) -> Outcome {
    let net = connect();
    s.busy("Looking for images");
    let mut found = look();
    let known = i.images();
    let (image, typed, way, place, backend) = (None, None, None, None, None);
    let mut flow =
        Flow { s, i, look, found: &mut found, connect, net, live, known, image, typed, way, place, fs: 0, backend };
    let mut at = SYSTEM;
    let o = loop {
        let next = match at {
            SYSTEM => flow.system(),
            DESKTOP => flow.desktop(),
            DRIVE => flow.drive(),
            _ => flow.check(),
        };
        match next {
            Next::Step(n) => at = n,
            Next::End(o) => break o,
        }
    };
    s.steps(None);
    match o {
        Outcome::Nothing if found.changed => Outcome::Failed,
        o => o,
    }
}

/// Boots an image to try it, and says why not.
pub(crate) type Boots<'a> = &'a mut dyn FnMut(&Try) -> String;

const NO_NETWORK: &str = "There is no network to download it with";

/// The image whose reference is typed, `last` at first; None: Esc. One of `images` is that one.
fn another(s: &mut dyn Screens, last: &str, images: &[Image], known: &[Known]) -> Option<Image> {
    let mut text = last.to_string();
    let mut note = "A bootc image for this machine, as quay.io/fedora/fedora-bootc:45".to_string();
    loop {
        text = s.ask("Another image", &note, &text)?;
        match typed_reference(&text) {
            Ok(r) => {
                let image = r.to_string();
                let listed = images.iter().find(|m| m.image == image).cloned();
                return Some(listed.unwrap_or_else(|| Image::of(known, &image)));
            }
            Err(e) => note = e,
        }
    }
}

/// The reference typed, also as it is pasted: from a browser with https://, as skopeo writes it with docker://.
pub(crate) fn typed_reference(text: &str) -> Result<Reference, String> {
    let text = text.trim();
    if text.starts_with("http://") {
        return Err(format!("{text}: only a registry with https"));
    }
    Reference::parse(["https://", "docker://"].iter().find_map(|s| text.strip_prefix(s)).unwrap_or(text))
}

/// What of a drive the system takes.
enum Place {
    Erased,
    /// In free space, with that many GiB or all of it.
    Free(Room, Option<u64>),
    Hand(Box<Hand>),
}

impl Place {
    fn change(&self, d: &Drive) -> Change {
        match self {
            Place::Erased => Change::All,
            Place::Free(r, gib) => Change::New(*r, bytes(d, r, *gib)),
            Place::Hand(h) => Change::Part(h.root.n),
        }
    }

    /// What it takes, in a few words.
    fn says(&self, d: &Drive) -> String {
        match self {
            Place::Erased => "The whole drive".into(),
            Place::Free(r, gib) => format!("{} of its free space", size(bytes(d, r, *gib))),
            Place::Hand(h) => format!("Partition {}", h.root.n),
        }
    }
}

/// How large a new partition in `r` of `d` is: `gib`, or all of it.
fn bytes(d: &Drive, r: &Room, gib: Option<u64>) -> u64 {
    gib.map_or(r.bytes(d.sector), |g| g << 30)
}

/// Where the system goes.
struct Goes {
    drive: Drive,
    target: Target,
    place: Place,
}

const SYSTEM: usize = 0;
const DESKTOP: usize = 1;
const DRIVE: usize = 2;
const CHECK: usize = 3;
const INSTALL: usize = 4;
const DONE: usize = 5;

/// What a step leads to.
enum Next {
    Step(usize),
    End(Outcome),
}

/// What a line of the drive's step does; the numbers are those of the drives as shown.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Free(usize),
    Erase(usize),
    Hand(usize),
    /// Says why not.
    Out(usize),
    Try,
    Download,
}

const FREE: &str = "In its free space";
const ERASE: &str = "Erase the whole drive";
const BY_HAND: &str = "Partition by hand";

/// The steps and what was chosen in them.
struct Flow<'a, 'b> {
    s: &'a mut dyn Screens,
    i: &'a dyn Installer,
    look: &'a dyn Fn() -> Found,
    found: &'a mut Found,
    connect: &'a dyn Fn() -> Option<String>,
    net: Option<String>,
    live: Option<Boots<'b>>,
    known: Vec<Known>,
    image: Option<Image>,
    /// The last reference typed.
    typed: Option<String>,
    /// The drive and the line picked last in the drive's step, and which size.
    way: Option<(String, String, usize)>,
    place: Option<Goes>,
    /// Which of the installer's file systems.
    fs: usize,
    backend: Option<Backend>,
}

impl Flow<'_, '_> {
    /// The screens from here on are in step `at`, those before it done.
    fn rail(&mut self, at: usize) {
        let image = self.image.as_ref();
        let chosen = [
            ("System", image.map(|m| m.system.clone())),
            ("Desktop", image.map(|m| m.desktop.clone())),
            ("Drive", self.place.as_ref().map(|p| p.drive.model.clone()).filter(|m| !m.is_empty())),
            ("Check", None),
            ("Install", None),
        ];
        let name = |(n, (name, value)): (usize, (&str, Option<String>))| {
            (name.to_string(), value.filter(|_| n < at).unwrap_or_default())
        };
        let names = chosen.into_iter().enumerate().map(name).collect();
        self.s.steps(Some(ui::Steps { title: "Install".into(), names, at, tiles: at == SYSTEM }));
    }

    fn images(&self) -> Vec<Image> {
        images(&self.found.layouts, &self.known)
    }

    /// What can be tried.
    fn offers(&self) -> Vec<Offer> {
        if self.live.is_none() {
            return vec![];
        }
        let mut v = live::offers(self.found, Some(self.i).filter(|i| i.stores()), &self.known);
        if let Some(m) = self.image.as_ref().filter(|m| self.i.stores() && !v.iter().any(|o| o.image() == m.image)) {
            v.push(Offer::Download(m.clone()));
        }
        v.retain(|o| self.net.is_some() || !matches!(o, Offer::Download(_)));
        v
    }

    /// `offer` tried, outside the steps; back from it, the image is as it is stored now.
    fn try_it(&mut self, offer: &Offer) {
        let Some(boot) = &mut self.live else { return };
        self.s.steps(None);
        live::try_it(self.s, self.i, self.look, self.found, offer, *boot);
    }

    /// Where `m` comes from.
    fn from(&self, m: &Image) -> String {
        let on = m.stored.join(", ");
        match (m.stored.is_empty(), m.offline, &self.net) {
            (true, _, Some(_)) => format!("{}, from the network", m.image),
            (true, _, None) => format!("{}. {NO_NETWORK}", m.image),
            (false, true, _) => format!("{}, stored on {on}", m.image),
            (false, false, Some(_)) => format!("{}, stored on {on}; its installer from the network", m.image),
            (false, false, None) => {
                format!("{}, stored on {on}; its installer is not, and there is no network", m.image)
            }
        }
    }

    /// Whether `m` cannot be had: it is stored nowhere and there is no network.
    fn away(&self, m: &Image) -> bool {
        m.stored.is_empty() && self.net.is_none()
    }

    /// The network looked for again; says so when there is still none.
    fn no_network(&mut self) {
        self.net = (self.connect)();
        if self.net.is_some() {
            return;
        }
        let note = format!("Connect to a network, or {}.", self.i.words().store_how_in_menu());
        self.s.tell("No network", &note);
    }

    fn system(&mut self) -> Next {
        self.rail(SYSTEM);
        let images = self.images();
        let systems = systems(&images);
        // Those stored under no reference are only tried.
        let mut only = self.offers();
        only.retain(|o| matches!(o, Offer::Ready(t) if images.iter().all(|m| m.image != t.live.image)));
        let mut lines: Vec<Line> = vec![];
        for (name, of) in &systems {
            let (icon, color) = tile(name);
            let sub = match of[..] {
                [m] => self.from(m),
                _ => {
                    let some = of.iter().take(3).map(|m| m.desktop.as_str()).collect::<Vec<_>>().join(", ");
                    if of.len() > 3 { some + ", …" } else { some }
                }
            };
            let value = match of.len() {
                _ if of.iter().any(|m| !m.stored.is_empty()) => "Stored".into(),
                1 => String::new(),
                n => format!("{n} to pick from"),
            };
            let off = of.iter().all(|m| self.away(m));
            lines.push(Line { color: Some(color), off, ..line(*name, sub, icon).value(value) });
        }
        lines.extend(only.iter().filter_map(|o| if let Offer::Ready(t) = o { Some(live::row(t)) } else { None }));
        for l in &mut lines[systems.len()..] {
            l.value = "Try only".into();
        }
        let sub = if self.net.is_some() { "Any bootc image in a registry, by its reference" } else { NO_NETWORK };
        lines.push(Line { off: self.net.is_none(), ..line("Another image", sub, "edit") });
        let at = self
            .image
            .as_ref()
            .map(|m| systems.iter().position(|s| s.1.iter().any(|i| i.image == m.image)).unwrap_or(lines.len() - 1));
        let first = lines.iter().position(|l| !l.off).unwrap_or(0);
        let Some(n) = self.s.choose("Which system?", &lines, at.unwrap_or(first)) else {
            return Next::End(Outcome::Nothing);
        };
        if lines[n].off {
            self.no_network();
            return Next::Step(SYSTEM);
        }
        if let Some((_, of)) = systems.get(n) {
            // The desktop picked before, where it is this system's.
            if !self.image.as_ref().is_some_and(|m| of.iter().any(|i| i.image == m.image)) {
                self.image = Some(of[0].clone());
            }
            return Next::Step(if of.len() > 1 { DESKTOP } else { DRIVE });
        }
        if let Some(o) = only.get(n - systems.len()) {
            self.try_it(o);
            return Next::Step(SYSTEM);
        }
        let last = self.typed.clone().unwrap_or_default();
        match another(self.s, &last, &images, &self.known) {
            Some(m) => {
                self.typed = Some(m.image.clone());
                self.image = Some(m);
                Next::Step(DRIVE)
            }
            None => Next::Step(SYSTEM),
        }
    }

    /// The images of the system chosen.
    fn desktops(&self) -> Vec<Image> {
        let system = self.image.as_ref().map(|m| m.system.as_str()).unwrap_or_default();
        self.images().into_iter().filter(|m| m.system == system).collect()
    }

    fn desktop(&mut self) -> Next {
        self.rail(DESKTOP);
        let of = self.desktops();
        let row = |m: &Image| {
            let name = if m.desktop.is_empty() { &m.name } else { &m.desktop };
            let value = if m.stored.is_empty() { "" } else { "Stored" };
            Line { off: self.away(m), ..line(name, self.from(m), "").value(value) }
        };
        let lines: Vec<Line> = of.iter().map(row).collect();
        let at = of.iter().position(|m| self.image.as_ref().is_some_and(|i| i.image == m.image)).unwrap_or(0);
        let Some(n) = self.s.choose("Which desktop?", &lines, at) else { return Next::Step(SYSTEM) };
        if lines[n].off {
            self.no_network();
            return Next::Step(DESKTOP);
        }
        self.image = Some(of[n].clone());
        Next::Step(DRIVE)
    }

    /// The step before the drive's.
    fn before_drive(&self) -> usize {
        if self.desktops().len() > 1 { DESKTOP } else { SYSTEM }
    }

    /// Every drive with the ways to install on it, those that are left out grey with why, then what needs no install.
    fn drive(&mut self) -> Next {
        self.rail(DRIVE);
        let Some(mut image) = self.image.clone() else { return Next::Step(SYSTEM) };
        // As it is stored now.
        if let Some(m) = self.images().into_iter().find(|m| m.image == image.image) {
            image = m;
            self.image = Some(image.clone());
        }
        // Its only store is no drive to erase; its free space is as good as any.
        let mut shown: Vec<Shown> = targets(self.found, self.i);
        for t in shown.iter_mut().filter(|t| t.room.is_none() && image.stored == [t.target.drive.as_str()]) {
            t.refuse(format!("{} is stored on it, and nowhere else", image.name));
        }
        shown.sort_by_key(|t| t.out.is_some());
        let mut ways: Vec<(Way, Line)> = shown.iter().enumerate().flat_map(|(n, t)| ways(n, t, &image.name)).collect();
        let offers = self.offers();
        let offer = offers.iter().find(|o| o.image() == image.image);
        let without = |title: &str, sub: String| Line { section: "Without installing", ..line(title, sub, "") };
        if let Some(o) = offer {
            ways.push((Way::Try, without("Try without installing", o.note())));
        }
        if image.stored.is_empty() && self.i.stores() {
            let note = format!("Saved in {DIR}/ on it, for later without the network");
            ways.push((Way::Download, without("Download to a USB drive", note)));
        }
        if ways.iter().all(|w| matches!(w.0, Way::Out(_))) {
            let why: Vec<String> =
                shown.iter().map(|t| format!("{}: {}", model(t.drive), t.out.as_deref().unwrap_or(""))).collect();
            let none = "None of the drives here is one the installer takes.".to_string();
            let note = if why.is_empty() { none } else { why.join("\n") };
            self.s.tell("No drive to install to", &note);
            return Next::Step(self.before_drive());
        }
        let on = |l: &Line| l.drive.as_ref().map(|d| d.name.clone()).unwrap_or_default();
        let last = self.way.as_ref().and_then(|(d, t, _)| ways.iter().position(|w| on(&w.1) == *d && w.1.title == *t));
        if let (Some(n), Some((_, _, pick))) = (last, &self.way) {
            let l = &mut ways[n].1;
            l.pick = (*pick).min(l.picks.len().saturating_sub(1));
        }
        let at = last.or(ways.iter().position(|w| !w.1.off)).unwrap_or(0);
        let (ways, mut lines): (Vec<Way>, Vec<Line>) = ways.into_iter().unzip();
        let Some(n) = self.s.page("Where to install it?", "", &mut lines, at) else {
            return Next::Step(self.before_drive());
        };
        self.way = Some((on(&lines[n]), lines[n].title.clone(), lines[n].pick));
        let t = match ways[n] {
            Way::Free(n) | Way::Erase(n) | Way::Hand(n) | Way::Out(n) => &shown[n],
            Way::Try => {
                if let Some(o) = offer {
                    self.try_it(o);
                }
                return Next::Step(DRIVE);
            }
            Way::Download => {
                self.s.steps(None);
                if download(self.s, self.i, self.found, &image.image, &image.name, false).is_some() {
                    self.s.busy("Looking for images");
                    *self.found = again(self.look, self.found);
                }
                return Next::Step(DRIVE);
            }
        };
        if let Some(why) = &t.out {
            self.s.tell(&format!("Not on {}", model(t.drive)), why);
            return Next::Step(DRIVE);
        }
        if t.damaged.is_some() && !repaired(self.s, self.i, t.drive) {
            return Next::Step(DRIVE);
        }
        let (drive, target) = (t.drive.clone(), t.target.clone());
        self.place = Some(match (ways[n], t.room) {
            (Way::Free(_), Some(r)) => {
                let gib = free::sizes(r.bytes(drive.sector)).get(lines[n].pick).copied().flatten();
                Goes { drive, target, place: Place::Free(r, gib) }
            }
            (Way::Hand(_), _) => {
                let name = drive.name.clone();
                let hand = hand::pick(self.s, self.i, self.found, self.look, self.net.is_some(), &image.name, &name);
                let Some(h) = hand else { return Next::Step(DRIVE) };
                let target = Target { settings: h.by.settings.clone(), ..target };
                Goes { drive: h.drive.clone(), target, place: Place::Hand(Box::new(h)) }
            }
            _ => Goes { drive, target, place: Place::Erased },
        });
        Next::Step(CHECK)
    }

    /// All that was chosen, each to change, and what is lost, before anything is written.
    fn check(&mut self) -> Next {
        self.rail(CHECK);
        let (Some(image), Some(goes)) = (&self.image, &self.place) else { return Next::Step(DRIVE) };
        let Goes { drive, target, place } = goes;
        let esp = match place {
            Place::Hand(h) => h.by.esp.as_deref(),
            _ => self.found.esp.as_deref(),
        };
        // On a drive that is not erased, a backend that keeps its boot files on an ESP puts them on psboot's.
        let shared = |b: Backend| esp.filter(|_| !matches!(place, Place::Erased) && b.uses_esp());
        let systems = self.i.filesystems();
        let Some(&fs) = systems.get(self.fs) else { return Next::Step(DRIVE) };
        let backends = self.i.backends(fs, drive, esp);
        let offered: Vec<Backend> = backends.iter().filter(|b| b.1.is_none()).map(|b| b.0).collect();
        let refused: Vec<String> =
            backends.iter().filter_map(|(b, why)| Some(format!("No {} here: {}", b.name(), why.as_ref()?))).collect();
        let Some(&first) = offered.first() else {
            self.s.tell(&format!("Cannot install on {}", model(drive)), &refused.join("\n"));
            return Next::Step(DRIVE);
        };
        let chosen = self.backend.filter(|b| offered.contains(b)).unwrap_or(first);
        let (what, yes) = confirmation(image, drive, target, place);
        let heading = heading(drive, target, bar(drive, &image.name, &place.change(drive)));
        let mut rows = vec![(Row::Step(SYSTEM), line("System", self.from(image), "").value(&image.system))];
        if !image.desktop.is_empty() {
            let step = self.before_drive();
            rows.push((Row::Step(step), line("Desktop", "", "").value(&image.desktop)));
        }
        if systems.len() > 1 {
            let picks = systems.iter().map(|f| pick(f.name, about_filesystem(f))).collect();
            rows.push((Row::Filesystem, Line { picks, pick: self.fs, ..line("File system", "", "") }));
        }
        if backends.len() > 1 {
            let about = |b: Backend| match shared(b) {
                Some(e) => format!("{}. Its boot files go on psboot's ESP, {e}, beside psboot's", about_backend(b)),
                None => about_backend(b).into(),
            };
            let l = line("bootc backend", "", "");
            let l = match offered[..] {
                [b] => Line { sub: format!("{}. {}", about(b), refused.join(". ")), ..l.value(b.name()) },
                _ => {
                    let at = offered.iter().position(|b| *b == chosen).unwrap_or(0);
                    Line { picks: offered.iter().map(|&b| pick(b.name(), about(b))).collect(), pick: at, ..l }
                }
            };
            rows.push((Row::Backend, l));
        }
        let to = rows.len();
        let sub = "Enter goes back to pick another drive, or another way to install on it";
        rows.push((Row::Step(DRIVE), Line { drive: Some(heading), ..line("Drive", sub, "").value(place.says(drive)) }));
        rows.push((Row::Install, yes));
        // What erases is not a key away.
        let at = if matches!(place, Place::Free(..)) { to + 1 } else { to };
        let (rows, mut lines): (Vec<Row>, Vec<Line>) = rows.into_iter().unzip();
        let n = self.s.page("Check before it starts", &format!("Nothing has been written yet. {what}"), &mut lines, at);
        let left = |row| rows.iter().position(|r| *r == row).map(|n| lines[n].pick);
        self.fs = left(Row::Filesystem).unwrap_or(self.fs);
        let backend = left(Row::Backend).and_then(|n| offered.get(n)).copied().unwrap_or(first);
        self.backend = Some(backend);
        match n.map(|n| rows[n]) {
            None => return Next::Step(DRIVE),
            Some(Row::Step(n)) => return Next::Step(n),
            // Enter takes the next one, as Right does.
            Some(Row::Filesystem) => {
                self.fs = (self.fs + 1) % systems.len();
                return Next::Step(CHECK);
            }
            Some(Row::Backend) => {
                let at = offered.iter().position(|b| *b == backend).unwrap_or(0);
                self.backend = offered.get((at + 1) % offered.len()).copied();
                if !refused.is_empty() {
                    self.s.tell("bootc backend", &refused.join("\n"));
                }
                return Next::Step(CHECK);
            }
            Some(Row::Install) if self.net.is_none() && !image.offline => {
                self.no_network();
                return Next::Step(CHECK);
            }
            Some(Row::Install) => {}
        }
        let fs = systems[self.fs];
        if let Some((_, Some(why))) = self.i.backends(fs, drive, esp).into_iter().find(|b| b.0 == backend) {
            self.s.tell(&format!("No {} with {}", backend.name(), fs.name), &why);
            return Next::Step(CHECK);
        }
        let esp = shared(backend);
        let text = settings_text(image, target, fs, backend).and_then(|text| match place {
            Place::Erased => Ok(text),
            Place::Free(_, gib) => free::settings(text, &free::label(&image.image, &self.found.drives), *gib, esp),
            Place::Hand(h) => free::settings(text + &h.parts()?, &h.label(&image.image, &self.found.drives), None, esp),
        });
        let text = match text {
            Ok(t) => t,
            Err(e) => {
                self.s.tell("Cannot install", &e);
                return Next::Step(CHECK);
            }
        };
        let (name, on) = (image.name.clone(), model(drive));
        self.rail(INSTALL);
        match run(self.s, self.i, &text, &format!("Installing {name} on {on}"), self.net.as_deref()) {
            Ok(()) => {}
            Err(Outcome::Nothing) => return Next::Step(CHECK),
            Err(o) => return Next::End(o),
        }
        self.rail(DONE);
        let lines = [line("Back to the menu", "The new system is picked there", "back"), line("Restart", "", "power")];
        Next::End(match self.s.choose(&format!("{name} is installed"), &lines, 0) {
            Some(1) => Outcome::Restart,
            _ => Outcome::Boot,
        })
    }
}

/// What a line of the check does.
#[derive(Clone, Copy, PartialEq)]
enum Row {
    Step(usize),
    Filesystem,
    Backend,
    Install,
}

fn pick(value: &str, root: impl Into<String>) -> ui::Pick {
    ui::Pick { value: value.into(), root: root.into(), parts: vec![] }
}

/// The heading over the lines of `d`.
fn heading(d: &Drive, target: &Target, parts: Vec<ui::Part>) -> ui::Drive {
    ui::Drive { name: model(d), value: format!("{}, {}", what(d, target), size(d.size)), parts }
}

/// The ways to install the image `name` on `t`, the drive `n`; one that is left out has one line, which says why.
fn ways(n: usize, t: &Shown, name: &str) -> Vec<(Way, Line)> {
    let d = t.drive;
    if t.out.is_some() {
        return vec![(Way::Out(n), Line { off: true, ..line(model(d), about(t), "") })];
    }
    let first = if t.damaged.is_some() { "Its partition table is repaired first. " } else { "" };
    let drive = || Some(heading(d, &t.target, bar(d, name, &Change::None)));
    let mut v = vec![];
    match (&t.only, &t.room) {
        (Some(_), _) => {}
        (None, Some(r)) => {
            let sizes = free::sizes(r.bytes(d.sector));
            let place = free::place(d, r);
            let one = |gib: &Option<u64>| {
                let new = bytes(d, r, *gib);
                let value = if gib.is_none() { format!("All, {}", size(new)) } else { size(new) };
                let root = format!("{first}Nothing on the drive is erased: a new partition {place}");
                ui::Pick { value, root, parts: bar(d, name, &Change::New(*r, new)) }
            };
            let picks: Vec<ui::Pick> = sizes.iter().map(one).collect();
            let pick = picks.len() - 1;
            v.push((Way::Free(n), Line { drive: drive(), picks, pick, ..line(FREE, "", "") }));
        }
        (None, None) => {
            let l = line(ERASE, format!("{first}{}", lost(d, "it")), "");
            v.push((Way::Erase(n), Line { drive: drive(), parts: bar(d, name, &Change::All), ..l }));
        }
    }
    if t.by_hand.is_some() {
        let sub = match &t.only {
            Some(why) => format!("{first}Only this way: {why}"),
            None => format!("{first}Pick the partitions for the system and /home, or change them first"),
        };
        v.push((Way::Hand(n), Line { drive: drive(), ..line(BY_HAND, sub, "") }));
    }
    v
}

/// What erasing `d`, called `on`, loses.
fn lost(d: &Drive, on: &str) -> String {
    match contents(d).as_str() {
        "blank" => format!("Nothing is on {on}"),
        c => format!("All on {on} is erased: {c}"),
    }
}

const UNDONE: &str = "This cannot be undone";

/// What installing `image` on `drive` does to it, and the line that starts it.
fn confirmation(image: &Image, drive: &Drive, target: &Target, place: &Place) -> (String, Line) {
    let (name, on) = (&image.name, model(drive));
    match place {
        Place::Erased => {
            let what = if target.what.is_empty() { "drive" } else { target.what.as_str() };
            let erase = format!("Erase the {what} and install");
            let about = format!("{}. Then {name} is installed on it.", lost(drive, &on));
            (about, Line { warn: true, ..line(erase, UNDONE, "") })
        }
        Place::Free(r, gib) => {
            let what = format!(
                "{name} gets a new partition of {} on {on}, {}. {}Nothing on the drive is erased.",
                size(bytes(drive, r, *gib)),
                free::place(drive, r),
                free::renumbered(drive, r.slot, true),
            );
            (what, line("Install", "", ""))
        }
        Place::Hand(h) => {
            let erase = format!("Erase partition {} and install", h.root.n);
            (format!("{} Then {name} is installed.", h.what()), Line { warn: true, ..line(erase, UNDONE, "") })
        }
    }
}

/// Where `image`, named `name`, is saved, with its live files when `live`: a partition picked, then saved there. Its
/// device once saved; None: not saved.
pub(crate) fn download(
    s: &mut dyn Screens,
    i: &dyn Installer,
    found: &Found,
    image: &str,
    name: &str,
    live: bool,
) -> Option<String> {
    let parts = store_parts(found, i);
    let usable: Vec<&Part> = parts.iter().filter(|p| p.out.is_none()).collect();
    if usable.is_empty() {
        let why: Vec<String> = parts.iter().map(|p| format!("{}: {}", part_title(p), p.out.unwrap_or(""))).collect();
        let note = match why.is_empty() {
            true => "Plug in a USB drive with a FAT or exFAT partition.".into(),
            false => why.join("\n"),
        };
        s.tell("No USB drive to save on", &note);
        return None;
    }
    loop {
        let lines: Vec<Line> = usable.iter().map(|p| line(part_title(p), part_about(found, p), "disk")).collect();
        let n = s.choose(&format!("Save {name} on"), &lines, 0)?;
        match save(s, i, usable[n], image, name, live, false) {
            Saved::Back => continue,
            Saved::Yes => return Some(usable[n].dev.clone()),
            Saved::No => return None,
        }
    }
}

/// What saving came to.
#[derive(Debug, PartialEq)]
pub(crate) enum Saved {
    /// Back on the confirmation.
    Back,
    Yes,
    /// It did not start or failed, which was shown.
    No,
}

/// The image `image`, named `name`, saved on `p` once agreed to, with its live files when `live`, the store's log
/// shown; `made`: it is there already, and its live files are made.
pub(crate) fn save(
    s: &mut dyn Screens,
    i: &dyn Installer,
    p: &Part,
    image: &str,
    name: &str,
    live: bool,
    made: bool,
) -> Saved {
    let on = part_title(p);
    let (what, saved, doing) = match made {
        false => (format!("Save {name}"), format!("{name} is saved"), format!("Saving {name}")),
        true => (
            format!("Make {name} ready to try"),
            format!("{name}'s live files are saved"),
            format!("Making {name} ready to try"),
        ),
    };
    let about = format!("{saved} in {DIR}/ on {on}; nothing else on it changes.");
    if !s.agree(&format!("Save on {on}?"), &about, line(what, "", "disk")) {
        return Saved::Back;
    }
    log!("store: {image} in the image store on {}{}", p.dev, if live { ", with its live files" } else { "" });
    let child = match i.store(image, &p.dev, live) {
        Ok(c) => c,
        Err(e) => {
            s.tell("The installer did not start", &e);
            return Saved::No;
        }
    };
    match run_child(s, i, child, &format!("{doing} on {on}"), Doing::Store) {
        true => Saved::Yes,
        false => Saved::No,
    }
}

fn about_filesystem(f: &Filesystem) -> &'static str {
    match f.name {
        "ext4" => "Simple and widely used",
        "btrfs" => "Has snapshots and compression",
        "xfs" => "Good with large files; it cannot be made smaller",
        _ => "",
    }
}

/// How bootc keeps the system and its updates on the drive.
fn about_backend(b: Backend) -> &'static str {
    match b {
        Backend::Ostree => "The usual one, for any bootc image",
        Backend::Composefs => "Newer; not every image works with it",
    }
}

/// Runs the installer with `settings` and shows its log until it ends; else what became of it.
fn run(s: &mut dyn Screens, i: &dyn Installer, settings: &str, head: &str, net: Option<&str>) -> Result<(), Outcome> {
    log!("install: the installer's settings:\n{}", settings.trim_end());
    let child = match i.start(settings, net) {
        Ok(c) => c,
        Err(e) => {
            s.tell("The installer did not start", &e);
            return Err(Outcome::Nothing);
        }
    };
    if run_child(s, i, child, head, Doing::Install) { Ok(()) } else { Err(Outcome::Failed) }
}
