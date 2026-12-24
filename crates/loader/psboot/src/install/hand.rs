//! A drive divided by a person: the partition the system goes on, the one that is /home if they want one, and
//! before that the installer's partitioning tool, which is downloaded only when it is asked for.
use super::api::{ByHand, Installer};
use super::child::{Doing, on_screen, run_child};
use super::flow::again;
use super::free::{self, How, MIN};
use super::model::{Found, model, size};
use super::screens::{Line, Screens, line};
use crate::log;
use crate::stores::part_node;
use psboot_blk::drives::{Drive, Partition};
use psboot_images::catalog::List;
use psboot_images::settings::{self, Filesystem};

/// The line that divides a drive by hand, under those the installer divides it by.
pub(crate) fn item() -> Line {
    line("Partition by hand", "Pick the partitions for the system and /home, or change them first", "edit")
}

/// Whether a drive the installer erases is erased, or divided by hand; None: Esc.
pub(crate) fn erase_or(s: &mut dyn Screens, drive: &Drive) -> Option<How> {
    let all = line("The whole drive", "All on it is erased", "disk").value(size(drive.size));
    match s.choose(&format!("Install to {}", model(drive)), &[all, item()], 0)? {
        0 => Some(How::Auto(None)),
        _ => Some(How::ByHand),
    }
}

/// The partitions picked on a drive.
pub(crate) struct Hand {
    /// Its partitions, those the installer has of it as the installer has them.
    pub drive: Drive,
    pub by: ByHand,
    pub root: Partition,
    pub home: Option<Partition>,
}

impl Hand {
    /// What the install does, before it is agreed to.
    pub fn what(&self) -> String {
        let home = self.home.as_ref().map_or(String::new(), |h| {
            format!("{}, {}, is mounted on /home and keeps what is on it. ", capital(&title(h)), size(h.size))
        });
        format!(
            "All on {} of {}, {}, is erased. {home}Nothing else on the drive changes.",
            title(&self.root),
            model(&self.drive),
            size(self.root.size)
        )
    }

    /// The root's label, which nothing on `drives` has but the partition that is erased.
    pub fn label(&self, image: &str, drives: &[Drive]) -> String {
        let mut this = self.drive.clone();
        this.parts.retain(|p| p.n != self.root.n);
        let others = drives.iter().filter(|d| d.name != this.name).cloned();
        let all: Vec<Drive> = others.chain([this.clone()]).collect();
        let taken = all.iter().flat_map(|d| &d.parts).any(|p| p.label == self.by.label);
        match self.by.label {
            own if !own.is_empty() && !taken => own.into(),
            _ => free::label(image, &all),
        }
    }

    /// The settings' lines that name the partitions.
    pub fn parts(&self) -> Result<String, String> {
        let home = self.home.as_ref().map(|h| (settings::HOME_PART, h));
        let line = |(k, p): (&str, &Partition)| settings::check(k, &p.uuid).map(|()| format!("{k}={}\n", p.uuid));
        [(settings::ROOT_PART, &self.root)].into_iter().chain(home).map(line).collect()
    }
}

/// "partition 5 (psboot:fedora)".
fn title(p: &Partition) -> String {
    match [&p.label, &p.name].into_iter().find(|s| !s.is_empty()) {
        Some(name) => format!("partition {} ({name})", p.n),
        None => format!("partition {}", p.n),
    }
}

fn capital(title: &str) -> String {
    title.replacen('p', "P", 1)
}

/// `p` in a list: `note` said of it, or grey with why it cannot be picked.
fn row(p: &Partition, note: &str, out: Option<String>) -> Line {
    let name = capital(&title(p));
    let fs = if p.fs.is_empty() { "No file system psboot knows" } else { &p.fs };
    let sub = match &out {
        Some(why) => format!("{fs}. Not this one: {why}"),
        None => format!("{fs}. {note}"),
    };
    Line { off: out.is_some(), ..line(name, sub, "disk").value(size(p.size)) }
}

/// The catalog's partitioning tool, or why there is none.
pub(crate) fn tool<'a>(list: Option<&'a List>, found: &Found) -> Result<&'a str, &'static str> {
    match (list, &found.catalog) {
        (Some(l), _) => l.partitioner().ok_or("the catalog has no partitioning tool"),
        (None, None) => Err("the tool for it is downloaded, and there is no network"),
        (None, Some(_)) => Err("the tool for it is downloaded, and the catalog that names it did not come"),
    }
}

/// The line that runs it.
pub(crate) fn change_row(tool: Result<&str, &str>) -> Line {
    match tool {
        Ok(_) => line(
            "Change the partitions",
            "In a partitioning tool, downloaded for this. It has the drive's free space and Linux partitions, and no \
             other. Quit in its menu ends it",
            "edit",
        ),
        Err(why) => Line { off: true, ..line("Change the partitions", why, "edit") },
    }
}

