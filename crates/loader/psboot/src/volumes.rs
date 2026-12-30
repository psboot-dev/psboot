//! Roots in LUKS volumes and on LVM ([`psboot_dm`]): a locked volume asks its passphrase, and a trusted entry whose
//! root is in that volume gets it in its initrd.
use crate::Plugin;
#[cfg(feature = "luks")]
use crate::{Boot, failed_boot, log, title};
use crate::{Picked, Place, ui};
#[cfg(feature = "luks")]
use psboot_dm::luks;
#[cfg(feature = "luks")]
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Volumes {
    /// A passphrase opened a volume.
    #[cfg(feature = "luks")]
    opened: AtomicBool,
}

pub static VOLUMES: Volumes = Volumes {
    #[cfg(feature = "luks")]
    opened: AtomicBool::new(false),
};

fn activate() {
    #[cfg(feature = "lvm")]
    psboot_dm::lvm::activate();
}

/// Asks for a passphrase until one of the `locked` LUKS volumes opens with it, then makes the logical volumes on
/// what opened; false when none did. `picked` in the menu, Esc goes back there; else psboot goes on without them.
#[cfg(feature = "luks")]
fn unlock(locked: &[luks::Volume], picked: bool) -> bool {
    if locked.is_empty() {
        return false;
    }
    let (mut note, mut why) = (String::new(), String::new());
    for _ in 0..3 {
        let names: Vec<String> = locked
            .iter()
            .map(|v| if v.label.is_empty() { v.dev.display().to_string() } else { v.label.clone() })
            .collect();
        let label = format!("Passphrase for {}", names.join(", "));
        log!("{label}?");
        let ask = if picked { ui::secret } else { ui::secret_or_skip };
        let Some(pass) = ask(title(), &label, &note) else { return false };
        let pass = luks::Secret::new(pass.into_bytes());
        let (mut opened, mut wrong, mut stopped) = (false, false, false);
        for v in locked {
            // A key held down stops trying: a made-up header can make each keyslot take long.
            match v.open(&pass, &ui::key_down) {
                Ok(true) => opened = true,
                Ok(false) => wrong = true,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                    log!("{}: stopped", v.dev.display());
                    stopped = true;
                    break;
                }
                Err(e) => {
                    why = format!("{}: {e}", v.dev.display());
                    log!("{why}");
                }
            }
        }
        if opened {
            VOLUMES.opened.store(true, Ordering::Relaxed);
            activate();
            return true;
        }
        note = match (stopped, wrong) {
            (true, _) => "Stopped by a key".into(),
            (_, false) => {
                ui::tell(title(), "No volume opened", &why);
                return false;
            }
            _ if why.is_empty() => "Wrong passphrase".into(),
            _ => format!("No volume opened. {why}"),
        };
        log!("{note}");
    }
    ui::tell(title(), "No volume opened with that passphrase", &why);
    false
}

impl Plugin for Volumes {
    fn name(&self) -> &'static str {
        "volumes"
    }

    fn devices(&self) {
        activate();
    }

    #[cfg(feature = "luks")]
    fn unlock(&self) -> Option<bool> {
        let locked = luks::locked();
        (!locked.is_empty()).then(|| unlock(&locked, false))
    }

    fn items(&self, place: Place) -> Vec<ui::Item> {
        if place != Place::Entries {
            return vec![];
        }
        let mut items = vec![];
        #[cfg(feature = "luks")]
        if !luks::locked().is_empty() {
            let look = ui::Look::system("locked", "Locked", ui::accent::SYSTEM);
            items.push(ui::Item { title: psboot_formats::loader::UNLOCK.into(), look, ..Default::default() });
        }
        // Said on the screen, not only in the log: a second system's volumes are missing from the menu.
        #[cfg(feature = "lvm")]
        for title in psboot_dm::lvm::set_aside() {
            let look = ui::Look::system("disk", "LVM", ui::accent::SYSTEM);
            items.push(ui::Item { title, look, off: true, warn: true, ..Default::default() });
        }
        items
    }

    fn picked(&self, _place: Place, _n: usize) -> Picked {
        #[cfg(feature = "luks")]
        if _n == 0 && unlock(&luks::locked(), true) {
            return Picked::Rescan;
        }
        Picked::Nothing
    }

    #[cfg(feature = "luks")]
    fn prepare(&self, b: &mut Boot) {
        if !b.trusted {
            if self.opened.load(Ordering::Relaxed) {
                log!("the LUKS passphrases are not given to {}: not a disk's entry as it is", b.title);
            }
            return;
        }
        b.initrd = luks::with_keys(&b.initrd, &b.dev, &b.options)
            .unwrap_or_else(|e| failed_boot(format!("cannot add the passphrases: {e}")));
    }
}
