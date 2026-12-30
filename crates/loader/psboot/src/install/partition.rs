//! "Partition": a drive's partitions changed with the installer's partitioning tool, or a system it put in free
//! space removed.
use super::flow::repaired;
use super::hand::{NO_TOOL, change_row, change_them};
use super::model::{contents, model, size};
use super::remove::{Reads, ours, remove, row};
use super::{Found, Installer, Line, Outcome, Screens, line};

/// The drives, then what can be done with the one picked, until Esc or a system was removed; `look` reads the drives,
/// and `net`: there is a network, for the tool.
pub(crate) fn partition_flow(
    s: &mut dyn Screens,
    i: &dyn Installer,
    look: &dyn Fn() -> Found,
    net: bool,
    reads: Reads,
) -> Outcome {
    s.busy("Looking at the drives");
    let mut found = look();
    let read = |found: &Found| if i.removes() { ours(found, reads) } else { vec![] };
    let mut systems = read(&found);
    let ended = |found: &Found| if found.changed { Outcome::Failed } else { Outcome::Nothing };
    // The drive whose screen is up.
    let mut on: Option<String> = None;
    loop {
        let hand = |d| i.by_hand(d, found.esp.as_deref());
        let has = |d: &str| systems.iter().any(|o| o.drive.name == d);
        let drives: Vec<_> =
            found.drives.iter().map(|d| (d, hand(d))).filter(|(d, h)| h.is_some() || has(&d.name)).collect();
        if drives.is_empty() {
            s.tell("No drive to partition", "None of the drives here is one the installer divides.");
            return ended(&found);
        }
        let n = match drives.iter().position(|(d, _)| on.as_ref() == Some(&d.name)) {
            Some(n) => n,
            None => {
                let row = |d| line(model(d), contents(d), "disk").value(size(d.size));
                let lines: Vec<Line> = drives.iter().map(|(d, _)| row(d)).collect();
                let Some(n) = s.choose("Partition", &lines, 0) else { return ended(&found) };
                n
            }
        };
        let (drive, hand) = &drives[n];
        on = Some(drive.name.clone());
        let change = hand.as_ref().map(|h| (h, change_row(net)));
        let here: Vec<_> = systems.iter().filter(|o| o.drive.name == drive.name).collect();
        let lines: Vec<Line> = change.iter().map(|c| c.1.clone()).chain(here.iter().map(|o| row(o))).collect();
        let Some(n) = s.choose(&model(drive), &lines, 0) else {
            on = None;
            continue;
        };
        let changes = change.as_ref().filter(|_| n == 0);
        if changes.is_some() && !net {
            s.tell("The partitions cannot be changed here", NO_TOOL);
            continue;
        }
        if !repaired(s, i, drive) {
            continue;
        }
        if let Some((h, _)) = changes {
            if change_them(s, i, drive, h.erases.as_deref()) {
                s.busy("Looking at the drives");
                found = Found { changed: true, ..look() };
                systems = read(&found);
            }
        } else if let Some(o) = here.get(n - usize::from(change.is_some()))
            && let Some(o) = remove(s, i, o, found.esp.as_deref())
        {
            return o;
        }
    }
}
