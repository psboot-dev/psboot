//! "Remove Linux…": a system psboot-install put in free space, deleted with its boot entries on psboot's ESP.
use super::free::renumbered;
use super::{Doing, Drive, Found, Installer, Line, Outcome, Screens, line, model, run_child, size};
use crate::log;
use crate::stores::{part_node, with_store};
use psboot_blk::drives::{Partition, Table};
use psboot_blk::free::MARK;
use psboot_core::bls;
use std::path::Path;

/// A partition "Remove Linux…" offers: its drive, it, the system on it, where its root or psboot's ESP says, and
/// the titles of its entries on psboot's ESP (composefs's).
pub(crate) struct Ours<'a> {
    pub drive: &'a Drive,
    pub part: &'a Partition,
    pub system: Option<String>,
    pub on_esp: Vec<String>,
}

/// What reads the partition's system, and its entries on psboot's ESP.
pub(crate) type Reads<'r> =
    (&'r dyn Fn(&Drive, &Partition) -> Option<String>, &'r dyn Fn(&Drive, &Partition) -> Vec<String>);

/// The partitions an installer made in free space ([`MARK`]).
pub(crate) fn ours<'a>(found: &'a Found, (system, on_esp): Reads) -> Vec<Ours<'a>> {
    let mut v = vec![];
    for d in found.drives.iter().filter(|d| d.table == Table::Gpt) {
        for p in d.parts.iter().filter(|p| p.name.starts_with(MARK)) {
            let on_esp = on_esp(d, p);
            let system = system(d, p).or_else(|| on_esp.first().cloned());
            v.push(Ours { drive: d, part: p, system, on_esp });
        }
    }
    v
}

/// The titles of the entries on psboot's ESP whose root= names the file system on `p` by its UUID.
pub(crate) fn on_esp(d: &Drive, p: &Partition) -> Vec<String> {
    let Some(esp) = super::update::esp() else { return vec![] };
    let Some(uuid) = psboot_blk::probe::probe(Path::new(&part_node(&d.name, p.n))).map(|f| f.uuid) else {
        return vec![];
    };
    let want = format!("root=UUID={uuid}");
    let names = |e: &bls::Entry| bls::options(e).iter().any(|o| o.eq_ignore_ascii_case(&want));
    let titles = with_store(&esp, |top| {
        bls::Root(top).entries().iter().filter(|(_, e)| names(e)).map(|(c, e)| bls::title(c, e)).collect()
    });
    titles.unwrap_or_default()
}

/// The system on partition `p` of `d`: the title of the first of its boot entries, read with the partition mounted
/// read-only; None where there is none.
pub(crate) fn system(d: &Drive, p: &Partition) -> Option<String> {
    let entries = with_store(&part_node(&d.name, p.n), |top| bls::Root(top).entries()).ok()?;
    entries.first().map(|(conf, e)| bls::title(conf, e)).filter(|t| !t.is_empty())
}

/// "fedora on Samsung SSD (nvme0n1)": its label, else its GPT name without the mark.
pub(crate) fn our_title(o: &Ours) -> String {
    let name = o.part.name.strip_prefix(MARK).unwrap_or(&o.part.name);
    format!("{} on {}", if o.part.label.is_empty() { name } else { &o.part.label }, model(o.drive))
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

/// "Remove Linux…": a partition an installer made in free space picked, deleted once agreed to twice.
pub(crate) fn remove_flow(
    s: &mut dyn Screens,
    i: &dyn Installer,
    look: &dyn Fn(bool) -> Found,
    system: &dyn Fn(&Drive, &Partition) -> Option<String>,
    on_esp: &dyn Fn(&Drive, &Partition) -> Vec<String>,
) -> Outcome {
    s.busy("Looking for systems");
    let found = look(false);
    let all = ours(&found, (system, on_esp));
    if all.is_empty() {
        s.tell("Nothing to remove", "No partition here was made by Install Linux… in free space.");
        return Outcome::Nothing;
    }
    loop {
        let lines: Vec<Line> = all.iter().map(|o| line(our_title(o), our_about(o), "disk")).collect();
        let Some(n) = s.choose("Remove", &lines, 0) else { return Outcome::Nothing };
        let o = &all[n];
        if !super::repaired(s, i, o.drive) {
            continue;
        }
        let (p, drive) = (o.part, model(o.drive));
        let then = renumbered(o.drive, p.n, false);
        let confirm = [
            line("Back", "", "advanced"),
            line(
                format!("Delete partition {} of {drive}", p.n),
                format!(
                    "{}. All on it is deleted.{} {then}Nothing else on the drive changes.",
                    our_about(o),
                    our_entries(o)
                ),
                "warning",
            ),
        ];
        if s.choose(&format!("Remove {}?", our_title(o)), &confirm, 0) != Some(1) {
            continue;
        }
        let again = [line("Back", "", "advanced"), line("Delete it", "This cannot be undone.", "warning")];
        if s.choose(&format!("Delete partition {} of {drive} for good?", p.n), &again, 0) != Some(1) {
            continue;
        }
        log!("remove: partition {} ({}) of {}", p.n, p.name, o.drive.name);
        let child = match i.remove(&o.drive.name, p.n, &p.name, found.esp.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                s.tell("The installer did not start", &e);
                return Outcome::Nothing;
            }
        };
        return match run_child(s, i, child, &format!("Removing {}", our_title(o)), Doing::Remove) {
            true => Outcome::Boot,
            false => Outcome::Failed,
        };
    }
}
