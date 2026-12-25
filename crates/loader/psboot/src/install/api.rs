//! The installer a platform gives psboot, and the drives it is offered.
use psboot_blk::drives::{Drive, Partition};
use psboot_blk::free::Room;
use psboot_images::installer::Words;
use psboot_images::known::{self, Known};
use psboot_images::settings::{Backend, FILESYSTEMS, Filesystem};
use std::process::Child;

/// A platform's installer, in its psboot.
pub trait Installer: Sync {
    /// Its command and how to have an image without the network, as the installer itself has them.
    fn words(&self) -> Words;
    /// The images its menu names, in order; any other is typed. By default psboot's own list.
    fn images(&self) -> Vec<Known> {
        known::builtin()
    }
    /// Of `drives`, the ones it installs to.
    fn targets(&self, drives: &[Drive]) -> Vec<Target>;
    /// Why `drive` is none of [`Installer::targets`], for the screens to say so; None, the default, says nothing of
    /// it.
    fn not_target(&self, drive: &Drive) -> Option<String> {
        let _ = drive;
        None
    }
    /// The file systems it offers, its default first.
    fn filesystems(&self) -> Vec<&'static Filesystem> {
        FILESYSTEMS.to_vec()
    }
    /// The bootc backends it has for a root of `fs` on `drive`, its default first, each with why it is not offered
    /// there, where it is not; `esp` is the partition psboot was started from.
    fn backends(&self, fs: &Filesystem, drive: &Drive, esp: Option<&str>) -> Vec<(Backend, Option<String>)> {
        let _ = (fs, drive, esp);
        Backend::ALL.map(|b| (b, None)).to_vec()
    }
    /// Starts an install by `settings` (psboot_images::settings' lines), on psboot's network interface `net` when it
    /// has one: its log comes on the child's stdout and stderr, and it exits 0 once installed.
    fn start(&self, settings: &str, net: Option<&str>) -> Result<Child, String>;
    /// The running install or store stops at its next safe point.
    fn cancel(&self);
    /// Whether it has a store command ([`Installer::store`]); without one, nothing is saved on a drive.
    fn stores(&self) -> bool {
        false
    }
    /// Of `drives`, the ones it stores images on: USB drives. Its store command checks its own rules when it starts.
    fn store_drives(&self, drives: &[Drive]) -> Vec<String> {
        drives.iter().filter(|d| d.usb).map(|d| d.name.clone()).collect()
    }
    /// Starts storing `image`, a reference, with the runtime that installs it, in the image store (psboot/images/) on
    /// the partition `dev`, and the image's live files beside it when `live`, on psboot's network: its log as
    /// [`Installer::start`]'s, and it writes nothing else on that drive.
    fn store(&self, image: &str, dev: &str, live: bool) -> Result<Child, String> {
        let _ = (image, dev, live);
        Err("the installer has no store command".into())
    }
    /// Where a new partition for the system goes on `drive`, for an installer that installs in a drive's free space
    /// rather than erasing it: None, the default, for one that erases the drive.
    fn room(&self, drive: &Drive) -> Option<Room> {
        let _ = drive;
        None
    }
    /// What it installs to on `drive` when a person divides it: the partitions they may pick, and with
    /// [`Installer::partition`] change; None, the default, for a drive it only installs to as it sees fit.
    /// `esp` is the partition psboot was started from.
    fn by_hand(&self, drive: &Drive, esp: Option<&str>) -> Option<ByHand> {
        let _ = (drive, esp);
        None
    }
    /// Starts downloading its partitioning tool on psboot's network: its log as [`Installer::start`]'s.
    fn partitioner(&self) -> Result<Child, String> {
        Err("the installer has no partitioning tool".into())
    }
    /// Starts that tool on `drive` (the kernel's name), psboot's screen and input released: it has a screen of its
    /// own, and the drive has the partitions it made once it ended.
    /// A drive of [`ByHand::erases`] is `erase`d first.
    fn partition(&self, drive: &str, erase: bool) -> Result<Child, String> {
        let _ = (drive, erase);
        Err("the installer has no partitioning tool".into())
    }
    /// Whether it removes a system it installed in free space ([`Installer::remove`]).
    fn removes(&self) -> bool {
        false
    }
    /// Starts deleting partition `n` of `drive` (the kernel's name), which it made and named `name`, and its boot
    /// entries on `esp`, the partition psboot was started from: its log as [`Installer::start`]'s.
    fn remove(&self, drive: &str, n: u32, name: &str, esp: Option<&str>) -> Result<Child, String> {
        let _ = (drive, n, name, esp);
        Err("the installer removes nothing".into())
    }
    /// What is wrong with `drive`'s partition table that [`Installer::repair`] puts right, as a sentence without its
    /// full stop; None, the default, where nothing is.
    fn damaged(&self, drive: &Drive) -> Option<String> {
        let _ = drive;
        None
    }
    /// Starts the repair of the partition table of `drive` (the kernel's name), which writes nothing else: its log
    /// as [`Installer::start`]'s.
    fn repair(&self, drive: &str) -> Result<Child, String> {
        let _ = drive;
        Err("the installer repairs nothing".into())
    }
    /// Starts setting the clock of a machine that keeps none, on psboot's network, which is up: its log as
    /// [`Installer::start`]'s. None, the default, for one that does not.
    fn clock(&self) -> Option<Result<Child, String>> {
        None
    }
    /// The host it updates psboot's own boot files from ([`Installer::update`]); None, the default, for one that
    /// does not.
    fn updates_from(&self) -> Option<&str> {
        None
    }
    /// Starts updating psboot's boot files on `esp`, the partition psboot was started from, on psboot's network; with
    /// `check`, only saying what would change: its log as [`Installer::start`]'s, its lines as psboot-install update
    /// prints them.
    fn update(&self, esp: &str, check: bool, net: Option<&str>) -> Result<Child, String> {
        let _ = (esp, check, net);
        Err("the installer updates nothing".into())
    }
}

/// A drive a person divides ([`Installer::by_hand`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ByHand {
    /// The settings' lines that name the drive.
    pub settings: String,
    /// Its partitions a system or /home may go on, each with its GUID.
    pub parts: Vec<Partition>,
    /// The ESP that a backend's boot files go on, beside the ones there.
    pub esp: Option<String>,
    /// The root's label where nothing else has it; empty: the image's name.
    pub label: &'static str,
    /// The drive is made ready before it can be divided, which erases it: what is lost, as a sentence.
    pub erases: Option<String>,
}

/// A drive an [`Installer`] installs to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    /// The kernel's name.
    pub drive: String,
    /// What the platform calls it: "USB drive".
    pub what: String,
    /// The settings' lines that name it.
    pub settings: String,
    /// It may be the drive psboot was started from.
    pub running: bool,
}
