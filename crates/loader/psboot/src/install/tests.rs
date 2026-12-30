use super::child::{Log, Now, Watch, failed};
use super::found::running;
use super::model::{Change, about, bar, contents, part_about, part_title, settings_text, targets};
use super::*;
use psboot_blk::drives::{Partition, Table};
use psboot_blk::gpt;
use psboot_images::installer::Words;
use psboot_images::known::Known;
use psboot_images::oci::ARCH;
use psboot_images::settings::{self, Backend, Filesystem, SharedEsp};
use std::collections::VecDeque;
use std::process::Child;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

fn d(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

const O: &str = "ghcr.io/o/ps5-";

/// A layout as an installer stores one: `name`'s of `O`, for the digest.
fn stored(drive: &str, digest: &str, name: &str) -> Layout {
    let own = format!(r#","annotations":{{"org.opencontainers.image.ref.name":"{O}{name}:stable"}}"#);
    layout(drive, digest, if name.is_empty() { "" } else { &own })
}

/// One of a runtime, for `arch`.
fn runtime(drive: &str, arch: &str) -> Layout {
    let own = format!(r#","platform":{{"architecture":"{arch}","os":"linux"}}"#);
    Layout { name: "runtime-eeeeeeeeeeee".into(), ..layout(drive, &d('e'), &own) }
}

fn layout(drive: &str, digest: &str, own: &str) -> Layout {
    let index = format!(
        r#"{{"schemaVersion":2,"manifests":[{{"mediaType":"application/vnd.oci.image.manifest.v1+json","digest":"{digest}","size":1{own}}}]}}"#
    );
    Layout { drive: drive.into(), dev: format!("/dev/{drive}1"), index, ..Layout::default() }
}

/// The stand-in's own list.
fn two() -> Vec<Known> {
    ["bazzite", "bluefin"].map(|n| Known::new(&format!("{O}{n}:stable"), n)).to_vec()
}

#[test]
fn stored_images_first_then_the_known_ones() {
    let known = two();
    // On sdb: bazzite and a runtime; on sdc: one the list does not have, skopeo's own copy under no name, bazzite
    // again.
    let layouts = [
        stored("sdb", &d('a'), "bazzite"),
        runtime("sdb", ARCH),
        stored("sdc", &d('c'), "aurora"),
        stored("sdc", &d('b'), ""),
        stored("sdc", &d('a'), "bazzite"),
    ];
    let got = images(&layouts, &known);
    let names: Vec<(&str, Vec<&str>, bool)> =
        got.iter().map(|i| (i.name.as_str(), i.stored.iter().map(String::as_str).collect(), i.offline)).collect();
    let want =
        [("bazzite", vec!["sdb", "sdc"], true), ("ps5-aurora stable", vec!["sdc"], true), ("bluefin", vec![], false)];
    assert_eq!(names, want);
    // Without a runtime stored, or with another machine's: the network for it.
    assert!(!images(&layouts[..1], &known)[0].offline);
    let other = if ARCH == "arm64" { "amd64" } else { "arm64" };
    assert!(!images(&[layouts[0].clone(), runtime("sdb", other)], &known)[0].offline);
    let net = images(&[], &known);
    assert_eq!(net.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["bazzite", "bluefin"]);
}

fn drive(name: &str, size: u64, usb: bool, model: &str, parts: &[(&str, &str, &str)]) -> Drive {
    let parts = parts
        .iter()
        .enumerate()
        .map(|(n, (label, name, fs))| Partition {
            n: n as u32 + 1,
            label: label.to_string(),
            name: name.to_string(),
            fs: fs.to_string(),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let table = if parts.is_empty() { Table::None } else { Table::Gpt };
    Drive { name: name.into(), size, usb, model: model.into(), table, parts, ..Default::default() }
}

/// What the stand-in removed: drive, partition, its name, psboot's ESP.
type Removed = (String, u32, String, Option<String>);

/// A platform: the NVMe disk is its "M.2 SSD", USB drives its "USB drive"; sda, where psboot runs from, it installs
/// to as well. With `stores`, a store command.
#[derive(Default)]
pub(crate) struct StandIn {
    started: Mutex<Vec<(String, Option<String>)>>,
    pub cancelled: Mutex<bool>,
    /// The stand-in's shell script, for installs and stores.
    pub script: String,
    pub stores: bool,
    /// What was stored: (image, partition, with live files).
    pub saved: Mutex<Vec<(String, String, bool)>>,
    /// psboot-install's targets in free space, and its remove: what was removed (drive, partition, its name).
    pub free: bool,
    /// Its drives may be divided by hand, as psboot-install has it; the tool's downloads and runs.
    pub hand: bool,
    pub divided: Mutex<Vec<String>>,
    /// As psboot-install, it says why a drive is no target.
    pub reasons: bool,
    pub removed: Mutex<Vec<Removed>>,
    /// The drive whose partition table has a damaged copy, until it is repaired; the drives repaired.
    pub damaged: Mutex<Option<String>>,
    pub repaired: Mutex<Vec<String>>,
    /// What psboot's ESP is found to hold, for composefs in free space; None: it cannot be read.
    pub shared: Option<SharedEsp>,
    /// Its images; none: [`two`].
    pub known: Vec<Known>,
}

impl StandIn {
    fn child(&self) -> Result<Child, String> {
        let c = Command::new("sh").args(["-c", &self.script]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        c.map_err(|e| e.to_string())
    }
}

impl Installer for StandIn {
    fn words(&self) -> Words {
        Words { command: "ps5-install", download: None }
    }

    fn images(&self) -> Vec<Known> {
        if self.known.is_empty() { two() } else { self.known.clone() }
    }

    fn targets(&self, drives: &[Drive]) -> Vec<Target> {
        if self.free {
            return super::free::targets(drives);
        }
        let target = |d: &Drive| {
            let what = match (d.name.starts_with("nvme"), d.usb) {
                (true, _) => "M.2 SSD",
                (false, true) => "USB drive",
                _ => return None,
            };
            let kind = if what == "M.2 SSD" { "m2" } else { "usb" };
            Some(Target {
                drive: d.name.clone(),
                what: what.into(),
                settings: format!("target={kind}\ndrive={}\ndrive_size={}\n", d.name, d.size),
                running: d.name == "sda",
            })
        };
        drives.iter().filter_map(target).collect()
    }

    fn backends(&self, _fs: &Filesystem, drive: &Drive, esp: Option<&str>) -> Vec<(Backend, Option<String>)> {
        if !self.free {
            return vec![(Backend::Ostree, None)];
        }
        let read = |_: &str| self.shared.clone().ok_or_else(|| "it cannot be read".to_string());
        super::free::backends_on(drive, esp, &read)
    }

    fn start(&self, settings: &str, net: Option<&str>) -> Result<Child, String> {
        self.started.lock().unwrap().push((settings.into(), net.map(String::from)));
        self.child()
    }

    fn cancel(&self) {
        *self.cancelled.lock().unwrap() = true;
    }

    fn stores(&self) -> bool {
        self.stores
    }

    fn store(&self, image: &str, dev: &str, live: bool) -> Result<Child, String> {
        self.saved.lock().unwrap().push((image.into(), dev.into(), live));
        self.child()
    }

    fn not_target(&self, drive: &Drive) -> Option<String> {
        if self.free && self.reasons { super::free::not_target(drive) } else { None }
    }

    fn room(&self, drive: &Drive) -> Option<super::Room> {
        if self.free { super::free::room_on(drive).ok() } else { None }
    }

    fn by_hand(&self, drive: &Drive, esp: Option<&str>) -> Option<super::ByHand> {
        if self.hand { super::free::by_hand(drive, esp) } else { None }
    }

    fn partitioner(&self) -> Result<Child, String> {
        self.divided.lock().unwrap().push("the tool".into());
        self.child()
    }

    fn partition(&self, drive: &str, _erase: bool) -> Result<Child, String> {
        self.divided.lock().unwrap().push(drive.into());
        self.child()
    }

    fn removes(&self) -> bool {
        self.free
    }

    fn remove(&self, drive: &str, n: u32, name: &str, esp: Option<&str>) -> Result<Child, String> {
        self.removed.lock().unwrap().push((drive.into(), n, name.into(), esp.map(String::from)));
        self.child()
    }

    fn damaged(&self, drive: &Drive) -> Option<String> {
        let damaged = self.damaged.lock().unwrap();
        damaged.as_ref().filter(|d| **d == drive.name).map(|_| "The copy at its end is damaged".to_string())
    }

    fn repair(&self, drive: &str) -> Result<Child, String> {
        self.repaired.lock().unwrap().push(drive.into());
        self.damaged.lock().unwrap().take();
        self.child()
    }
}

pub(crate) fn found() -> Found {
    Found {
        drives: vec![
            drive("nvme0n1", 2_000_398_934_016, false, "WD_BLACK SN850X", &[]),
            drive("sda", 32_017_047_552, true, "SanDisk 3.2Gen1", &[("ps5boot", "", "vfat"), ("", "ps5root", "ext4")]),
            drive("sdb", 64_023_257_088, true, "", &[("STORE", "", "exfat")]),
            drive("sdc", 128_043_712_512, true, "Samsung T7", &[("", "Basic data", "ntfs")]),
            drive("vda", 8 << 30, false, "", &[]),
        ],
        running: vec!["sdc".into()],
        home: vec!["/dev/sdc1".into()],
        layouts: vec![stored("sdb", &d('a'), "bazzite"), runtime("sdb", ARCH)],
        ..Found::default()
    }
}

#[test]
fn drives_as_shown() {
    let f = found();
    let i = StandIn::default();
    let shown = targets(&f, &i);
    let lines: Vec<(String, String)> = shown.iter().map(|s| (model(s.drive), about(s))).collect();
    let want = [
        ("WD_BLACK SN850X (nvme0n1)", "M.2 SSD, 2.0 TB: blank"),
        ("SanDisk 3.2Gen1 (sda)", "USB drive, 32 GB: ps5boot, ps5root"),
        ("sdb", "USB drive, 64 GB: STORE. Not this one: it has an image store"),
        ("Samsung T7 (sdc)", "USB drive, 128 GB: Basic data. Not this one: psboot was started from it"),
    ];
    assert_eq!(lines, want.map(|(a, b)| (a.to_string(), b.to_string())));
    // psboot runs from sda, which the platform installs to as well.
    let f = Found { running: vec!["sda".into()], ..found() };
    assert_eq!(targets(&f, &i)[1].out, None);
    assert_eq!(
        (size(999_999_999), size(1_500_000_000), size(512 << 20)),
        ("1000 MB".into(), "2 GB".into(), "537 MB".into())
    );
    let mut whole = drive("sdd", 1 << 30, true, "", &[]);
    (whole.fs, whole.label) = ("vfat".into(), "CARD".into());
    assert_eq!(contents(&whole), "CARD");
    whole.table = Table::Mbr;
    whole.fs.clear();
    assert_eq!(contents(&whole), "no partitions");
    assert_eq!(contents(&drive("sde", 1, false, "", &[("", "", "")])), "partition 1");
}

fn image(name: &str) -> Image {
    Image::of(&two(), &format!("{O}{name}:stable"))
}

#[test]
fn the_settings_for_each_choice() {
    let usb = Target {
        drive: "sda".into(),
        settings: "target=usb\ndrive=sda\ndrive_size=32017047552\n".into(),
        ..Default::default()
    };
    let text = settings_text(&image("bazzite"), &usb, &settings::BTRFS, Backend::Composefs).unwrap();
    assert_eq!(
        text,
        format!(
            "image={O}bazzite:stable\nfilesystem=btrfs\nbackend=composefs\ntarget=usb\ndrive=sda\n\
             drive_size=32017047552\n"
        )
    );
    assert_eq!(settings::drive(&text), Ok(Some(("sda", 32017047552))));
    let m2 = Target { settings: "target=m2\n\ndrive=nvme0n1\ndrive_size=2000398934016".into(), ..Default::default() };
    let text = settings_text(&image("bluefin"), &m2, &settings::EXT4, Backend::Ostree).unwrap();
    assert!(
        text.ends_with("filesystem=ext4\nbackend=ostree\ntarget=m2\ndrive=nvme0n1\ndrive_size=2000398934016\n"),
        "{text}"
    );
    // What the installer would refuse is refused here.
    let bad = Target { settings: "drive=/dev/sda\n".into(), ..Default::default() };
    assert_eq!(
        settings_text(&image("x"), &bad, &settings::EXT4, Backend::Ostree),
        Err("drive /dev/sda: a disk's name, as sda".into())
    );
    let bare = Target { settings: "usb\n".into(), ..Default::default() };
    assert!(settings_text(&image("x"), &bare, &settings::EXT4, Backend::Ostree).is_err());
    let mut broken = image("x");
    broken.image = "a\nb".into();
    assert!(settings_text(&broken, &usb, &settings::EXT4, Backend::Ostree).is_err());
}

/// The answer of line `n` with its pick `pick`.
fn at(n: usize, pick: usize) -> Option<usize> {
    Some(n + 100 * (pick + 1))
}

/// Keys pressed: each screen's answer in turn, and what the screens showed.
#[derive(Default)]
pub(crate) struct Keys {
    pub answers: VecDeque<Option<usize>>,
    /// What is typed, in turn.
    pub typed: VecDeque<Option<String>>,
    pub seen: Vec<String>,
    /// Watching the install: Cancel first, then until it ends.
    pub cancel: bool,
    pub stop: bool,
    /// Watching it: Log first, then until it ends; what it did then.
    pub log: bool,
    pub now: Option<Now>,
}

impl Keys {
    pub fn new(answers: &[Option<usize>]) -> Keys {
        Keys { answers: answers.iter().copied().collect(), ..Default::default() }
    }

    /// Each of `want` in the screens, in that order.
    pub fn saw(&self, want: &[&str]) {
        let seen = self.seen.join("\n");
        let mut at = 0;
        for w in want {
            at += seen[at..].find(w).unwrap_or_else(|| panic!("no {w:?} after {at} in\n{seen}"));
        }
    }
}

impl Screens for Keys {
    fn leave(&mut self) {
        self.seen.push("leave".into());
    }

    fn steps(&mut self, steps: Option<crate::ui::Steps>) {
        let Some(t) = steps else { return self.seen.push("no steps".into()) };
        let chosen: Vec<&str> = t.names[..t.at.min(3)].iter().map(|n| n.1.as_str()).collect();
        self.seen.push(format!("step {} ({}){}", t.at + 1, chosen.join(", "), if t.tiles { ", tiles" } else { "" }));
    }

    fn page(&mut self, head: &str, about: &str, items: &mut [Line], default: usize) -> Option<usize> {
        let mut over = String::new();
        let mut lines: Vec<String> = vec![];
        for l in items.iter() {
            let heading = match &l.drive {
                Some(d) => format!("[{}, {}] ", d.name, d.value),
                None if l.section.is_empty() => String::new(),
                None => format!("[{}] ", l.section),
            };
            let (value, sub) = match l.picks.get(l.pick) {
                Some(p) => (format!(" < {} of {} >", p.value, l.picks.len()), &p.root),
                None => (String::new(), if l.sub.is_empty() { &l.value } else { &l.sub }),
            };
            let new = if heading == over { "" } else { &heading };
            lines.push(format!("{new}{}{value} | {sub}{}", l.title, if l.off { " (grey)" } else { "" }));
            over = heading;
        }
        let about = if about.is_empty() { String::new() } else { format!(" ({about})") };
        self.seen.push(format!("{head}{about} [{default}]: {}", lines.join("; ")));
        let n = self.answers.pop_front().unwrap_or(None)?;
        if let Some(pick) = (n / 100).checked_sub(1) {
            items[n % 100].pick = pick;
        }
        Some(n % 100)
    }

    fn ask(&mut self, label: &str, note: &str, text: &str) -> Option<String> {
        self.seen.push(format!("ask {label} ({note}): {text}"));
        self.typed.pop_front().unwrap_or(None)
    }

    fn tell(&mut self, label: &str, note: &str) {
        self.seen.push(format!("tell {label}: {note}"));
    }

    fn show(&mut self, head: &str, text: &str) {
        self.seen.push(format!("show {head}: {text}"));
    }

    fn busy(&mut self, text: &str) {
        self.seen.push(format!("busy {text}"));
    }

    fn watch(&mut self, head: &str, cancel: &Line, log: &Log) -> Watch {
        if std::mem::take(&mut self.log) {
            while log.lines.lock().unwrap().len() < 2 {
                std::thread::sleep(Duration::from_millis(10));
            }
            return Watch::Log;
        }
        if std::mem::take(&mut self.cancel) {
            self.seen.push(format!("watch {head}: {}", if cancel.off { "cannot be stopped" } else { &cancel.sub }));
            return Watch::Cancel;
        }
        if cancel.title == "Stopping" {
            self.seen.push(format!("{}: {}", cancel.title, cancel.sub));
        }
        while !log.ended() {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.seen.push(format!("watch {head}: {}", log.last(2).join(" / ")));
        self.now = Some(log.now());
        Watch::Ended
    }

    fn confirm(&mut self, label: &str, _note: &str) -> bool {
        self.seen.push(format!("confirm {label}"));
        self.stop
    }
}

/// The flow with nothing to try.
fn flow(k: &mut Keys, i: &dyn Installer, look: &dyn Fn() -> Found, net: Option<&str>) -> Outcome {
    super::flow(k, i, look, &|| net.map(String::from), None)
}

fn walk(keys: &[Option<usize>], i: &StandIn, f: Found) -> (Outcome, Keys) {
    walk_on(keys, i, vec![f])
}

/// `looks`: what the drives are found with, first, then after each store.
pub(crate) fn looks(looks: Vec<Found>) -> impl Fn() -> Found {
    let looks = Mutex::new(VecDeque::from(looks));
    move || looks.lock().unwrap().pop_front().expect("no more looks")
}

fn walk_on(keys: &[Option<usize>], i: &StandIn, f: Vec<Found>) -> (Outcome, Keys) {
    let mut k = Keys::new(keys);
    let o = flow(&mut k, i, &looks(f), Some("eth0"));
    (o, k)
}

#[test]
fn an_install_from_the_screens() {
    let i = StandIn { script: "echo ps5-install: installing; echo ps5-install: done".into(), ..Default::default() };
    // bluefin from the network; the M.2 SSD; the next file system; Esc on the check, then the USB drive sda, whose
    // check still has it; Drive, sda again; install; Back to the menu.
    let keys = [1, 0, 1].map(Some).into_iter().chain([None]).chain([1, 2, 1, 3, 0].map(Some));
    let (o, k) = walk(&keys.collect::<Vec<_>>(), &i, found());
    assert_eq!(o, Outcome::Boot);
    let started = i.started.lock().unwrap();
    let settings = "filesystem=btrfs\nbackend=ostree\ntarget=usb\ndrive=sda\ndrive_size=32017047552\n";
    assert_eq!(started[..], [(format!("image={O}bluefin:stable\n{settings}"), Some("eth0".into()))]);
    k.saw(&[
        "busy Looking for images",
        "step 1 (), tiles",
        "Which system? [0]: bazzite | ghcr.io/o/ps5-bazzite:stable, stored on sdb; bluefin | ghcr.io/o/ps5-bluefin:stable, from the network; Another image | ",
        "step 3 (bluefin, )",
        "Where to install it? [0]: [WD_BLACK SN850X (nvme0n1), M.2 SSD, 2.0 TB] Erase the whole drive | Nothing is on it; \
         [SanDisk 3.2Gen1 (sda), USB drive, 32 GB] Erase the whole drive | All on it is erased: ps5boot, ps5root; sdb | \
         USB drive, 64 GB: STORE. Not this one: it has an image store (grey); ",
        "step 4 (bluefin, , WD_BLACK SN850X)",
        "Check before it starts (Nothing has been written yet. Nothing is on WD_BLACK SN850X (nvme0n1). Then \
         bluefin is installed on it.) [2]: System | ghcr.io/o/ps5-bluefin:stable, from the network; File system < ext4 of 3 > | \
         Simple and widely used; [WD_BLACK SN850X (nvme0n1), M.2 SSD, 2.0 TB] Drive | ",
        "; Erase the M.2 SSD and install | This cannot be undone",
        "File system < btrfs of 3 > | Has snapshots and compression",
        "Where to install it? [0]",
        "Check before it starts (Nothing has been written yet. All on SanDisk 3.2Gen1 (sda) is erased: ps5boot, \
         ps5root. Then bluefin is installed on it.) [2]",
        "File system < btrfs",
        "Where to install it? [1]",
        "step 5 (bluefin, , SanDisk 3.2Gen1)",
        "watch Installing bluefin on SanDisk 3.2Gen1 (sda): ps5-install: installing / ps5-install: done",
        "step 6 (bluefin, , SanDisk 3.2Gen1)",
        "bluefin is installed [0]: Back to the menu | The new system is picked there; Restart | ",
        "no steps",
    ]);
}

/// A system with several images has the desktop's step; Esc goes back through it, and what was picked stays.
#[test]
fn a_desktop_picked() {
    let known = psboot_images::known::read(
        "image=quay.io/o/silver:1 Fedora / GNOME\nimage=quay.io/o/kin:1 Fedora / KDE Plasma\nimage=quay.io/o/au:1 \
         Aurora / KDE Plasma\n",
    );
    let i = StandIn { known, ..Default::default() };
    let none = || Found { layouts: vec![], ..found() };
    // Fedora; KDE Plasma; Esc on the drives; KDE Plasma; the SSD; Desktop on the check; Esc; Aurora; Esc.
    let keys = [Some(0), Some(1), None, Some(1), Some(0), Some(1), None, Some(1), None, None];
    let (o, k) = walk(&keys, &i, none());
    assert_eq!(o, Outcome::Nothing);
    k.saw(&[
        "Which system? [0]: Fedora | GNOME, KDE Plasma; Aurora | quay.io/o/au:1, from the network; Another image",
        "step 2 (Fedora)",
        "Which desktop? [0]: GNOME | quay.io/o/silver:1, from the network; KDE Plasma | quay.io/o/kin:1, from the network",
        "step 3 (Fedora, KDE Plasma)",
        "Which desktop? [1]",
        "Check before it starts (Nothing has been written yet. Nothing is on WD_BLACK SN850X (nvme0n1). Then Fedora (KDE Plasma) is",
        "Desktop | KDE Plasma",
        "Which desktop? [1]",
        "Which system? [0]",
        "step 3 (Aurora, KDE Plasma)",
        "Which system? [1]",
    ]);
}

#[test]
fn a_stored_image_cancelled_and_failed() {
    let i = StandIn {
        script: "echo ps5-install: partitioning; sleep 0.2; echo 'ps5-install: stopped: p removed again' >&2; exit 1"
            .into(),
        ..Default::default()
    };
    // No network: bazzite from the store, its runtime there too; the SSD; xfs; install. Cancel, which is agreed to.
    let keys = [0, 0, 1, 1, 3].map(Some);
    let mut k = Keys { answers: keys.into_iter().collect(), cancel: true, stop: true, ..Default::default() };
    let o = flow(&mut k, &i, &found, None);
    // The menu reads the drives again: the installer may have changed their partitions.
    assert_eq!(o, Outcome::Failed);
    assert!(*i.cancelled.lock().unwrap());
    let started = i.started.lock().unwrap();
    assert_eq!(started[0].1, None);
    assert!(started[0].0.starts_with(&format!("image={O}bazzite:stable\nfilesystem=xfs\n")), "{}", started[0].0);
    let seen = k.seen.join("\n");
    assert!(
        seen.contains("Which system? [0]: bazzite | ghcr.io/o/ps5-bazzite:stable, stored on sdb; bluefin | "),
        "{seen}"
    );
    assert!(seen.contains("confirm Stop the install?"), "{seen}");
    assert!(seen.contains("\nStopping: It stops after the step it is in.\n"), "{seen}");
    let stopped = "tell The install was stopped: p removed again\nThe whole log: /tmp/psboot-install.log";
    assert!(seen.contains(stopped), "{seen}");

    // What goes wrong is said, also after Cancel.
    let i = StandIn { script: "sleep 0.2; echo ps5-install: no space left >&2; exit 1".into(), ..Default::default() };
    let mut k = Keys { answers: keys.into_iter().collect(), cancel: true, stop: true, ..Default::default() };
    assert_eq!(flow(&mut k, &i, &found, None), Outcome::Failed);
    let seen = k.seen.join("\n");
    let failed = "show The install failed: ps5-install: no space left\nthe installer ended: exit status: 1\n\nThe whole \
                  log: /tmp/psboot-install.log";
    assert!(seen.contains(failed), "{seen}");
}

#[test]
fn without_a_network() {
    let i = StandIn::default();
    let none = Found { layouts: vec![], ..found() };
    let mut k = Keys::new(&[Some(0), Some(2), None]);
    assert_eq!(flow(&mut k, &i, &looks(vec![none]), None), Outcome::Nothing);
    k.saw(&[
        "Which system? [0]: bazzite | ghcr.io/o/ps5-bazzite:stable. There is no network to download it with (grey); bluefin | ",
        "Another image | There is no network to download it with (grey)",
        "tell No network: Connect to a network, or store one on a USB drive (ps5-install store IMAGE --to DRIVE in \
         Linux).",
        "tell No network",
        "Which system? [0]",
    ]);
}

/// The cable plugged in after the message: the same line goes on.
#[test]
fn a_network_that_comes_later() {
    let i = StandIn::default();
    let asked = std::cell::Cell::new(0);
    let net = || {
        asked.set(asked.get() + 1);
        (asked.get() > 2).then(|| "eth0".to_string())
    };
    // bazzite three times.
    let mut k = Keys::new(&[Some(0), Some(0), Some(0), None, None]);
    let look = looks(vec![Found { layouts: vec![], ..found() }]);
    assert_eq!(super::flow(&mut k, &i, &look, &net, None), Outcome::Nothing);
    k.saw(&["(grey)", "tell No network", "(grey)", "stable, from the network", "Where to install it?"]);
    assert_eq!(k.seen.iter().filter(|s| s.starts_with("tell")).count(), 1);
}

/// It is refused on the check, before the drive is erased.
#[test]
fn stored_without_its_installer_or_a_network() {
    let i = StandIn::default();
    let f = Found { layouts: vec![stored("sdb", &d('a'), "bazzite")], ..found() };
    // bazzite; the SSD; install.
    let mut k = Keys::new(&[Some(0), Some(0), Some(3)]);
    assert_eq!(flow(&mut k, &i, &looks(vec![f]), None), Outcome::Nothing);
    k.saw(&[
        "stored on sdb; its installer is not, and there is no network",
        "tell No network: Connect to a network",
        "Check before it starts",
    ]);
    assert!(i.started.lock().unwrap().is_empty());
}

/// An installer that does not start leaves the check as it was.
#[test]
fn an_installer_that_does_not_start() {
    let i = StandIn { script: "\0".into(), ..Default::default() };
    let (o, k) = walk(&[Some(1), Some(0), Some(3)], &i, found());
    assert_eq!(o, Outcome::Nothing);
    k.saw(&["tell The installer did not start: ", "Check before it starts", "Where to install it?"]);
}

/// A reference as it is pasted.
#[test]
fn a_reference_with_its_scheme() {
    let read = |s: &str| super::flow::typed_reference(s).map(|r| r.to_string());
    for s in ["quay.io/o/b:45", " https://quay.io/o/b:45\n", "docker://quay.io/o/b:45"] {
        assert_eq!(read(s), Ok("quay.io/o/b:45".into()), "{s}");
    }
    assert_eq!(read("http://quay.io/o/b:45"), Err("http://quay.io/o/b:45: only a registry with https".into()));
}

#[test]
fn image_lines_that_cannot_be_read() {
    let conf = "image=quay.io/o/b B\nimage=https://ghcr.io/me/os:1 My OS\nupdate=https://o/\nimage=ghcr.io/Me/os\n";
    let why = "bad repository name (lowercase letters, digits and ._- between them)";
    let want = ["https://ghcr.io/me/os:1", "ghcr.io/Me/os"].map(|i| format!("image={i}: {why}"));
    assert_eq!(free::unread(conf), want);
}

/// An image that is not listed: its reference typed, asked again while it is none; one that is listed is that one.
#[test]
fn another_image() {
    let i = StandIn { script: "echo ps5-install: done".into(), stores: true, ..Default::default() };
    let typed =
        [None, Some("Fedora Bootc"), Some(" quay.io/fedora/fedora-bootc:45 "), Some("ghcr.io/o/ps5-bazzite:stable")];
    // Esc from the prompt; a bad one, a good one, then Esc on the drives; bazzite, which is listed; Esc.
    let mut k = Keys {
        typed: typed.map(|t| t.map(String::from)).into(),
        ..Keys::new(&[Some(2), Some(2), None, Some(2), None, None])
    };
    assert_eq!(flow(&mut k, &i, &looks(vec![found()]), Some("eth0")), Outcome::Nothing);
    k.saw(&[
        "Which system? [0]",
        "ask Another image (A bootc image for this machine, as quay.io/fedora/fedora-bootc:45): \n",
        "Which system? [0]",
        "ask Another image (A bootc image for this machine, as quay.io/fedora/fedora-bootc:45): \n",
        "ask Another image (Fedora Bootc: bad repository name",
        "): Fedora Bootc\n",
        "step 3 (fedora-bootc 45, )",
        "[Without installing] Download to a USB drive",
        "Which system? [2]",
        "ask Another image (A bootc image for this machine, as quay.io/fedora/fedora-bootc:45): quay.io/fedora/fedora-bootc:45\n",
        "step 3 (bazzite, )",
        "Which system? [0]",
    ]);
}

#[test]
fn no_drive_to_install_to() {
    let i = StandIn::default();
    // Only drives it may not erase: said so, then the images again; Esc there.
    let few = Found { drives: found().drives[2..].to_vec(), ..found() };
    let (o, k) = walk(&[Some(0)], &i, few);
    assert_eq!(o, Outcome::Nothing);
    assert!(
        k.seen.iter().any(|s| s
            == "tell No drive to install to: sdb: bazzite is stored on it, and nowhere else\nSamsung T7 (sdc): psboot \
                was started from it"),
        "{:?}",
        k.seen
    );
    assert!(i.started.lock().unwrap().is_empty());
}

#[test]
fn downloaded_to_a_usb_drive() {
    let i = StandIn { script: "echo ps5-install: stored".into(), stores: true, ..Default::default() };
    let mut after = found();
    after.layouts.push(stored("sdb", &d('b'), "bluefin"));
    // bluefin, from the network; Download; sdb's STORE; Back on the confirmation; STORE again, Save. The drives
    // again, bluefin stored now; Esc.
    let keys = [Some(1), Some(4), Some(1), None, Some(1), Some(1), None, None];
    let (o, k) = walk_on(&keys, &i, vec![found(), after]);
    assert_eq!(o, Outcome::Nothing);
    assert!(i.started.lock().unwrap().is_empty());
    assert_eq!(*i.saved.lock().unwrap(), [(format!("{O}bluefin:stable"), "/dev/sdb1".into(), false)]);
    k.saw(&[
        "Which system? [0]: bazzite | ghcr.io/o/ps5-bazzite:stable, stored on sdb; bluefin | ghcr.io/o/ps5-bluefin:stable, from the network",
        "[Without installing] Download to a USB drive | Saved in psboot/images/ on it",
        // sda's ext4 is not offered, nor sdc's NTFS.
        "Save bluefin on [0]: ps5boot on SanDisk 3.2Gen1 (sda) | FAT, 0 MB; STORE on sdb | exFAT, 0 MB; it has an image store\n",
        "Save on STORE on sdb? (bluefin is saved in psboot/images/ on STORE on sdb; nothing else on it changes.) [0]: Back | ; Save bluefin | ",
        "Save bluefin on [0]",
        "watch Saving bluefin on STORE on sdb: ps5-install: stored",
        "busy Looking for images",
        "Which system? [1]: bazzite | ghcr.io/o/ps5-bazzite:stable, stored on sdb; bluefin | ghcr.io/o/ps5-bluefin:stable, \
         stored on sdb",
    ]);
    // Without a store command, there are only the drives.
    let i = StandIn::default();
    let (_, k) = walk(&[Some(1)], &i, found());
    k.saw(&["Which system? [0]", "Where to install it? [0]"]);
    assert!(!k.seen.join("\n").contains("Download"));
}

#[test]
fn where_images_are_saved() {
    let i = StandIn { stores: true, ..Default::default() };
    let mut f = found();
    let mut card =
        drive("sdd", 16 << 30, true, "Card", &[("EFI", "", "vfat"), ("", "", "exfat"), ("ROOT", "", "ext4")]);
    card.parts[0].kind = gpt::ESP.to_uppercase();
    card.parts[1].size = 15 << 30;
    let mut whole = drive("sde", 8_000_000_000, true, "", &[]);
    (whole.fs, whole.label) = ("vfat".into(), "CAM".into());
    f.drives.extend([card, whole]);
    let parts = store_parts(&f, &i);
    let got: Vec<(String, &str, String)> =
        parts.iter().map(|p| (part_title(p), p.dev.as_str(), part_about(&f, p))).collect();
    let want = [
        ("ps5boot on SanDisk 3.2Gen1 (sda)", "/dev/sda1", "FAT, 0 MB"),
        ("STORE on sdb", "/dev/sdb1", "exFAT, 0 MB; it has an image store"),
        ("exfat on Card (sdd)", "/dev/sdd2", "exFAT, 16 GB"),
        ("CAM on sde", "/dev/sde", "FAT, 8 GB"),
    ];
    assert_eq!(got, want.map(|(a, b, c)| (a.to_string(), b, c.to_string())));
    // The partition psboot was started from: said why, and none other left, said so.
    let f = Found { home: vec!["/dev/sdb1".into()], drives: found().drives[2..4].to_vec(), ..found() };
    assert_eq!(store_parts(&f, &i)[0].out, Some("psboot was started from it"));
    let mut k = Keys::default();
    assert_eq!(download(&mut k, &i, &f, "x", "x", false), None);
    assert_eq!(k.seen, ["tell No USB drive to save on: STORE on sdb: psboot was started from it"]);
    assert!(i.saved.lock().unwrap().is_empty());
}

#[test]
fn a_download_cancelled_or_failing() {
    for (cancel, script, last) in [
        (
            true,
            "echo ps5-install: layer 1; sleep 0.2; echo ps5-install: stopped: cancelled >&2; exit 1",
            "tell The download was stopped: What it saved so far is not offered.\nThe whole log: ",
        ),
        (
            false,
            "echo 'ps5-install: STORE has 10 MiB free, 900 MiB are needed' >&2; exit 1",
            "900 MiB are needed\nthe installer ended: exit status: 1\n\n\
         The whole log: ",
        ),
    ] {
        let i = StandIn { script: script.into(), stores: true, ..Default::default() };
        let mut k = Keys { cancel, stop: true, ..Keys::new(&[Some(1), Some(4), Some(1), Some(1), None, None]) };
        let o = flow(&mut k, &i, &looks(vec![found()]), Some("eth0"));
        assert_eq!(o, Outcome::Nothing);
        assert_eq!(*i.cancelled.lock().unwrap(), cancel);
        let seen = k.seen.join("\n");
        assert_eq!(seen.contains("confirm Stop the download?"), cancel, "{seen}");
        assert_eq!(seen.contains("show The download failed: "), !cancel, "{seen}");
        assert!(seen.contains(last), "{seen}");
    }
}

#[cfg(feature = "live")]
mod try_linux {
    use super::*;
    use crate::live::{Offer, Try, offers};
    use psboot_images::live::Description;

    fn ready(mut l: Layout, image: &str, digest: &str) -> Layout {
        l.live = Some(Description {
            image: image.into(),
            digest: digest.into(),
            kernel: "6.9".into(),
            squashfs: vec!["root.0.squashfs".into()],
            ..Description::default()
        });
        l
    }

    /// The screens of an install with the keys, and the images it booted to try.
    fn walk(keys: &[Option<usize>], i: &StandIn, f: Vec<Found>) -> (Keys, Vec<String>) {
        let mut k = Keys::new(keys);
        let mut booted = vec![];
        let mut boot = |t: &Try| {
            booted.push(format!("{} from {}", t.live.image, t.layout.dev));
            "no kexec here".to_string()
        };
        assert_eq!(
            crate::install::flow(&mut k, i, &looks(f), &|| Some("eth0".into()), Some(&mut boot)),
            Outcome::Nothing
        );
        assert!(i.started.lock().unwrap().is_empty());
        (k, booted)
    }

    #[test]
    fn ready_ones_without_an_installer() {
        let mut f = found();
        f.layouts[0] = ready(f.layouts[0].clone(), &format!("{O}bazzite:stable"), &d('a'));
        let mut booted = vec![];
        let mut boot = |t: &Try| {
            booted.push(t.layout.dev.clone());
            "no kexec here".to_string()
        };
        let mut k = Keys::new(&[Some(0), None]);
        crate::live::flow(&mut k, &looks(vec![f]), &mut boot);
        let list = "Try Linux [0]: ps5-bazzite stable | ghcr.io/o/ps5-bazzite:stable, on sdb";
        assert_eq!(
            k.seen,
            ["busy Looking for images", list, "tell Cannot try ps5-bazzite stable: no kexec here", list]
        );
        assert_eq!(booted, ["/dev/sdb1"]);
        let mut k = Keys::default();
        crate::live::flow(&mut k, &looks(vec![found()]), &mut |_| panic!("nothing to boot"));
        assert_eq!(
            k.seen.last().unwrap(),
            "tell No image to try: No image stored on a drive here has live files: its installer's store --live makes them."
        );
    }

    /// Without a store command only what is ready is tried; one stored under no name is only
    /// tried.
    #[test]
    fn beside_an_install() {
        let i = StandIn::default();
        let mut f = found();
        f.layouts[0] = ready(f.layouts[0].clone(), &format!("{O}bazzite:stable"), &d('a'));
        f.layouts.push(ready(stored("sda", &d('c'), ""), "quay.io/fedora/fedora-bootc:42", &d('c')));
        let (k, booted) = walk(&[Some(0), Some(4), None, Some(2), Some(1), None, None], &i, vec![f]);
        assert_eq!(
            booted,
            [format!("{O}bazzite:stable from /dev/sdb1"), "quay.io/fedora/fedora-bootc:42 from /dev/sda1".into()]
        );
        k.saw(&[
            "Which system? [0]: bazzite | ghcr.io/o/ps5-bazzite:stable, stored on sdb; bluefin | ghcr.io/o/ps5-bluefin:stable, from the network; fedora-bootc 42 | quay.io/fedora/fedora-bootc:42, on sda; Another image | ",
            "[Without installing] Try without installing | In memory, read from sdb; nothing is installed\n",
            "tell Cannot try bazzite: no kexec here",
            "tell Cannot try fedora-bootc 42: no kexec here",
            "step 3 (bluefin, )",
        ]);
        // bluefin is not ready.
        assert!(!k.seen.iter().rev().take(4).any(|l| l.contains("Try without installing")), "{:?}", k.seen);
    }

    #[test]
    fn made_ready_then_tried() {
        let i = StandIn { script: "echo ps5-install: live files made".into(), stores: true, ..Default::default() };
        let mut after = found();
        after.layouts[0] = ready(after.layouts[0].clone(), &format!("{O}bazzite:stable"), &d('a'));
        // bazzite stored on sdb without live files: made ready, on Back first; then booted, which fails here; Esc.
        let keys = [Some(0), Some(4), None, Some(4), Some(1), None, None];
        let (k, booted) = walk(&keys, &i, vec![found(), after]);
        assert_eq!(*i.saved.lock().unwrap(), [(format!("{O}bazzite:stable"), "/dev/sdb1".into(), true)]);
        assert_eq!(booted, [format!("{O}bazzite:stable from /dev/sdb1")]);
        k.saw(&[
            "Try without installing | In memory, once its live files are made on sdb\n",
            "Save on STORE on sdb? (bazzite's live files are saved in \
             psboot/images/ on STORE on sdb; nothing else on it changes.) [0]: Back | ; Make bazzite ready to try | ",
            "Where to install it? [4]",
            "Save on STORE on sdb?",
            "watch Making bazzite ready to try on STORE on sdb: ps5-install: live files made",
            "busy Looking for images",
            "tell Cannot try bazzite: no kexec here",
            "Where to install it? [4]",
            "Try without installing | In memory, read from sdb",
        ]);
    }

    #[test]
    fn downloaded_then_tried() {
        let i = StandIn { script: "echo ps5-install: stored".into(), stores: true, ..Default::default() };
        let mut after = found();
        after.layouts.push(ready(stored("sda", &d('b'), "bluefin"), &format!("{O}bluefin:stable"), &d('b')));
        // bluefin tried, on sda's FAT partition.
        let (k, booted) = walk(&[Some(1), Some(4), Some(0), Some(1), None, None], &i, vec![found(), after]);
        assert_eq!(*i.saved.lock().unwrap(), [(format!("{O}bluefin:stable"), "/dev/sda1".into(), true)]);
        assert_eq!(booted, [format!("{O}bluefin:stable from /dev/sda1")]);
        k.saw(&[
            "Try without installing | In memory, once it is downloaded to a USB drive; Download to a USB drive",
            "Save bluefin on [0]: ps5boot on SanDisk 3.2Gen1 (sda) | FAT, 0 MB; STORE on sdb",
            "Save on ps5boot on SanDisk 3.2Gen1 (sda)?",
            "watch Saving bluefin on ps5boot on SanDisk 3.2Gen1 (sda): ps5-install: stored",
            "tell Cannot try bluefin: no kexec here",
        ]);
    }

    /// An image stored on a drive the installer does not store on: tried once it is downloaded, with a network.
    #[test]
    fn no_download_without_a_network() {
        let i = StandIn { stores: true, ..Default::default() };
        let screens = |net: Option<&str>| {
            let mut k = Keys::new(&[Some(0), None, None]);
            let mut boot = |_: &Try| -> String { panic!("nothing to boot") };
            let look = || Found { layouts: vec![stored("sdx", &d('a'), "bazzite")], ..found() };
            crate::install::flow(&mut k, &i, &look, &|| net.map(String::from), Some(&mut boot));
            k.seen.join("\n")
        };
        assert!(screens(Some("eth0")).contains("Try without installing | In memory, once it is downloaded"));
        assert!(!screens(None).contains("Try without installing"));
    }

    #[test]
    fn a_store_that_fails_boots_nothing() {
        let i =
            StandIn { script: "echo 'ps5-install: no room' >&2; exit 1".into(), stores: true, ..Default::default() };
        let (k, booted) = walk(&[Some(1), Some(4), Some(1), Some(1), None, None], &i, vec![found()]);
        assert!(booted.is_empty());
        k.saw(&["show The download failed: ps5-install: no room", "Which system? [1]"]);
        // Cancelled.
        let i = StandIn { script: "sleep 0.2; exit 1".into(), stores: true, ..Default::default() };
        let mut k = Keys { cancel: true, stop: true, ..Keys::new(&[Some(0), Some(4), Some(1), None, None]) };
        let mut boot = |_: &Try| -> String { panic!("nothing to boot") };
        crate::install::flow(&mut k, &i, &looks(vec![found()]), &|| None, Some(&mut boot));
        assert!(*i.cancelled.lock().unwrap());
        k.saw(&["watch Making bazzite ready to try on STORE on sdb: Stop the download", "confirm Stop the download?"]);
        // A store on the partition psboot was started from is not made ready there.
        let f = Found { home: vec!["/dev/sdb1".into()], ..found() };
        assert!(!offers(&f, Some(&i), &two()).iter().any(|o| matches!(o, Offer::Make { .. })));
    }
}

const MIB: u64 = 1 << 20;

/// A drive with a GPT, 512-byte sectors: (first MiB, MiB after the last, type, GPT name) of each partition.
fn gpt_drive(name: &str, size: u64, usb: bool, parts: &[(u64, u64, &str, &str)]) -> Drive {
    let parts = parts
        .iter()
        .enumerate()
        .map(|(i, (from, to, kind, name))| Partition {
            n: i as u32 + 1,
            start: from * MIB,
            size: (to - from) * MIB,
            kind: kind.to_string(),
            name: name.to_string(),
            ..Default::default()
        })
        .collect();
    let usable = (34 * 512, size - 33 * 512);
    let table = Table::Gpt;
    Drive { name: name.into(), size, sector: 512, usb, table, usable, slots: 128, parts, ..Default::default() }
}

/// A Mac's SSD as the Asahi installer leaves it, 296 GiB free between its ESP and its recovery; a PC's disk with
/// 156 GiB free after its partitions; a USB drive with less than the least offered; a blank one.
fn free_drives() -> Vec<Drive> {
    use psboot_blk::free::{APFS, APPLE_ISC, APPLE_RECOVERY};
    let gib = 1u64 << 30;
    vec![
        gpt_drive(
            "nvme0n1",
            500 * gib,
            false,
            &[
                (1, 513, APPLE_ISC, "iBootSystemContainer"),
                (513, 200_000, APFS, "Container"),
                (200_000, 202_560, APFS, "Container"),
                (202_560, 203_060, gpt::ESP, "EFI"),
                (500 * 1024 - 5 * 1024, 500 * 1024 - 1, APPLE_RECOVERY, "RecoveryOSContainer"),
            ],
        ),
        gpt_drive("sda", 256 * gib, false, &[(1, 513, gpt::ESP, "esp"), (513, 100 * 1024, gpt::LINUX_DATA, "home")]),
        gpt_drive("sdb", 32 * gib, true, &[(1, 22 * 1024, gpt::LINUX_DATA, "data")]),
        drive("sdc", 64 * gib, true, "", &[]),
    ]
}

#[test]
fn free_space_where_it_can_be_used() {
    let drives = free_drives();
    let t = free::targets(&drives);
    let settings = |d: &str, b: u64| format!("target=free\ndrive={d}\ndrive_size={b}\n");
    let target =
        |d: &str, b: u64| Target { drive: d.into(), settings: settings(d, b), running: true, ..Target::default() };
    assert_eq!(t, [target("nvme0n1", 500 << 30), target("sda", 256 << 30)]);
    let mac = free::room_on(&drives[0]).unwrap();
    assert_eq!((mac.slot, mac.before, mac.after), (5, Some(4), Some(5)));
    assert_eq!(free::renumbered(&drives[0], 5, true), "Partition 5 (Apple recovery) becomes partition 6. ");
    assert_eq!(free::renumbered(&drives[1], 3, true), "");
    assert!(free::room_on(&drives[2]).unwrap().bytes(512) < free::MIN);
    // The slots the table has: none left.
    let full = Drive { slots: 2, ..drives[1].clone() };
    assert_eq!(free::room_on(&full).unwrap_err(), "all 2 slots of its table are used");
    let f = Found { drives: free_drives(), running: vec!["sda".into()], ..Found::default() };
    let i = StandIn { free: true, ..Default::default() };
    // psboot was started from it: free space is free all the same.
    let shown = targets(&f, &i);
    assert_eq!(shown.iter().map(|s| s.out.clone()).collect::<Vec<_>>(), [None, None]);
    assert_eq!(
        about(&shown[0]),
        "Drive, 537 GB: 319 GB free between partition 4 (EFI system) and partition 5 (Apple recovery)"
    );
    assert_eq!(about(&shown[1]), "Drive, 275 GB: 168 GB free after partition 2 (Linux)");
    let free = shown[1].room.unwrap().bytes(512);
    assert_eq!(free, (256 * 1024 - 100 * 1024 - 1) * MIB);
    assert_eq!(free::sizes(free), [Some(19), Some(28), Some(47), Some(56), Some(84), Some(112), Some(140), None]);
    assert_eq!(free::sizes(17 << 30), [None]);
    let round: Vec<String> = free::sizes(u64::MAX).into_iter().flatten().map(|g| size(g << 30)).collect();
    assert_eq!(
        round.join(", "),
        "20 GB, 30 GB, 50 GB, 60 GB, 90 GB, 120 GB, 150 GB, 200 GB, 250 GB, 350 GB, 500 GB, 700 GB, 1.0 TB, 1.5 TB, \
         2.0 TB, 3.0 TB, 4.0 TB, 6.0 TB, 8.0 TB"
    );
    // Labels: the repository's last part, another where a partition has it.
    let mut d = free_drives();
    assert_eq!(free::label("ghcr.io/ublue-os/bluefin.dx:stable", &d), "bluefindx");
    assert_eq!(free::label("quay.io/fedora/fedora-bootc:45", &d), "fedora-bootc");
    assert_eq!(free::label("Not a reference", &d), "linux");
    d[1].parts[1].name = "psboot:bluefindx".into();
    d[1].parts[0].label = "bluefindx-2".into();
    assert_eq!(free::label("ghcr.io/ublue-os/bluefin.dx:stable", &d), "bluefindx-3");
    assert_eq!(free::label("a-very-long-name", &d), "a-very-long");
    assert_eq!(free::label("almalinux-base", &d), "almalinux");
    assert_eq!(free::label("averyverylongname", &d), "averyverylon");
    d[1].parts[1].name = "psboot:a-very-long".into();
    assert_eq!(free::label("a-very-long-name", &d), "a-very-2");
    assert_eq!(free::settings("image=x\n".into(), "a", Some(64), None), Ok("image=x\nlabel=a\nsize_gib=64\n".into()));
    assert!(free::settings(String::new(), "a b", None, None).is_err());
    let esp = Some("/dev/nvme0n1p4");
    assert_eq!(free::settings(String::new(), "a", None, esp), Ok("label=a\nesp=/dev/nvme0n1p4\n".into()));
    assert!(free::settings(String::new(), "a", None, Some("nvme0n1p4")).is_err());
}

#[test]
fn an_install_in_free_space() {
    let i = StandIn { script: "echo psboot-install: done".into(), free: true, ..Default::default() };
    let f = Found { drives: free_drives(), ..Found::default() };
    // bluefin; sda, 60 GB; Esc on the check, then sda, all of it; xfs; the backend (none other: said why); install;
    // Back to the menu.
    let keys = [Some(1), at(1, 3), None, at(1, 7), Some(1), Some(1), Some(2), Some(4), Some(0)];
    let (o, k) = walk(&keys, &i, f);
    assert_eq!(o, Outcome::Boot);
    k.saw(&[
        "Where to install it? [0]: [nvme0n1, Drive, 537 GB] In its free space < All, 319 GB of 10 > | Nothing on the \
         drive is erased: a new partition between partition 4 (EFI system) and partition 5 (Apple recovery); [sda, \
         Drive, 275 GB] In its free space < All, 168 GB of 8 > | ",
        "Check before it starts (Nothing has been written yet. bluefin gets a new partition of 60 GB on sda, after \
         partition 2 (Linux). Nothing on the drive is erased.) [4]: ",
        "; bootc backend | The usual one, for any bootc image. No composefs here: psboot does not know the partition it \
         was started from; [sda, Drive, 275 GB] Drive | ",
        "; Install | ",
        "Where to install it? [1]: ",
        "In its free space < 60 GB of 8 >",
        "a new partition of 168 GB on sda",
        "File system < xfs",
        "tell bootc backend: No composefs here: psboot does not know the partition it was started from",
        "watch Installing bluefin on sda: psboot-install: done",
    ]);
    let started = i.started.lock().unwrap();
    assert_eq!(
        started[..],
        [(
            format!(
                "image={O}bluefin:stable\nfilesystem=xfs\nbackend=ostree\ntarget=free\ndrive=sda\n\
                 drive_size=274877906944\nlabel=ps5-bluefin\n"
            ),
            Some("eth0".into())
        )]
    );
}

/// A drive whose partition table a cut write left with a damaged copy: said in its line; picked, the repair is
/// offered and, once done, the install goes on. Back leaves it as it is.
#[test]
fn a_damaged_partition_table_is_repaired_first() {
    let damaged = Mutex::new(Some("sda".to_string()));
    let i = StandIn { script: "echo psboot-install: done".into(), free: true, damaged, ..Default::default() };
    let f = Found { drives: free_drives(), ..Found::default() };
    // bluefin; sda, Back on the repair; sda, repaired; install; Back to the menu.
    let keys = [1, 1, 0, 1, 1, 4, 0].map(Some);
    let (o, k) = walk(&keys, &i, f);
    assert_eq!(o, Outcome::Boot);
    assert_eq!(*i.repaired.lock().unwrap(), ["sda"]);
    k.saw(&[
        "[sda, Drive, 275 GB] In its free space < All, 168 GB of 8 > | Its partition table is repaired first. Nothing on",
        "Repair sda first? (The copy at its end is damaged: a write of it \
         was cut short. The damaged copy is written again from the whole one. ",
        "Where to install it? [1]",
        "Repair sda first? (",
        "watch Repairing the partition table of sda: psboot-install: done",
        "Check before it starts",
        "watch Installing bluefin on sda: psboot-install: done",
    ]);
}

/// The drive of an image's only store: its free space is offered, while erasing it is not, and the list says why.
#[test]
fn the_drive_of_the_images_only_store() {
    let only_on = |drives: Vec<Drive>, on: &str| Found {
        drives,
        layouts: vec![stored(on, &d('a'), "bazzite"), runtime(on, ARCH)],
        ..found()
    };
    let i = StandIn { free: true, ..Default::default() };
    let (_, k) = walk(&[Some(0)], &i, only_on(free_drives(), "sda"));
    k.saw(&["[sda, Drive, 275 GB] In its free space < All, 168 GB"]);
    let (_, k) = walk(&[Some(0)], &StandIn::default(), only_on(found().drives, "sdb"));
    k.saw(&["; sdb | USB drive, 64 GB: STORE. Not this one: bazzite is stored on it, and nowhere else (grey)"]);
}

fn guid(n: u32) -> String {
    format!("01234567-89ab-cdef-0123-4567890000{n:02x}")
}

/// `parts` with GUIDs, and these file systems.
fn formatted(mut d: Drive, fs: &[&str]) -> Drive {
    for (p, fs) in d.parts.iter_mut().zip(fs) {
        (p.uuid, p.fs) = (guid(p.n), fs.to_string());
    }
    d
}

/// The tool is downloaded and run with psboot's screen gone, the drives are read again, and what it made is picked:
/// the root, and /home, which is kept. Only the drive's Linux partitions are offered.
#[test]
fn a_drive_divided_by_hand() {
    let shared = Some(SharedEsp::default());
    let i =
        StandIn { script: "echo psboot-install: done".into(), free: true, hand: true, shared, ..Default::default() };
    let parts = [
        (1, 513, gpt::ESP, "esp"),
        (513, 60 * 1024, gpt::LINUX_DATA, "home"),
        (60 * 1024, 61 * 1024, gpt::LINUX_DATA, ""),
        (61 * 1024, 200 * 1024, gpt::LINUX_DATA, "psboot:bluefin"),
    ];
    let sda = |n: usize| formatted(gpt_drive("sda", 256 << 30, false, &parts[..n]), &["vfat", "btrfs", "", "ext4"]);
    let esp = Some("/dev/sda1".to_string());
    let found = |n| Found { drives: vec![sda(n)], esp: esp.clone(), ..Found::default() };
    // One btrfs on the second partition and another drive's.
    let mut after = found(4);
    after.drives[0].parts[1].shared = true;
    // bluefin; sda by hand; change them; the third partition is too small; the fourth; /home on the third is not
    // formatted; on the second; composefs; install; Back to the menu.
    let keys = [1, 1, 1, 1, 2, 2, 1, 2, 4, 0].map(Some);
    let (o, k) = walk_on(&keys, &i, vec![found(2), after]);
    k.saw(&[
        "; Partition by hand | Pick the partitions",
        "Partition for bluefin [0]: [sda, 275 GB] Partition 2 (home) | btrfs. All on it is erased; Change the partitions | In a",
        "watch Getting the partitioning tool: psboot-install: done",
        "leave",
        "busy Looking at the drives",
        "Partition for bluefin [2]: [sda, 275 GB] Partition 2 (home) | btrfs. Not this one: its file system is on other partitions \
         too, and would be lost (grey); Partition 3 | No file system psboot knows. Not this one: a system takes 17 GB at least (grey); Partition 4 (psboot:bluefin) | ext4.",
        "tell Not on partition 3: a system takes 17 GB at least",
        "/home [0]: In the system's partition | Default; Partition 2 (home) | btrfs. It keeps what is on it; \
         Partition 3 | No file system psboot knows. Not this one: /home takes ext4, btrfs or xfs (grey)",
        "tell No /home on partition 3",
        "Check before it starts (Nothing has been written yet. All on partition 4 (psboot:bluefin) of sda, 149 GB, is \
         erased. Partition 2 (home), 64 GB, is mounted on /home and keeps what is on it. Nothing else on the drive \
         changes. Then bluefin is installed.) [3]",
        "; Erase partition 4 and install | This cannot be undone",
        "bootc backend < composefs of 2 > | Newer; not every image works with it. Its boot files go on psboot's ESP, \
         /dev/sda1, beside psboot's",
    ]);
    assert_eq!(o, Outcome::Boot);
    assert_eq!(*i.divided.lock().unwrap(), ["the tool", "sda"]);
    let started = i.started.lock().unwrap();
    let want = format!(
        "target=part\ndrive=sda\ndrive_size={}\nroot_part={}\nhome_part={}\nlabel=ps5-bluefin\nesp=/dev/sda1\n",
        256u64 << 30,
        guid(4),
        guid(2)
    );
    assert!(started[0].0.ends_with(&want), "{}", started[0].0);
}

/// Without a network, partitions that are there may be picked and not changed; a drive with no room for another is
/// offered for them. Left after the tool ran, the menu reads the disks again.
#[test]
fn by_hand_without_the_tool() {
    let i = StandIn { free: true, hand: true, reasons: true, ..Default::default() };
    let drives =
        || vec![formatted(gpt_drive("sda", 32 << 30, false, &[(1, 30 << 10, gpt::LINUX_DATA, "old")]), &["xfs"])];
    let layouts = found().layouts;
    let f = Found { drives: drives(), layouts, ..Found::default() };
    let mut k = Keys::new(&[Some(0), Some(0), Some(1), None, None, None]);
    let o = flow(&mut k, &i, &looks(vec![f]), None);
    assert_eq!(o, Outcome::Nothing);
    k.saw(&[
        "Partition by hand | Only this way: ",
        "Partition for bazzite [0]: [sda, 34 GB] Partition 1 (old) | xfs. All on it is erased; Change the partitions | the tool \
         for it is downloaded, and there is no network (grey)",
        "tell The partitions cannot be changed here",
    ]);
    let i = StandIn { script: "exit 0".into(), ..i };
    let f = || Found { drives: drives(), ..Found::default() };
    let (o, _) = walk_on(&[Some(1), Some(0), Some(1), None, None, None], &i, vec![f(), f()]);
    assert_eq!(o, Outcome::Failed);
}

/// On a Mac: the confirmation says between which partitions it goes and which number changes.
#[test]
fn an_install_on_a_mac() {
    let i = StandIn { script: "echo psboot-install: done".into(), free: true, ..Default::default() };
    let f = Found { drives: free_drives(), ..Found::default() };
    // bluefin; the Mac's SSD, 60 GB; install; Back to the menu.
    let (o, k) = walk(&[Some(1), at(0, 3), Some(4), Some(0)], &i, f);
    assert_eq!(o, Outcome::Boot);
    k.saw(&["(Nothing has been written yet. bluefin gets a new partition of 60 GB on nvme0n1, between partition 4 \
             (EFI system) and partition 5 (Apple recovery). Partition 5 (Apple recovery) becomes partition 6. Nothing \
             on the drive is erased.) [4]"]);
}

/// composefs in free space: offered where psboot's ESP can take its boot files, which go there.
#[test]
fn composefs_beside_psboot() {
    let esp = Some("/dev/nvme0n1p4");
    let mut drives = free_drives();
    drives[0].parts[3].fs = "vfat".into();
    let why = |d: &Drive, esp: Option<&str>, s: SharedEsp| free::backends_on(d, esp, &|_| Ok(s.clone())).remove(1).1;
    let ok = SharedEsp::default();
    assert_eq!(why(&drives[0], esp, ok.clone()), None);
    assert_eq!(why(&drives[1], esp, ok.clone()).unwrap(), "psboot's ESP is on another drive");
    assert_eq!(why(&drives[0], Some("/dev/nvme0n1p3"), ok.clone()).unwrap(), "psboot's partition is not an ESP");
    let full = SharedEsp { entries: true, ..ok.clone() };
    assert!(why(&drives[0], esp, full).unwrap().ends_with("one composefs system per ESP"));
    let mut fat_less = free_drives();
    fat_less[0].parts[3].fs = "apfs".into();
    assert_eq!(why(&fat_less[0], esp, ok.clone()).unwrap(), "psboot's ESP is not FAT");

    let i = StandIn { script: "echo psboot-install: done".into(), free: true, shared: Some(ok), ..Default::default() };
    let f = Found { drives, esp: esp.map(String::from), ..Found::default() };
    // bluefin; the Mac's SSD, all of it; composefs; install; Back to the menu.
    let (o, k) = walk(&[1, 0, 2, 4, 0].map(Some), &i, f);
    assert_eq!(o, Outcome::Boot);
    k.saw(&[
        "bootc backend < ostree of 2 > | The usual one, for any bootc image",
        "bootc backend < composefs of 2 > | Newer; not every image works with it. Its boot files go on psboot's ESP, \
         /dev/nvme0n1p4, beside psboot's",
    ]);
    let started = i.started.lock().unwrap();
    assert!(started[0].0.contains("backend=composefs\n"), "{}", started[0].0);
    assert!(started[0].0.ends_with("label=ps5-bluefin\nesp=/dev/nvme0n1p4\n"), "{}", started[0].0);
}

/// psboot-install itself, as a Mac's psboot has it: the check says why composefs is not to be had where psboot's ESP
/// cannot take it (none of these ESPs is read).
#[test]
fn a_macs_installer_says_why_not_composefs() {
    let i = free::Free { images: two() };
    let mut not_fat = free_drives();
    not_fat[0].parts[3].fs = "apfs".into();
    for (esp, drives, why) in [
        (None, free_drives(), "psboot does not know the partition it was started from"),
        (Some("/dev/nvme0n1p4"), not_fat, "psboot's ESP is not FAT"),
        (Some("/dev/sda1"), free_drives(), "psboot's ESP is on another drive"),
    ] {
        let f = Found { drives, esp: esp.map(String::from), ..Found::default() };
        // bluefin; the Mac's SSD; Esc back to the systems, Esc.
        let mut k = Keys::new(&[Some(1), Some(0), None, None, None]);
        assert_eq!(flow(&mut k, &i, &looks(vec![f]), Some("eth0")), Outcome::Nothing);
        k.saw(&[&format!("bootc backend | The usual one, for any bootc image. No composefs here: {why}; ")]);
    }
}

/// What a drive's bar has: the partitions in their order, the free space, and what each way makes of them.
#[test]
fn a_drives_bar() {
    let d = free_drives();
    let says = |d: &Drive, c: Change| -> Vec<String> {
        bar(d, "Fedora", &c).iter().map(|p| if p.name.is_empty() { "-".into() } else { p.name.clone() }).collect()
    };
    let room = free::room_on(&d[0]).unwrap();
    assert_eq!(says(&d[0], Change::None), ["-", "macOS 209 GB", "-", "-", "Free 319 GB", "-"]);
    let new = says(&d[0], Change::New(room, 60 << 30));
    assert_eq!(new, ["-", "macOS 209 GB", "-", "-", "Fedora 64 GB", "Free 254 GB", "-"]);
    assert_eq!(says(&d[0], Change::New(room, room.bytes(512))), ["-", "macOS 209 GB", "-", "-", "Fedora 319 GB", "-"]);
    assert_eq!(says(&d[0], Change::All), ["Fedora 537 GB"]);
    assert_eq!(says(&d[1], Change::Part(2)), ["-", "Fedora 107 GB", "Free 168 GB"]);
    assert_eq!(says(&d[3], Change::None), ["Free 69 GB"]);
}

#[test]
fn removed_from_the_menu() {
    let i = StandIn { script: "echo psboot-install: deleted".into(), free: true, ..Default::default() };
    let mut d = free_drives();
    let fedora =
        Partition { n: 5, start: 203_060 * MIB, size: 64 << 30, name: "psboot:fedora".into(), ..Default::default() };
    let blue = Partition {
        n: 6,
        start: 300_000 * MIB,
        size: 32 << 30,
        name: "psboot:bluefin".into(),
        label: "blue".into(),
        ..Default::default()
    };
    d[0].parts[4].n = 7;
    d[0].parts.insert(4, blue);
    d[0].parts.insert(4, fedora);
    let look = |drives: Vec<Drive>| looks(vec![Found { drives, ..Found::default() }]);
    let system = |_: &Drive, p: &Partition| (p.n == 5).then(|| "Fedora Linux 42 (ostree:0)".to_string());
    // The first, not the table's last: Back on the confirmation, Back on the second, then deleted.
    let mut k = Keys::new(&[0, 0, 0, 0, 1, 0, 0, 1, 1].map(Some));
    let none = |parts: &[(&Drive, &Partition)]| vec![vec![]; parts.len()];
    assert_eq!(partition::partition_flow(&mut k, &i, &look(d.clone()), false, (&system, &none)), Outcome::Boot);
    assert_eq!(*i.removed.lock().unwrap(), [("nvme0n1".to_string(), 5, "psboot:fedora".to_string(), None)]);
    k.saw(&[
        "busy Looking at the drives",
        "Partition [0]: nvme0n1 | ",
        "nvme0n1 [0]: Remove fedora | Partition 5 of nvme0n1, 69 GB, Fedora Linux 42 (ostree:0); Remove blue | \
         Partition 6 of nvme0n1, 34 GB\n",
        "Remove fedora on nvme0n1? (Partition 5 of nvme0n1, 69 GB, \
         Fedora Linux 42 (ostree:0). All on it is erased. Partitions 6 to 7 become partitions 5 to 6. Nothing else \
         on the drive changes.) [0]: Back | ; Delete partition 5 of nvme0n1 | ",
        "nvme0n1 [0]",
        "Remove fedora on nvme0n1? (",
        "Delete partition 5 of nvme0n1 for good? (This cannot be undone.) [0]: Back | ; Delete it | ",
        "nvme0n1 [0]",
        "Remove fedora on nvme0n1? (",
        "Delete partition 5 of nvme0n1 for good? (",
        "watch Removing fedora on nvme0n1: psboot-install: deleted",
    ]);
    // A damaged copy of the drive's partition table: repaired first, once agreed to.
    *i.damaged.lock().unwrap() = Some("nvme0n1".into());
    let mut k = Keys::new(&[Some(0), Some(0), Some(0), Some(0), Some(1), Some(0), None, None]);
    assert_eq!(partition::partition_flow(&mut k, &i, &look(d.clone()), false, (&system, &none)), Outcome::Nothing);
    k.saw(&["nvme0n1 [0]", "Repair nvme0n1 first? (", "nvme0n1 [0]", "Repair nvme0n1 first? (", "watch Repairing"]);
    k.saw(&["watch Repairing", "Remove fedora on nvme0n1? ("]);
    assert_eq!((i.repaired.lock().unwrap().len(), i.removed.lock().unwrap().len()), (1, 1));
    // One that fails: the drives are read again.
    let failing = StandIn { script: "exit 1".into(), free: true, ..Default::default() };
    let mut k = Keys::new(&[0, 0, 1, 1].map(Some));
    assert_eq!(partition::partition_flow(&mut k, &failing, &look(d.clone()), false, (&system, &none)), Outcome::Failed);
    // None: said so.
    let mut k = Keys::default();
    partition::partition_flow(&mut k, &i, &look(free_drives()), false, (&system, &none));
    assert_eq!(k.seen[1], "tell No drive to partition: None of the drives here is one the installer divides.");
    assert_eq!(i.removed.lock().unwrap().len(), 1);
    // A composefs system: its entries on psboot's ESP, which go too, and which name it.
    let esp = Some("/dev/nvme0n1p4".to_string());
    let look = |drives: Vec<Drive>| looks(vec![Found { drives, esp: esp.clone(), ..Found::default() }]);
    let on_esp = |parts: &[(&Drive, &Partition)]| {
        let titles =
            |n| if n == 5 { vec!["Fedora Linux 43 (composefs)", "Fedora Linux 42 (composefs)"] } else { vec![] };
        parts.iter().map(|(_, p)| titles(p.n).into_iter().map(String::from).collect()).collect()
    };
    let unread = |_: &Drive, _: &Partition| None;
    let mut k = Keys::new(&[0, 0, 1, 1].map(Some));
    assert_eq!(partition::partition_flow(&mut k, &i, &look(d.clone()), false, (&unread, &on_esp)), Outcome::Boot);
    k.saw(&[
        "nvme0n1 [0]: Remove fedora | Partition 5 of nvme0n1, 69 GB, Fedora Linux 43 (composefs); Remove blue",
        "Remove fedora on nvme0n1? (Partition 5 of nvme0n1, 69 GB, Fedora Linux 43 (composefs). All on it is \
         erased. Its 2 boot entries on psboot's ESP go too, with the kernels only they name. Partitions 6 to 7",
    ]);
    let removed = i.removed.lock().unwrap();
    assert_eq!(removed[1], ("nvme0n1".to_string(), 5, "psboot:fedora".to_string(), esp.clone()));
    drop(removed);
    // A removal offers no stop: Cancel asks nothing and the removal goes on to its end.
    let mut k = Keys { cancel: true, stop: true, ..Keys::new(&[0, 0, 1, 1].map(Some)) };
    assert_eq!(partition::partition_flow(&mut k, &i, &look(d.clone()), false, (&unread, &on_esp)), Outcome::Boot);
    k.saw(&["watch Removing fedora on nvme0n1: cannot be stopped", "watch Removing fedora on nvme0n1: psboot-install"]);
    assert!(!k.seen.iter().any(|l| l.starts_with("confirm")), "{:?}", k.seen);
}

/// The partitioning tool, from Partition: the drive's screen again after it, and the menu reads the disks once left.
#[test]
fn a_drive_changed_from_the_menu() {
    let i = StandIn { script: "echo psboot-install: done".into(), free: true, hand: true, ..Default::default() };
    let f = || Found { drives: free_drives(), ..Found::default() };
    let none = |parts: &[(&Drive, &Partition)]| vec![vec![]; parts.len()];
    let mut k = Keys::new(&[Some(0), Some(0), None, None]);
    let looks_ = looks(vec![f(), f()]);
    assert_eq!(partition::partition_flow(&mut k, &i, &looks_, true, (&|_, _| None, &none)), Outcome::Failed);
    assert_eq!(*i.divided.lock().unwrap(), ["the tool", "nvme0n1"]);
    k.saw(&[
        "Partition [0]: nvme0n1 | ",
        "nvme0n1 [0]: Change the partitions | In a partitioning tool",
        "watch Getting the partitioning tool: psboot-install: done",
        "leave",
        "nvme0n1 [0]: Change the partitions",
        "Partition [0]",
    ]);
    // Without a network it is grey, and says why.
    let mut k = Keys::new(&[Some(0), Some(0), None, None]);
    assert_eq!(
        partition::partition_flow(&mut k, &i, &looks(vec![f()]), false, (&|_, _| None, &none)),
        Outcome::Nothing
    );
    k.saw(&["there is no network (grey)", "tell The partitions cannot be changed here"]);
}

/// What it does and how far, on the screen; its progress not in the log.
#[test]
fn steps_and_progress() {
    let log = Log::default();
    let lines = [
        "psboot-install: getting the installer runtime x",
        "psboot-install: step: Downloading the installer",
        "psboot-install: progress: 41.6% 5 of 12 MB · 1.2 MB/s",
        "method: making an ext4 file system on /dev/nvme0n1p5",
        "psboot-install: step: Downloading the image",
        "psboot-install: progress: 3 MB",
    ];
    let logged: Vec<bool> = lines.iter().map(|l| log.add(l)).collect();
    assert_eq!(logged, [true, true, false, true, true, false]);
    assert_eq!(log.now(), Now { step: "Downloading the image".into(), percent: None, detail: "3 MB".into() });
    assert_eq!(log.last(9), [lines[0], lines[1], lines[3], lines[4]]);
    log.add("psboot-install: progress: 7% 1 of 12 MB");
    log.add("psboot-install: step: Writing the boot files");
    assert_eq!(log.now(), Now { step: "Writing the boot files".into(), ..Now::default() });
    // Before it says: what the screen starts with.
    let i =
        StandIn { script: "echo x: step: Writing; echo x: progress: 50%; echo x: done".into(), ..Default::default() };
    let mut k = Keys { log: true, ..Default::default() };
    assert!(run_child(&mut k, &i, i.child().unwrap(), "Saving", Doing::Store));
    k.saw(&["show Saving: the log so far: x: step: Writing\nx: done", "watch Saving: x: step: Writing / x: done"]);
    assert_eq!(k.now, Some(Now { step: "Writing".into(), percent: Some(50.0), detail: String::new() }));
    assert_eq!(Doing::Store.first(), "Getting ready");
}

/// A process the child leaves behind with its pipes does not keep the screen up; bytes that are no UTF-8 are read.
#[test]
fn ends_when_the_child_does() {
    let script = "printf 'x: \\377 said\\n'; sleep 20 & echo x: done";
    let i = StandIn { script: script.into(), ..Default::default() };
    let mut k = Keys::default();
    let start = std::time::Instant::now();
    assert!(run_child(&mut k, &i, i.child().unwrap(), "Saving", Doing::Store));
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    k.saw(&["watch Saving: x: \u{fffd} said / x: done"]);
}

/// A warning the installer gives without failing is shown once it ended.
#[test]
fn a_warning_once_it_ended() {
    let i = StandIn { script: "echo 'x: warning: SELinux: no labels'; echo x: done".into(), ..Default::default() };
    let mut k = Keys::default();
    assert!(run_child(&mut k, &i, i.child().unwrap(), "Saving", Doing::Store));
    k.saw(&[
        "watch Saving: x: warning: SELinux: no labels / x: done",
        "tell The download is done, with a warning: SELinux: no labels",
    ]);
}

/// The drives it cannot use are listed grey after the others, each with why.
#[test]
fn drives_left_out_say_why() {
    let i = StandIn { free: true, reasons: true, stores: true, ..Default::default() };
    let f = Found { drives: free_drives(), ..Found::default() };
    // bluefin; the blank USB drive, which is told why not; Esc to the systems, Esc.
    let (o, k) = walk(&[Some(1), Some(3), None, None], &i, f);
    assert_eq!(o, Outcome::Nothing);
    k.saw(&[
        "Where to install it? [0]: [nvme0n1, Drive, 537 GB] In its free space",
        "; sdb | USB drive, 34 GB: data. Not this one: 11 GB free where a partition can go, and one takes 17 GB at least \
         (grey); sdc | USB drive, 69 GB: blank. Not this one: it has no partition table: the installer adds a \
         partition to a GPT and makes none (grey); [Without installing] Download to a USB drive",
        "tell Not on sdc: it has no partition table: the installer adds a partition to a GPT and makes none",
    ]);
}

#[test]
fn the_drive_psboot_was_loaded_from_and_its_directorys_are_kept() {
    let esp = (1, 513, gpt::ESP, "EFI");
    let drives = vec![
        gpt_drive("nvme0n1", 64 << 30, false, &[esp]),
        gpt_drive("sda", 64 << 30, true, &[esp]),
        gpt_drive("sdb", 64 << 30, true, &[]),
    ];
    let dir_on = |d: &str| d == "sda";
    assert_eq!(running(&drives, dir_on, Some("/dev/nvme0n1p1")), ["nvme0n1", "sda"]);
    assert_eq!(running(&drives, dir_on, None), ["sda"]);
}

#[test]
fn no_command_line_hint_without_one() {
    let last = ["x".to_string()];
    assert_eq!(failed(Doing::Install, &last, false), "x\n\nThe whole log: /tmp/psboot-install.log");
    assert_eq!(
        failed(Doing::Remove, &last, false),
        "x\n\nThe whole log: the kernel's, its lines that start \"removal: \""
    );
}
