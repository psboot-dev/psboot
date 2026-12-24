//! "Install Linux…" in the Advanced menu, when the platform's psboot has an installer ([`Installer`], which a
//! plugin hands over by [`crate::Plugin::installer`], or psboot-install where its build put it and its config in the
//! initramfs, [`free`]): the image, the drive, the file system and bootc's backend are chosen here, then the
//! installer installs it in the psboot that is running, erasing the drive, or in a new partition of the size chosen
//! in its free space. With the installer's store command, an image from the network may be saved instead, in the
//! image store on a USB drive's partition picked here, as "Try Linux…" saves the images it boots. "Remove Linux…"
//! deletes a partition psboot-install made, and "Update psboot…" has it put psboot's new boot files on the partition
//! psboot was started from ([`update`]). psboot reads image stores read-only and the catalog into memory; what
//! writes is the installer, started once the drive's erasing, the new partition, what is saved where or what is
//! deleted is agreed to.
#![cfg_attr(not(feature = "install"), allow(dead_code, unused_imports))]
pub(crate) use crate::stores::Layout;
use crate::{Picked, Place, Plugin, log, policy, title, ui};

pub use psboot_blk::drives::Drive;
pub use psboot_blk::free::Room;

const ITEM: &str = "Install Linux…";
const REMOVE_ITEM: &str = "Remove Linux…";
const UPDATE_ITEM: &str = "Update psboot…";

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

/// The Advanced menu's items of an installer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Install,
    Remove,
    Update,
}

impl Item {
    fn title(self) -> &'static str {
        match self {
            Item::Install => ITEM,
            Item::Remove => REMOVE_ITEM,
            Item::Update => UPDATE_ITEM,
        }
    }
}

/// The items `i` has, in the menu's order.
fn shown(i: &dyn Installer) -> Vec<Item> {
    let mut v = vec![Item::Install];
    if i.removes() {
        v.push(Item::Remove);
    }
    if i.updates_from().is_some() {
        v.push(Item::Update);
    }
    v
}

impl Plugin for Install {
    fn name(&self) -> &'static str {
        "install"
    }

    /// Not when locked down: what it boots is not signed, and an update is not either.
    fn items(&self, place: Place) -> Vec<ui::Item> {
        let Some(i) = installer().filter(|_| offered(place, policy().typed_boot)) else { return vec![] };
        let item = |kind: Item| {
            let (icon, root, value) = match kind {
                Item::Install => ("install", "On a drive of this machine".into(), String::new()),
                Item::Remove => ("remove", "A system Install Linux… put in free space".into(), String::new()),
                Item::Update => ("update", update_note(i), short(&crate::version()).into()),
            };
            let look = ui::Look::system(icon, kind.title(), ui::accent::SYSTEM);
            let section = crate::menu::section::INSTALL.into();
            ui::Item { title: kind.title().into(), root, value, section, look, ..Default::default() }
        };
        shown(i).into_iter().map(item).collect()
    }

    fn picked(&self, _place: Place, n: usize) -> Picked {
        let Some(i) = installer() else { return Picked::Nothing };
        let Some(&kind) = shown(i).get(n) else { return Picked::Nothing };
        log!("{} (psboot {})", kind.title(), crate::version());
        let outcome = match kind {
            Item::Remove => remove_flow(&mut Ui(None), i, &|_| drives(), &remove::system, &remove::on_esp),
            Item::Install => flow(&mut Ui(None), i, &found, net().as_deref()),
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

/// What "Update psboot…" says of itself: where from.
fn update_note(i: &dyn Installer) -> String {
    format!("Its new files from {}", i.updates_from().unwrap_or_default())
}

/// Version `v` without what follows a `+`, the build it is.
fn short(v: &str) -> &str {
    v.split('+').next().unwrap_or(v)
}

/// Whether "Install Linux…", and with it the downloads, is in `place`: the Advanced menu, not when locked down.
fn offered(place: Place, typed_boot: bool) -> bool {
    place == Place::Advanced && typed_boot
}

/// psboot's network, brought up when it is not ([`crate::network::ready`]): the interface it has an address on.
#[cfg(feature = "net")]
pub(crate) fn net() -> Option<String> {
    if psboot_net::lease().is_none() {
        let _busy = ui::busy(title(), "Connecting to the network", "");
        crate::network::ready();
    }
    psboot_net::lease().map(|(i, _)| i)
}

#[cfg(not(feature = "net"))]
pub(crate) fn net() -> Option<String> {
    None
}

mod api;
mod child;
mod flow;
mod found;
mod free;
mod hand;
mod model;
mod remove;
mod screens;
mod update;
pub use api::{ByHand, Installer, Target};
pub(crate) use child::{Doing, run_child, watched};
pub(crate) use flow::{Outcome, flow, repaired};
#[cfg(feature = "live")]
pub(crate) use flow::{Saved, again, download, save};
use found::drives;
pub(crate) use found::found;
pub(crate) use model::{Found, model, size};
#[cfg(feature = "live")]
pub(crate) use model::{Image, images, list, store_parts};
pub use psboot_images::installer::Words;
use remove::remove_flow;
use screens::line;
pub(crate) use screens::{Line, Screens, Ui};

#[cfg(test)]
mod tests;
