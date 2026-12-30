//! A system psboot-install put in free space, deleted with its boot entries on psboot's ESP.
use super::free::renumbered;
use super::{Doing, Drive, Found, Installer, Line, Outcome, Screens, line, model, run_child, size};
use crate::stores::{part_node, with_store};
use crate::{bls, log};
use psboot_blk::drives::{Partition, Table};
use psboot_blk::free::MARK;
use std::path::Path;

/// A partition that can be removed: its drive, it, the system on it, where its root or psboot's ESP says, and
/// the titles of its entries on psboot's ESP (composefs's).
pub(crate) struct Ours {
    pub drive: Drive,
    pub part: Partition,
    pub system: Option<String>,
    pub on_esp: Vec<String>,
}

/// What reads a partition's system, and the entries of each of several on psboot's ESP.
pub(crate) type Reads<'r> =
    (&'r dyn Fn(&Drive, &Partition) -> Option<String>, &'r dyn Fn(&[(&Drive, &Partition)]) -> Vec<Vec<String>>);

/// The partitions an installer made in free space ([`MARK`]).
pub(crate) fn ours(found: &Found, (system, on_esp): Reads) -> Vec<Ours> {
    let gpt = found.drives.iter().filter(|d| d.table == Table::Gpt);
    let parts: Vec<(&Drive, &Partition)> =
        gpt.flat_map(|d| d.parts.iter().filter(|p| p.name.starts_with(MARK)).map(move |p| (d, p))).collect();
    if parts.is_empty() {
        return vec![];
    }
    let ours = |((d, p), on_esp): (&(&Drive, &Partition), Vec<String>)| {
        let system = system(d, p).or_else(|| on_esp.first().cloned());
        Ours { drive: (*d).clone(), part: (*p).clone(), system, on_esp }
    };
    parts.iter().zip(on_esp(&parts)).map(ours).collect()
}

/// For each of `parts`, the titles of the entries on psboot's ESP whose root= names its file system by its UUID.
pub(crate) fn on_esp(parts: &[(&Drive, &Partition)]) -> Vec<Vec<String>> {
    let read = |esp: String| with_store(&esp, |top| bls::Mounted(top).entries()).ok();
    let entries = super::found::esp().and_then(read).unwrap_or_default();
    let titles = |(d, p): &(&Drive, &Partition)| {
        let Some(f) = psboot_blk::probe::probe(Path::new(&part_node(&d.name, p.n))) else { return vec![] };
        let want = format!("root=UUID={}", f.uuid);
        let names = |e: &bls::Entry| bls::options(e).iter().any(|o| o.eq_ignore_ascii_case(&want));
        entries.iter().filter(|(_, e)| names(e)).map(|(c, e)| bls::title(c, e)).collect()
    };
    parts.iter().map(titles).collect()
}

/// The system on partition `p` of `d`: the title of the first of its boot entries, read with the partition mounted
/// read-only; None where there is none.
pub(crate) fn system(d: &Drive, p: &Partition) -> Option<String> {
    let entries = with_store(&part_node(&d.name, p.n), |top| bls::Mounted(top).entries()).ok()?;
    entries.first().map(|(conf, e)| bls::title(conf, e)).filter(|t| !t.is_empty())
}

/// Its label, else its GPT name without the mark.
fn our_name(o: &Ours) -> &str {
    match o.part.label.as_str() {
        "" => o.part.name.strip_prefix(MARK).unwrap_or(&o.part.name),
        l => l,
    }
}

/// "fedora on Samsung SSD (nvme0n1)".
pub(crate) fn our_title(o: &Ours) -> String {
    format!("{} on {}", our_name(o), model(&o.drive))
}

/// " Its 2 boot entries on psboot's ESP go too, with the kernels only they name."; empty without.
fn our_entries(o: &Ours) -> String {
    match o.on_esp.len() {
        0 => String::new(),
        1 => " Its boot entry on psboot's ESP goes too, with the kernel only it names.".into(),
        n => format!(" Its {n} boot entries on psboot's ESP go too, with the kernels only they name."),
    }
}

/// "Partition 5 of nvme0n1, 64 GB, Fedora Linux 42".
fn our_about(o: &Ours) -> String {
    let system = o.system.as_ref().map_or(String::new(), |s| format!(", {s}"));
    format!("Partition {} of {}, {}{system}", o.part.n, o.drive.name, size(o.part.size))
}

/// The line that removes `o`.
pub(crate) fn row(o: &Ours) -> Line {
    line(format!("Remove {}", our_name(o)), our_about(o), "remove")
}

/// `o` deleted once agreed to twice; None: left.
pub(crate) fn remove(s: &mut dyn Screens, i: &dyn Installer, o: &Ours, esp: Option<&str>) -> Option<Outcome> {
    let (p, drive) = (&o.part, model(&o.drive));
    let then = renumbered(&o.drive, p.n, false);
    let what =
        format!("{}. All on it is erased.{} {then}Nothing else on the drive changes.", our_about(o), our_entries(o));
    let delete = line(format!("Delete partition {} of {drive}", p.n), "", "warning");
    if !s.agree(&format!("Remove {}?", our_title(o)), &what, delete) {
        return None;
    }
    let head = format!("Delete partition {} of {drive} for good?", p.n);
    if !s.agree(&head, "This cannot be undone.", line("Delete it", "", "warning")) {
        return None;
    }
    log!("remove: partition {} ({}) of {}", p.n, p.name, o.drive.name);
    let child = match i.remove(&o.drive.name, p.n, &p.name, esp) {
        Ok(c) => c,
        Err(e) => {
            s.tell("The installer did not start", &e);
            return None;
        }
    };
    Some(match run_child(s, i, child, &format!("Removing {}", our_title(o)), Doing::Remove) {
        true => Outcome::Boot,
        false => Outcome::Failed,
    })
}
