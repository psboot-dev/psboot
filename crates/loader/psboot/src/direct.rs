//! An entry picked in a menu that psboot-stub would else have shown itself, or none, and started the OS from: a person
//! asked for it this once, or something is attached now that leaves it to psboot's Linux. Where the TPM opens a disk, the
//! PCRs would have other values by kexec than it is sealed to, and only a reset clears them. So the machine restarts, and
//! psboot-stub starts the entry, as LoaderEntryOneShot.
//!
//! What psboot-stub then leaves to psboot's Linux after all is kexec'd: LoaderEntryOneShot was there, so there is no
//! second restart.
use crate::{Opts, Power, Root, Want, bli, bls, log, measure, menu, plugins, power, program, title, ui};
use psboot_blk::gpt::TYPES;
use psboot_blk::probe::probe;
use psboot_blk::root::{Disks, Sysfs};
use psboot_core::home;
use psboot_formats::bls::{ENTRY_DIRS, Entry, UKI_DIRS, next, plain};
use psboot_formats::loader::{MENU_ASKED, MENU_GIVEN, MENU_LEFT};
use psboot_rt::{MNT, efivar};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

/// How long the screen says why, before the restart.
const SHOWN: Duration = Duration::from_secs(3);

/// Restarts the machine for psboot-stub to start the entry chosen, on its root on /mnt, where that is due; returns where
/// it is not, or when it failed.
pub(crate) fn restart(o: &Opts, roots: &[Root], c: &menu::Chosen) {
    const VAR: &str = "LoaderEntryOneShot";
    let as_it_is = c.edited.is_none() && !c.varied;
    // Still there where psboot could not remove it.
    let once = o.once || efivar::text(VAR).is_some();
    let (file, e) = &c.list[c.at];
    let id = bls::loader_id(file, e);
    // psboot-stub may come to another partition's entry of that name first.
    let elsewhere = |r: &Root| r.dev != c.dev && menu::entry_at(&r.entries, &by_id(&id)).is_some();
    if !as_it_is
        || !due(bli::not_direct().as_deref(), once)
        || !program::startable()
        || !startable(&c.list, c.at, Path::new(MNT))
        || !read(&c.dev)
        || roots.iter().any(elsewhere)
        || !countable(file, bli::always(), || probe(&c.dev).is_some_and(|f| f.kind == "vfat"))
        || !measure::has_tpm()
        || !opened_by_tpm()
        || plugins().iter().any(|p| p.other_kernel(&c.dev, file, e))
    {
        return;
    }
    let forget = || {
        if let Err(e) = efivar::unset(&efivar::path(&efivar::loader(VAR))) {
            log!("cannot remove {VAR}: {e}");
        }
    };
    let may_ask = "a disk that the TPM opens may ask for its passphrase";
    if let Err(e) = efivar::set_loader(VAR, &efivar::utf16([id.as_str()])) {
        return log!("cannot set {VAR}: {e}; {may_ask}");
    }
    if let Err(e) = program::again() {
        log!("cannot have the firmware start psboot next: {e}; {may_ask}");
        return forget();
    }
    bli::save_last(&id);
    let note = "The TPM unlocks the disk only when psboot's Linux did not start.";
    let _shown = ui::busy(title(), &format!("Restarting to boot {}", bls::title(file, e)), note);
    sleep(SHOWN);
    log!("{}", power(Power::Restart));
    forget();
    if let Err(e) = program::not_again() {
        log!("cannot remove BootNext: {e}");
    }
}

/// `why` psboot's Linux runs, and whether an entry was asked for `once`: after a restart of [`restart`]'s too.
fn due(why: Option<&str>, once: bool) -> bool {
    why.is_some_and(|w| [MENU_ASKED, MENU_GIVEN, MENU_LEFT].iter().any(|m| w.starts_with(m))) && !once
}

fn by_id(id: &str) -> Want {
    Want { name: id.into(), good: false, once: true }
}

/// Whether psboot-stub can start entry `at` of `list`, on the partition on `root`, and by its name starts no other. What
/// it finds only as it loads the entry (a signature, a UKI without the lockdown) is not looked at.
fn startable(list: &[(PathBuf, Entry)], at: usize, root: &Path) -> bool {
    let (file, e) = &list[at];
    let dir = file.parent().and_then(|d| d.strip_prefix(root).ok()).unwrap_or(Path::new("")).to_string_lossy();
    let own = ENTRY_DIRS.iter().chain(&UKI_DIRS).any(|d| dir.eq_ignore_ascii_case(d));
    let want = by_id(&bls::loader_id(file, e));
    let named = |(p, e): &(PathBuf, Entry)| want.is("", &bls::loader_id(p, e), false);
    own && e.id.is_none() && !e.missing && plain(e).is_ok() && list.iter().position(named) == Some(at)
}

