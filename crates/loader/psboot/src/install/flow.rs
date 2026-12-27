//! The screens of an install, from the image to the running installer.
use super::api::{Installer, Target};
use super::child::{Doing, run_child};
use super::free::{self, How};
use super::hand::{self, Hand};
use super::model::{
    Found, Image, Part, Shown, about, contents, images, install_note, model, part_about, part_title, settings_text,
    size, store_parts, targets,
};
use super::screens::{Line, Screens, line};
use crate::live::{self, Offer, Try};
use crate::log;
use psboot_blk::drives::Drive;
use psboot_blk::free::Room;
use psboot_images::known::{self, Known};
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

/// The screens, from the image to the install's end; `look` reads the drives and the stores. `live` boots an image to
/// try it, and says why not; None: none is offered to try.
pub(crate) fn flow(
    s: &mut dyn Screens,
    i: &dyn Installer,
    look: &dyn Fn() -> Found,
    net: Option<&str>,
    live: Option<Boots>,
) -> Outcome {
    s.busy("Looking for images");
    let mut found = look();
    match images_flow(s, i, look, &mut found, net, live) {
        Outcome::Nothing if found.changed => Outcome::Failed,
        o => o,
    }
}

/// Boots an image to try it, and says why not.
pub(crate) type Boots<'a> = &'a mut dyn FnMut(&Try) -> String;

/// What to do with the image picked.
enum What<'a> {
    Install,
    Try(&'a Offer),
    Download,
}

const NO_NETWORK: &str = "There is no network to download it with";

fn images_flow(
    s: &mut dyn Screens,
    i: &dyn Installer,
    look: &dyn Fn() -> Found,
    found: &mut Found,
    net: Option<&str>,
    mut live: Option<Boots>,
) -> Outcome {
    let known = i.images();
    let some = |found: &Found, live: bool| {
        let images = images(&found.layouts, &known);
        let mut offers = if live { live::offers(found, Some(i).filter(|i| i.stores()), &known) } else { vec![] };
        offers.retain(|o| net.is_some() || !matches!(o, Offer::Download(_)));
        // Those stored under no reference are only tried.
        let (offers, only): (Vec<Offer>, Vec<Offer>) =
            offers.into_iter().partition(|o| images.iter().any(|m| m.image == o.image()));
        (images, offers, only)
    };
    // The last picked, which the list comes back to, and the last typed.
    let (mut last, mut typed) = (None, None);
    loop {
        let (images, mut offers, only) = some(found, live.is_some());
        let try_only = only.iter().filter_map(|o| if let Offer::Ready(t) = o { Some(live::row(t)) } else { None });
        let other = match net {
            Some(_) => line("Another image", "Any bootc image in a registry, by its reference", "edit"),
            None => Line { off: true, ..line("Another image", NO_NETWORK, "edit") },
        };
        let lines: Vec<Line> = images
            .iter()
            .map(|m| {
                let on = m.stored.join(", ");
                match (m.stored.is_empty(), m.offline, net) {
                    (true, _, Some(_)) => line(&m.name, format!("{}, from the network", m.image), "network"),
                    (true, _, None) => {
                        Line { off: true, ..line(&m.name, format!("{}. {NO_NETWORK}", m.image), "network") }
                    }
                    (false, true, _) => line(&m.name, format!("{}, stored on {on}", m.image), "disk").value("Stored"),
                    (false, false, _) => {
                        let sub = format!("{}, stored on {on}; its installer from the network", m.image);
                        line(&m.name, sub, "disk").value("Stored")
                    }
                }
            })
            .chain(try_only.map(|l| l.value("Try only")))
            .chain([other])
            .collect();
        let at = last.as_ref().and_then(|l| images.iter().position(|m| m.image == *l));
        let at = at.or(typed.as_ref().filter(|_| last.is_some()).map(|_| lines.len() - 1)).unwrap_or(0);
        let Some(n) = s.choose("Image", &lines, at) else { return Outcome::Nothing };
        if lines[n].off {
            let note = format!("Connect to a network, or {}.", i.words().store_how_in_menu());
            s.tell("No network", &note);
            continue;
        }
        if let (Some(o), Some(boot)) = (n.checked_sub(images.len()).and_then(|n| only.get(n)), &mut live) {
            live::try_it(s, i, look, found, o, *boot);
            continue;
        }
        let image = match images.get(n) {
            Some(m) => m.clone(),
            None => {
                let Some(m) = another(s, typed.as_deref().unwrap_or_default(), &images, &known) else { continue };
                typed = Some(m.image.clone());
                if live.is_some() && i.stores() && !images.iter().any(|o| o.image == m.image) {
                    offers.push(Offer::Download(m.clone()));
                }
                m
            }
        };
        last = Some(image.image.clone());
        let mut how = vec![(What::Install, line("Install", install_note(&targets(found, i)), "install"))];
        if let Some(o) = offers.iter().find(|o| o.image() == image.image) {
            how.push((What::Try(o), line("Try without installing", o.note(), "play")));
        }
        if image.stored.is_empty() && i.stores() {
            let note = format!("Saved in {DIR}/ on it, for later without the network");
            how.push((What::Download, line("Download to a USB drive", note, "network")));
        }
        // With one there is nothing to ask.
        let picked = match how.len() {
            1 => Some(0),
            _ => {
                let lines: Vec<Line> = how.iter().map(|h| h.1.clone()).collect();
                s.choose(&image.name, &lines, 0)
            }
        };
        match picked.map(|n| &how[n].0) {
            Some(What::Install) => {
                if let Some(o) = after_image(s, i, look, found, &image, net) {
                    return o;
                }
            }
            Some(What::Try(o)) => {
                if let Some(boot) = &mut live {
                    live::try_it(s, i, look, found, o, *boot);
                }
            }
            Some(What::Download) => {
                let saved = download(s, i, found, &image.image, &image.name, false);
                if saved.is_some() {
                    s.busy("Looking for images");
                    *found = again(look, found);
                }
            }
            None => {}
        }
    }
}

