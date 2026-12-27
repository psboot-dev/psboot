//! An entry's editor: its lines as GRUB's editor shows them, booted as changed for this boot.
use super::{At, console};
use crate::boot::Edited;
use crate::{Opts, bls, disk, log, plugins, policy, title, typed, ui};
use psboot_rt::MNT;
use std::path::Path;

/// An entry as GRUB's editor shows one: `word` (linux, or uki) with `kernel` and the arguments it would boot
/// with (`now`), then one initrd line naming every initrd; paths as they are on the root on /mnt.
fn entry_lines(word: &str, kernel: Option<&String>, initrds: &[String], now: &str) -> Vec<String> {
    let path = |p: &String| match bls::mounted().resolve(p) {
        Some(f) => format!("/{}", f.strip_prefix(MNT).unwrap_or(&f).display()),
        None => format!("/{}", p.trim_start_matches('/')),
    };
    let mut lines: Vec<String> = kernel.map(|f| format!("{word} {} {now}", path(f))).into_iter().collect();
    if !initrds.is_empty() {
        lines.push(format!("initrd {}", initrds.iter().map(path).collect::<Vec<_>>().join(" ")));
    }
    lines
}

/// Entry `a` as changed in its editor, for this boot; None to go back to the menu.
pub(super) fn edit(o: &Opts, args: &[String], a: &At) -> Option<Edited> {
    let allowed = policy();
    if !allowed.edit {
        log!("{}", if allowed.locked { typed::REFUSED } else { "loader.conf: editor no" });
        return None;
    }
    let dev = &a.dev;
    let (title, mut lines) = to_edit(o, args, a)?;
    log!("editing {title}");
    let console = console();
    let mut note = "For this boot only".to_string();
    let edited = loop {
        let complete = |before: &str| typed::complete(before, Path::new(MNT));
        match ui::edit_entry(self::title(), &title, &note, &lines, console.is_some(), &complete) {
            ui::Edited::Boot(l) => {
                lines = l;
                let fetched = plugins().iter().try_for_each(|p| p.fetch(dev, &typed::named(&lines)));
                match fetched.and_then(|()| typed::lines(Some(dev.into()), &lines, !allowed.typed_boot)) {
                    Ok(edited) => break Some(edited),
                    Err(e) => note = e,
                }
            }
            // The command line has /mnt for its own root.
            ui::Edited::Shell(l) => {
                lines = l;
                if !shell_on(dev, console) {
                    return None;
                }
            }
            ui::Edited::Back => break None,
        }
    };
    disk::umount(psboot_rt::MNT_C);
    if edited.is_some() {
        log!("{title} as edited: {}", lines.join("; "));
    }
    edited
}

/// Entry `a`'s title and its lines in the editor, its root on /mnt; None, and a note, when it is not there.
fn to_edit(o: &Opts, args: &[String], a: &At) -> Option<(String, Vec<String>)> {
    let (list, at) = match crate::entry_on(&a.dev, &a.name, &a.id) {
        Ok(found) => found,
        Err(e) => {
            log!("{e}");
            ui::tell(title(), &format!("Cannot edit {}", a.title), &e);
            return None;
        }
    };
    let (c, e) = &list[at];
    let word = if e.linux.is_empty() { "uki" } else { "linux" };
    let now = crate::arguments(o, args, &a.dev, bls::options(e)).0.join(" ");
    let files = bls::entry_files(e);
    Some((bls::title(c, e), entry_lines(word, files.first(), &e.initrd, &now)))
}

/// The editor's shell, with the root on `dev` off /mnt until it ends; false when the root cannot go back.
fn shell_on(dev: &Path, console: Option<fn()>) -> bool {
    disk::umount(psboot_rt::MNT_C);
    if let Some(open) = console {
        open();
    }
    if let Err(e) = crate::mount(dev) {
        log!("cannot mount {}: {e}", dev.display());
        return false;
    }
    true
}