/// Whether psboot-stub can count the boot of the entry in `file`, if its name has a counter: it renames the file, which the
/// firmware does on FAT alone, and leaves an entry counted for psboot.count=`always` to psboot's Linux.
fn countable(file: &Path, always: bool, fat: impl Fn() -> bool) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    next(&name).is_none() || !always && fat()
}

/// Whether psboot-stub looks at the partition `dev` for entries: one of psboot's disk, by its type.
fn read(dev: &Path) -> bool {
    let Some(own) = home::device() else { return false };
    let beside = |(disk, sector): (PathBuf, u64)| {
        let parts = Sysfs.partitions_of(&disk, sector);
        parts.iter().any(|p| p.dev == own) && parts.iter().any(|p| p.dev == dev && TYPES.contains(&&p.entry.kind[..]))
    };
    Sysfs.disks().into_iter().any(beside)
}

/// Whether the TPM opens a disk only with the PCRs of a boot without the menu.
fn opened_by_tpm() -> bool {
    #[cfg(feature = "luks")]
    return psboot_dm::luks::by_tpm(&|pcr| matches!(pcr, 4 | 9 | 12) || pcr == 7 && efivar::secure_boot());
    #[cfg(not(feature = "luks"))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_where_the_stub_else_starts_it_and_not_twice() {
        assert!([MENU_ASKED, MENU_GIVEN, MENU_LEFT].iter().all(|w| due(Some(w), false)));
        assert!(due(Some(&format!("{MENU_GIVEN}: a menu for a game pad")), false));
        // Come back from the restart, or `systemctl reboot --boot-loader-entry=`.
        assert!(!due(Some(MENU_ASKED), true));
        // psboot.direct=0: no reason; a menu that is always psboot's Linux's, U-Boot, a start that failed: their own.
        assert!(!due(None, false) && !due(Some("the menu always shows: the firmware has no screen"), false));
        assert!(!due(Some("a.conf did not start (0x1)"), false));
    }

    #[test]
    fn a_boot_the_stub_can_count() {
        let of = |name: &str, always, fat| countable(&Path::new("/mnt/loader/entries").join(name), always, || fat);
        assert!(of("a.conf", true, false), "nothing to count");
        assert!(of("a+3.conf", false, true) && of("a+2-1.efi", false, true));
        assert!(!of("a+3.conf", false, false) && !of("a+3.conf", true, true));
    }

    #[test]
    fn entries_the_stub_can_start() {
        let d = std::env::temp_dir().join(format!("psboot-direct-{}", std::process::id()));
        let list = |files: &[(&str, &str)]| -> Vec<(PathBuf, Entry)> {
            let entry = |(name, text): &(&str, &str)| {
                let file = d.join(name);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, text).unwrap();
                let mut e = psboot_formats::bls::parse(text).unwrap().unwrap();
                psboot_formats::bls::grub_vars(&mut e, &[], &mut 0).unwrap();
                (file, e)
            };
            files.iter().map(entry).collect()
        };
        let one = |name: &str, text: &str| startable(&list(&[(name, text)]), 0, &d);
        assert!(one("loader/entries/a.conf", "linux /k\ninitrd /i\noptions root=UUID=1"));
        assert!(one("loader/entries/a+2-1.conf", "efi /EFI/os/a.efi"));
        assert!(one("loader/entries/a.conf", "linux /k\noptions x $tuned_params"));
        assert!(!one("loader/entries/a.conf", "efi-next-boot /EFI/os/a.efi"));
        assert!(one("boot/loader/entries/a.conf", "linux /k") && !one("etc/a.conf", "linux /k"));
        let uki = |name: &str, change: &dyn Fn(&mut Entry)| {
            let mut e = Entry { efi: Some(format!("/{name}")), ..Default::default() };
            change(&mut e);
            startable(&[(d.join(name), e)], 0, &d)
        };
        assert!(uki("EFI/Linux/a.efi", &|_| {}));
        assert!(!uki("EFI/Linux/a.efi", &|e| e.missing = true));
        assert!(!uki("boot/vmlinuz", &|e| e.id = Some("auto-linux-vmlinuz".into())), "found without an entry file");
        // By one name the stub takes the first.
        let two = list(&[("loader/entries/a+1.conf", "linux /k"), ("loader/entries/a.conf", "linux /k")]);
        assert_eq!([0, 1].map(|at| startable(&two, at, &d)), [true, false]);
        fs::remove_dir_all(&d).unwrap();
    }
}