/// The image whose reference is typed, `last` at first; None: Esc. One of `images` is that one.
fn another(s: &mut dyn Screens, last: &str, images: &[Image], known: &[Known]) -> Option<Image> {
    let mut text = last.to_string();
    let mut note = "A bootc image for this machine, as quay.io/fedora/fedora-bootc:45".to_string();
    loop {
        text = s.ask("Image", &note, &text)?;
        match typed_reference(&text) {
            Ok(r) => {
                let image = r.to_string();
                let listed = images.iter().find(|m| m.image == image).cloned();
                let name = known::named(known, &image);
                return Some(listed.unwrap_or(Image { name, image, stored: vec![], offline: false }));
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

/// Where the system goes: a drive, and what of it.
enum Place {
    Erased,
    /// In free space, with that many GiB or all of it.
    Free(Room, Option<u64>),
    Hand(Box<Hand>),
}

/// From the drive on; None: back to the images.
fn after_image(
    s: &mut dyn Screens,
    i: &dyn Installer,
    look: &dyn Fn() -> Found,
    found: &mut Found,
    image: &Image,
    net: Option<&str>,
) -> Option<Outcome> {
    loop {
        // Its only store is no drive to erase; its free space is as good as any.
        let mut shown: Vec<Shown> = targets(found, i);
        for t in shown.iter_mut().filter(|t| t.room.is_none() && image.stored == [t.target.drive.as_str()]) {
            t.refuse(format!("{} is stored on it, and nowhere else", image.name));
        }
        let (usable, out): (Vec<&Shown>, Vec<&Shown>) = shown.iter().partition(|t| t.out.is_none());
        if usable.is_empty() {
            let why: Vec<String> =
                out.iter().map(|t| format!("{}: {}", model(t.drive), t.out.as_deref().unwrap_or(""))).collect();
            let note = if why.is_empty() {
                "None of the drives here is one the installer takes.".into()
            } else {
                why.join("\n")
            };
            s.tell("No drive to install to", &note);
            return None;
        }
        // The drives left out after the others, grey, each with why.
        let listed: Vec<&Shown> = usable.iter().chain(&out).copied().collect();
        let lines: Vec<Line> = listed
            .iter()
            .map(|t| Line { off: t.out.is_some(), ..line(model(t.drive), about(t), "disk").value(size(t.drive.size)) })
            .collect();
        let n = s.choose(&format!("Install {} on", image.name), &lines, 0)?;
        let t = listed[n];
        if let Some(why) = &t.out {
            s.tell(&format!("Not on {}", model(t.drive)), why);
            continue;
        }
        if t.damaged.is_some() && !repaired(s, i, t.drive) {
            continue;
        }
        let how = match (&t.only, &t.room, &t.by_hand) {
            (Some(_), ..) => Some(How::ByHand),
            (None, Some(r), hand) => free::how_much(s, r.bytes(t.drive.sector), hand.is_some()),
            (None, None, Some(_)) => hand::erase_or(s, t.drive),
            (None, None, None) => Some(How::Auto(None)),
        };
        let (mut drive, mut target, room) = (t.drive.clone(), t.target.clone(), t.room);
        let place = match (how, room) {
            (None, _) => continue,
            (Some(How::Auto(gib)), Some(r)) => Place::Free(r, gib),
            (Some(How::Auto(_)), None) => Place::Erased,
            (Some(How::ByHand), _) => {
                let Some(h) = hand::pick(s, i, found, look, net.is_some(), &image.name, &drive.name) else { continue };
                target.settings = h.by.settings.clone();
                drive = h.drive.clone();
                Place::Hand(Box::new(h))
            }
        };
        let Some(fs) = pick_filesystem(s, &i.filesystems()) else { continue };
        let esp = match &place {
            Place::Hand(h) => h.by.esp.as_deref(),
            _ => found.esp.as_deref(),
        };
        let Some(backend) = pick_backend(s, &i.backends(fs, &drive, esp)) else { continue };
        // On a drive that is not erased, a backend that keeps its boot files on an ESP puts them on psboot's.
        let esp = esp.filter(|_| !matches!(place, Place::Erased) && backend.uses_esp());
        let (head, what, yes) = confirmation(image, &drive, &target, &place, esp);
        if !s.agree(&head, &what, yes) {
            continue;
        }
        let text = settings_text(image, &target, fs, backend).and_then(|text| match &place {
            Place::Erased => Ok(text),
            Place::Free(_, gib) => free::settings(text, &free::label(&image.image, &found.drives), *gib, esp),
            Place::Hand(h) => free::settings(text + &h.parts()?, &h.label(&image.image, &found.drives), None, esp),
        });
        let text = match text {
            Ok(t) => t,
            Err(e) => {
                s.tell("Cannot install", &e);
                continue;
            }
        };
        return Some(run(s, i, &text, &format!("Installing {} on {}", image.name, model(&drive)), net));
    }
}

/// The last question before `image` is installed on `drive`: its head, what is lost, and the line that agrees to it.
fn confirmation(
    image: &Image,
    drive: &Drive,
    target: &Target,
    place: &Place,
    esp: Option<&str>,
) -> (String, String, Line) {
    let (name, on) = (&image.name, model(drive));
    let beside = esp.map_or(String::new(), |e| {
        format!(" Its boot entries and kernels go on psboot's ESP, {e}, beside psboot's files.")
    });
    match place {
        Place::Erased => {
            let what = if target.what.is_empty() { "drive" } else { target.what.as_str() };
            let gone = match contents(drive).as_str() {
                "blank" => "It is blank.".to_string(),
                c => format!("All of it goes: {c}."),
            };
            let erase = format!("Erase the {what} {on}, {}", size(drive.size));
            (format!("Erase {on}?"), format!("{gone} Then {name} is installed."), line(erase, "", "warning"))
        }
        Place::Free(r, gib) => {
            let new = size(gib.map_or(r.bytes(drive.sector), |g| g << 30));
            let what = format!(
                "A new partition of {new} on {on}, in the free space {}. {}Nothing on the drive is erased. Then {name} \
                 is installed.{beside}",
                free::place(drive, r),
                free::renumbered(drive, r.slot, true),
            );
            (format!("Install on {on}?"), what, line(format!("Install {name} in free space"), "", "disk"))
        }
        Place::Hand(h) => {
            let what = format!("{} Then {name} is installed.{beside}", h.what());
            (format!("Install on {on}?"), what, line(format!("Erase partition {}", h.root.n), "", "warning"))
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
        let lines: Vec<Line> =
            usable.iter().map(|p| line(part_title(p), part_about(found, p), "disk").value(size(p.size))).collect();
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

/// One of the file systems `choices`, the first by default; with one there is nothing to ask.
fn pick_filesystem(s: &mut dyn Screens, choices: &[&'static Filesystem]) -> Option<&'static Filesystem> {
    let what = |f: &Filesystem| match f.name {
        "ext4" => "Simple and widely used",
        "btrfs" => "Has snapshots and compression",
        "xfs" => "Good with large files; it cannot be made smaller",
        _ => "",
    };
    if choices.len() < 2 {
        return choices.first().copied();
    }
    let lines: Vec<Line> = choices
        .iter()
        .enumerate()
        .map(|(n, f)| line(f.name, what(f), "disk").value(if n == 0 { "Default" } else { "" }))
        .collect();
    let about = "How the drive keeps its files. It stays until the next install.";
    s.choose_about("File system", about, &lines, 0).map(|n| choices[n])
}

/// One of the backends `choices` has, the first that is offered by default; one that is not is grey, with why, and
/// picking it says so. With one, and none grey, there is nothing to ask.
fn pick_backend(s: &mut dyn Screens, choices: &[(Backend, Option<String>)]) -> Option<Backend> {
    let what = |b: Backend| match b {
        Backend::Ostree => "The usual one, for any bootc image",
        Backend::Composefs => "Newer; not every image works with it",
    };
    let first = choices.iter().position(|c| c.1.is_none())?;
    if choices.len() < 2 {
        return Some(choices[first].0);
    }
    let lines: Vec<Line> = choices
        .iter()
        .enumerate()
        .map(|(n, (b, why))| match why {
            None => line(b.name(), what(*b), "disk").value(if n == first { "Default" } else { "" }),
            Some(w) => Line { off: true, ..line(b.name(), w, "disk") },
        })
        .collect();
    let about = "How bootc keeps the system and its updates on the drive. It stays until the next install.";
    loop {
        let n = s.choose_about("bootc backend", about, &lines, first)?;
        match &choices[n] {
            (b, None) => return Some(*b),
            (b, Some(why)) => s.tell(&format!("No {} here", b.name()), why),
        }
    }
}

/// Runs the installer with `settings` and shows its log until it ends.
fn run(s: &mut dyn Screens, i: &dyn Installer, settings: &str, head: &str, net: Option<&str>) -> Outcome {
    log!("install: the installer's settings:\n{}", settings.trim_end());
    let child = match i.start(settings, net) {
        Ok(c) => c,
        Err(e) => {
            s.tell("The installer did not start", &e);
            return Outcome::Nothing;
        }
    };
    if !run_child(s, i, child, head, Doing::Install) {
        return Outcome::Failed;
    }
    let lines = [line("Back to the menu", "The new system is picked there", "back"), line("Restart", "", "power")];
    match s.choose("Installed", &lines, 0) {
        Some(1) => Outcome::Restart,
        _ => Outcome::Boot,
    }
}
