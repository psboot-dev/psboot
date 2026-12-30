//! An entry's editor: its lines as GRUB's editor shows them, booted as changed for this boot.
use super::{At, console};
use crate::boot::Edited;
use crate::{Opts, bls, disk, log, plugins, policy, title, typed, ui};
use psboot_formats::loader::THIS_BOOT;
use psboot_rt::MNT;
use std::path::Path;

/// A file of an entry as its editor names it: its path on the root on /mnt.
fn path(p: &str) -> String {
    match bls::mounted().resolve(p) {
        Some(f) => format!("/{}", f.strip_prefix(MNT).unwrap_or(&f).display()),
        None => format!("/{}", p.trim_start_matches('/')),
    }
}

/// An entry as GRUB's editor shows one: `word` (linux, or uki) with `kernel` and the arguments it would boot with
/// (`now`), then one initrd line naming every initrd; the files by their [`path`].
fn entry_lines(word: &str, kernel: Option<&str>, initrds: &[String], now: &str) -> Vec<String> {
    let mut lines: Vec<String> = kernel.map(|f| format!("{word} {f} {now}")).into_iter().collect();
    if !initrds.is_empty() {
        lines.push(format!("initrd {}", initrds.join(" ")));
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
    let (title, had, mut lines) = to_edit(o, args, a)?;
    log!("editing {title}");
    let console = console();
    let mut note = THIS_BOOT.to_string();
    let edited = loop {
        let complete = |before: &str| typed::complete(before, Path::new(MNT));
        match ui::edit_entry(self::title(), &title, &note, &lines, console.is_some(), &complete) {
            ui::Edited::Boot(l) => {
                lines = l;
                let fetched = plugins().iter().try_for_each(|p| p.fetch(dev, &typed::named(&lines, &had)));
                match fetched.and_then(|()| typed::lines(Some(dev.into()), &lines, &had, !allowed.typed_boot)) {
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

/// Entry `a`'s title, its files as its lines name them, and its lines in the editor, its root on /mnt; None, and a note,
/// when it is not there.
fn to_edit(o: &Opts, args: &[String], a: &At) -> Option<(String, Vec<String>, Vec<String>)> {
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
    let kernel = bls::entry_files(e).first().map(|f| path(f));
    let initrds: Vec<String> = e.initrd.iter().map(|p| path(p)).collect();
    let lines = entry_lines(word, kernel.as_deref(), &initrds, &now);
    Some((bls::title(c, e), kernel.into_iter().chain(initrds).collect(), lines))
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
