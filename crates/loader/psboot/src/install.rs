//! "Install from bootc" in the Advanced menu, when the platform's psboot has an installer ([`Installer`], which a
//! plugin hands over by [`crate::Plugin::installer`], or psboot-install where its build put it and its config in the
//! initramfs, [`free`]): the image, the drive, the file system and bootc's backend are chosen here, then the
//! installer installs it in the psboot that is running, erasing the drive, or in a new partition of the size chosen
//! in its free space. The image may be tried first ([`crate::live`]) and, with the installer's store command, one
//! from the network saved in the image store on a USB drive's partition picked here. "Partition" changes a drive's
//! partitions or deletes one psboot-install made ([`partition`]), and "Update psboot" in Settings has it put psboot's
//! new boot files on the partition psboot was started from ([`update`]). psboot reads image stores read-only; what
//! writes is the installer, started once the drive's erasing, the new partition, what is saved where or what is
//! deleted is agreed to.
#![cfg_attr(not(feature = "install"), allow(dead_code, unused_imports))]
use crate::menu::SETTINGS;
pub(crate) use crate::stores::Layout;
use crate::{Picked, Place, Plugin, live, log, policy, title, ui};

pub use psboot_blk::drives::Drive;
pub use psboot_blk::free::Room;

pub struct Install;

pub static INSTALL: Install = Install;

/// The installer of the psboot that is running, if it has one: a plugin's, else psboot-install where the initramfs
/// has it.
#[cfg(feature = "install")]
pub(crate) fn installer() -> Option<&'static dyn Installer> {
    crate::plugins().iter().find_map(|p| p.installer()).or_else(free::installer)
}

#[cfg(not(feature = "install"))]
pub(crate) fn installer() -> Option<&'static dyn Installer> {
    None
}

/// The menu's items of an installer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Install,
    Partition,
    Update,
}

impl Item {
    fn title(self) -> &'static str {
        match self {
            Item::Install => "Install from bootc",
            Item::Partition => "Partition",
            Item::Update => "Update psboot",
        }
    }
}

/// The items `i` has in `place`, in order.
fn shown(i: &dyn Installer, place: Place) -> Vec<Item> {
    match place {
        Place::Advanced => vec![Item::Install, Item::Partition],
        SETTINGS if i.updates_from().is_some() => vec![Item::Update],
        _ => vec![],
    }
}

impl Plugin for Install {
    fn name(&self) -> &'static str {
        "install"
    }

    /// Not when locked down: what it boots is not signed, and an update is not either.
    fn items(&self, place: Place) -> Vec<ui::Item> {
        let Some(i) = installer().filter(|_| policy().typed_boot) else { return vec![] };
        let version = crate::version();
        let item = |kind: Item| {
            let (icon, root, value) = match kind {
                Item::Install if live::init() => ("install", "An image to install, or only to try".into(), ""),
                Item::Install => ("install", "An image, on a drive of this machine".into(), ""),
                Item::Partition => ("disk", "Change a drive's partitions, or remove a system".into(), ""),
                Item::Update => ("update", update_note(i), short(&version)),
            };
            let look = ui::Look::system(icon, kind.title(), ui::accent::SYSTEM);
            ui::Item { title: kind.title().into(), root, value: value.into(), look, ..Default::default() }
        };
        shown(i, place).into_iter().map(item).collect()
    }

    fn picked(&self, place: Place, n: usize) -> Picked {
        let Some(i) = installer() else { return Picked::Nothing };
        let Some(&kind) = shown(i, place).get(n) else { return Picked::Nothing };
        log!("{} (psboot {})", kind.title(), crate::version());
        let outcome = match kind {
            Item::Install => {
                let boot = &mut live::boot;
                let live = live::offered(policy().typed_boot, live::init()).then_some(boot as flow::Boots);
                let net = net();
                flow(&mut Ui(None), i, &found, net.as_deref(), live)
            }
            Item::Partition => {
                let net = net().is_some();
                partition::partition_flow(&mut Ui(None), i, &found::drives, net, (&remove::system, &remove::on_esp))
            }
            Item::Update => {
                update::flow(&mut Ui(None), i, update::esp().as_deref(), net().as_deref(), &crate::version())
            }
        };
        match outcome {
            Outcome::Nothing => Picked::Nothing,
            Outcome::Boot | Outcome::Failed => Picked::Rescan,
            Outcome::Restart => {
                let e = crate::power(crate::Power::Restart);
                ui::tell(title(), "Could not restart", &e);
                Picked::Rescan
            }
        }
    }
}

/// What "Update psboot" says of itself: where from.
fn update_note(i: &dyn Installer) -> String {
    format!("Its new files from {}", i.updates_from().unwrap_or_default())
}

/// Version `v` without what follows a `+`, the build it is.
fn short(v: &str) -> &str {
    v.split('+').next().unwrap_or(v)
}

/// psboot's network, brought up when it is not ([`crate::network::ready_soon`]): the interface it has an address on.
#[cfg(feature = "net")]
pub(crate) fn net() -> Option<String> {
    if psboot_net::lease().is_none() {
        let _busy = ui::busy(title(), "Connecting to the network", "");
        crate::network::ready_soon();
    }
    psboot_net::lease().map(|(i, _)| i)
}

#[cfg(not(feature = "net"))]
pub(crate) fn net() -> Option<String> {
    None
}

/// The clock of a machine that keeps none, set by the installer once the network is up: certificates are checked by
/// it. What downloads before it is done asks for the time itself.
#[cfg(feature = "net")]
pub(crate) fn set_clock() {
    match installer().and_then(|i| i.clock()) {
        Some(Ok(child)) => child::logged(child, "clock"),
        Some(Err(e)) => log!("clock: {e}"),
        None => {}
    }
}

mod api;
mod child;
mod flow;
mod found;
mod free;
mod hand;
mod model;
mod partition;
mod remove;
mod screens;
mod update;
pub use api::{ByHand, Installer, Target};
pub(crate) use child::{Doing, run_child, watched};
pub(crate) use flow::{Outcome, flow};
pub(crate) use flow::{Saved, again, download, save};
pub(crate) use found::found;
pub(crate) use model::{Found, model, size};
pub(crate) use model::{Image, images, store_parts};
pub use psboot_images::installer::Words;
use screens::line;
pub(crate) use screens::{Line, Screens, Ui};

#[cfg(test)]
mod tests;
