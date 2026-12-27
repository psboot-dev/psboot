//! An entry picked in a menu that a person asked for this once, on a machine whose psboot-stub else starts the OS
//! itself, where the TPM opens a disk: by kexec the PCRs would have other values than it is sealed to, and only a reset
//! clears them. So the machine restarts, and psboot-stub starts the entry, as LoaderEntryOneShot.
//!
//! What psboot-stub then leaves to psboot's Linux after all is kexec'd: LoaderEntryOneShot was there, so there is no
//! second restart.
use crate::{Opts, Power, Want, bli, bls, log, measure, menu, power, title, ui};
use psboot_blk::gpt::XBOOTLDR;
use psboot_blk::root::{Disks, Sysfs};
use psboot_core::home;
use psboot_formats::bls::{Entry, has_grub_vars, parse, plain};
use psboot_formats::loader::MENU_ASKED;
use psboot_rt::{MNT, efivar};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

/// A signed psboot.efi's word, which psboot-stub gives the OS too.
pub(crate) const LOCKDOWN: &str = "lockdown=integrity";

/// How long the screen says why, before the restart.
const SHOWN: Duration = Duration::from_secs(3);

/// Restarts the machine for psboot-stub to start the entry chosen, on its root on /mnt, where that is due; returns where
/// it is not, or when it failed.
pub(crate) fn restart(o: &Opts, c: &menu::Chosen) {
    const VAR: &str = "LoaderEntryOneShot";
    let as_it_is = c.edited.is_none() && !c.varied;
    // Still there where psboot could not remove it.
    let once = o.once || efivar::text(VAR).is_some();
    let (file, e) = &c.list[c.at];
    if !as_it_is
        || !due(bli::not_direct().as_deref(), once)
        || !crate::program::startable()
        || !startable(&c.list, c.at, Path::new(MNT))
        || !read(&c.dev)
        || !measure::has_tpm()
        || !opened_by_tpm()
    {
        return;
    }
    let id = bls::loader_id(file, e);
    if let Err(e) = efivar::set_loader(VAR, &efivar::utf16([id.as_str()])) {
        return log!("cannot set {VAR}: {e}; a disk that the TPM opens may ask for its passphrase");
    }
    bli::save_last(&id);
    let why = "the TPM opens a disk only as without the menu";
    let _shown = ui::busy(title(), &format!("Restarting to boot {}: {why}", bls::title(file, e)), "");
    sleep(SHOWN);
    log!("{}", power(Power::Restart));
    if let Err(e) = efivar::unset(&efivar::path(&efivar::loader(VAR))) {
        log!("cannot remove {VAR}: {e}");
    }
}

/// `why` psboot's Linux runs, and whether an entry was asked for `once`: after a restart of [`restart`]'s too.
fn due(why: Option<&str>, once: bool) -> bool {
    why == Some(MENU_ASKED) && !once
}

/// Whether psboot-stub can start entry `at` of `list`, on the partition on `root`, and by its name starts no other. What
/// it finds only as it loads the entry (a signature, a UKI without the lockdown) is not looked at.
fn startable(list: &[(PathBuf, Entry)], at: usize, root: &Path) -> bool {
    let (file, e) = &list[at];
    let dir = file.parent().and_then(|d| d.strip_prefix(root).ok()).unwrap_or(Path::new("")).to_string_lossy();
    let type1 = dir.eq_ignore_ascii_case("loader/entries");
    let own = type1 || dir.eq_ignore_ascii_case("EFI/Linux");
    // In the list GRUB's variables are filled in.
    let filled_in = || {
        let text = psboot_rt::read_text(file, 64 << 10).unwrap_or_default();
        !matches!(parse(&text), Ok(Some(e)) if !has_grub_vars(&e))
    };
    let want = Want { name: bls::loader_id(file, e), good: false, once: true };
    let named = |(p, e): &(PathBuf, Entry)| want.is("", &bls::loader_id(p, e), false);
    own && e.id.is_none()
        && !e.missing
        && plain(e).is_ok()
        && list.iter().position(named) == Some(at)
        && !(type1 && filled_in())
}

/// Whether psboot-stub reads the partition `dev`: the one psboot was started from, or its disk's XBOOTLDR.
fn read(dev: &Path) -> bool {
    let Some(own) = home::device() else { return false };
    let beside = |(disk, sector): (PathBuf, u64)| {
        let parts = Sysfs.partitions_of(&disk, sector);
        parts.iter().any(|p| p.dev == own) && parts.iter().any(|p| p.dev == dev && p.entry.kind == XBOOTLDR)
    };
    dev == own || Sysfs.disks().into_iter().any(beside)
}

fn opened_by_tpm() -> bool {
    #[cfg(feature = "luks")]
    return psboot_dm::luks::by_tpm();
    #[cfg(not(feature = "luks"))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_for_a_menu_asked_for_and_not_twice() {
        assert!(due(Some(MENU_ASKED), false));
        // Come back from the restart, or `systemctl reboot --boot-loader-entry=`.
        assert!(!due(Some(MENU_ASKED), true));
        // psboot.direct=0: no reason; a menu that always shows, U-Boot, a start that failed: their own.
        assert!(!due(None, false) && !due(Some("a.conf did not start (0x1)"), false));
    }

    #[test]
    fn entries_the_stub_can_start() {
        let d = std::env::temp_dir().join(format!("psboot-direct-{}", std::process::id()));
        let list = |files: &[(&str, &str)]| -> Vec<(PathBuf, Entry)> {
            let entry = |(name, text): &(&str, &str)| {
                let file = d.join(name);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, text).unwrap();
                let mut e = parse(text).unwrap().unwrap();
                psboot_formats::bls::grub_vars(&mut e, &[]);
                (file, e)
            };
            files.iter().map(entry).collect()
        };
        let one = |name: &str, text: &str| startable(&list(&[(name, text)]), 0, &d);
        assert!(one("loader/entries/a.conf", "linux /k\ninitrd /i\noptions root=UUID=1"));
        assert!(one("loader/entries/a+2-1.conf", "efi /EFI/os/a.efi"));
        assert!(!one("loader/entries/a.conf", "linux /k\noptions x $tuned_params"));
        assert!(!one("loader/entries/a.conf", "linux /k\ndevicetree /d"));
        assert!(!one("boot/loader/entries/a.conf", "linux /k"), "a root's /boot");
        let uki = |name: &str, change: &dyn Fn(&mut Entry)| {
            let mut e = Entry { efi: Some(format!("/{name}")), ..Default::default() };
            change(&mut e);
            startable(&[(d.join(name), e)], 0, &d)
        };
        assert!(uki("EFI/Linux/a.efi", &|_| {}));
        assert!(!uki("EFI/Linux/a.efi", &|e| e.program = true) && !uki("EFI/Linux/a.efi", &|e| e.missing = true));
        assert!(!uki("boot/vmlinuz", &|e| e.id = Some("auto-linux-vmlinuz".into())), "found without an entry file");
        // By one name the stub takes the first.
        let two = list(&[("loader/entries/a+1.conf", "linux /k"), ("loader/entries/a.conf", "linux /k")]);
        assert_eq!([0, 1].map(|at| startable(&two, at, &d)), [true, false]);
        fs::remove_dir_all(&d).unwrap();
    }
}