/// The partitions for the image `name` on `drive` (the kernel's name), changed first with the catalog's
/// partitioning tool when asked to, the drives then read again; None: back.
pub(crate) fn pick(
    s: &mut dyn Screens,
    i: &dyn Installer,
    found: &mut Found,
    look: &dyn Fn(bool) -> Found,
    list: Option<&List>,
    name: &str,
    drive: &str,
) -> Option<Hand> {
    let tool = tool(list, found);
    loop {
        let d = found.drives.iter().find(|d| d.name == drive)?.clone();
        let hand = i.by_hand(&d, found.esp.as_deref())?;
        let out: Vec<Option<String>> = hand.parts.iter().map(|p| no_root(found, &d, p)).collect();
        let rows = hand.parts.iter().zip(&out).map(|(p, o)| row(p, "All on it is erased", o.clone()));
        let lines: Vec<Line> = rows.chain([change_row(tool)]).collect();
        let first = out.iter().position(Option::is_none).unwrap_or(out.len());
        let n = s.choose(&format!("Partition for {name}"), &lines, first)?;
        let Some(root) = hand.parts.get(n) else {
            match tool {
                Ok(t) => {
                    if change_them(s, i, t, &d, hand.erases.as_deref()) {
                        s.busy("Looking at the drives");
                        *found = Found { changed: true, ..again(look, std::mem::take(found)) };
                    }
                }
                Err(why) => s.tell("The partitions cannot be changed here", why),
            }
            continue;
        };
        if let Some(why) = &out[n] {
            s.tell(&format!("Not on {}", title(root)), why);
            continue;
        }
        if let Some(home) = pick_home(s, found, &d, &hand.parts, root) {
            let (root, mut drive) = (root.clone(), d);
            drive.parts.retain(|p| hand.parts.iter().all(|h| h.n != p.n));
            drive.parts.extend(hand.parts.iter().cloned());
            return Some(Hand { by: hand, root, home, drive });
        }
    }
}

/// Why no system goes on `p` of `d`.
fn no_root(found: &Found, d: &Drive, p: &Partition) -> Option<String> {
    match in_use(found, d, p) {
        None if p.shared => Some("its file system is on other partitions too, and would be lost".into()),
        None if p.size < MIN => Some(format!("a system takes {} at least", size(MIN))),
        why => why.map(String::from),
    }
}

fn in_use(found: &Found, d: &Drive, p: &Partition) -> Option<&'static str> {
    let dev = part_node(&d.name, p.n);
    if found.home.contains(&dev) {
        return Some("psboot was started from it");
    }
    found.layouts.iter().any(|l| l.dev == dev).then_some("it has an image store")
}

/// The partition for /home of `parts`, none for one in the root; None: back. Without another partition there is
/// nothing to ask.
fn pick_home(
    s: &mut dyn Screens,
    found: &Found,
    d: &Drive,
    parts: &[Partition],
    root: &Partition,
) -> Option<Option<Partition>> {
    let others: Vec<&Partition> = parts.iter().filter(|p| p.n != root.n).collect();
    if others.is_empty() {
        return Some(None);
    }
    let out = |p: &Partition| match Filesystem::named(&p.fs) {
        Ok(_) if !p.fs.is_empty() => in_use(found, d, p),
        _ => Some("/home takes ext4, btrfs or xfs"),
    };
    let rows = others.iter().map(|p| row(p, "It keeps what is on it", out(p).map(String::from)));
    let lines: Vec<Line> =
        [line("In the system's partition", "", "disk").value("Default")].into_iter().chain(rows).collect();
    loop {
        let p = match s.choose("/home", &lines, 0)? {
            0 => return Some(None),
            n => others[n - 1],
        };
        match out(p) {
            None => return Some(Some(p.clone())),
            Some(why) => s.tell(&format!("No /home on {}", title(p)), why),
        }
    }
}

/// The partitioning tool `reference` downloaded and run on `d`: whether it ran, and the drives are to be read again.
pub(crate) fn change_them(
    s: &mut dyn Screens,
    i: &dyn Installer,
    reference: &str,
    d: &Drive,
    erases: Option<&str>,
) -> bool {
    if let Some(what) = erases {
        let agree = line(format!("Erase {}", model(d)), what, "warning");
        if s.choose(&format!("Erase {}?", model(d)), &[line("Back", "", "back"), agree], 0) != Some(1) {
            return false;
        }
    }
    let child = match i.partitioner(reference) {
        Ok(child) => match run_child(s, i, child, "Getting the partitioning tool", Doing::Store) {
            true => i.partition(&d.name, erases.is_some()),
            false => return false,
        },
        Err(e) => Err(e),
    };
    log!("install: the partitions of {} by hand", d.name);
    match child {
        Ok(child) => on_screen(s, child, Doing::Partition),
        Err(e) => {
            s.tell("The partitioning tool did not start", &e);
            return false;
        }
    };
    true
}
