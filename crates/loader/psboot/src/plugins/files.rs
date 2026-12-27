//! The shared objects as one built-in plugin: each hook goes to every one, and their answers become psboot's.
use super::objects::{Object, all, call, load};
use crate::{Boot, Picked, Place, Root, ui};
use psboot_core::{disk, firmware, home, modules};
#[cfg(feature = "net")]
use psboot_net::http;
use psboot_plugin::{self as abi, Answer, Hook, Item};
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

/// How long a fetch waits for the disks to be scanned ([`Files::scanned`]).
#[cfg(feature = "net")]
const SCAN_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

pub struct Files {
    /// A .psb came: its drivers and shared objects are to load; one that waited for [`modules::all`]: its shared
    /// objects.
    new: AtomicBool,
    late: AtomicBool,
    /// The devices of the roots of the last scan.
    devices: Mutex<Vec<PathBuf>>,
    /// The shared objects loaded, in the order they started.
    pub(super) objects: Mutex<Vec<Object>>,
    /// The one whose start runs: it is among `objects` only after.
    pub(super) starting: Mutex<Option<String>>,
    /// Shared objects that are no plugin for this psboot, and those of them made for another version of it.
    pub(super) refused: Mutex<Vec<String>>,
    pub(super) others: Mutex<Vec<String>>,
    /// The disks are scanned: every .psb's plugins are loaded. And what says so to who waits.
    scanned: Mutex<bool>,
    scan_ended: Condvar,
    /// The items shown last, by place: their plugin and id.
    shown: Mutex<Vec<(Place, usize, String)>>,
    /// Where plugins' file systems are mounted, and the image file of each that is one.
    pub(super) mounted: Mutex<Vec<(String, Option<PathBuf>)>>,
}

pub static FILES: Files = Files {
    new: AtomicBool::new(false),
    late: AtomicBool::new(false),
    devices: Mutex::new(vec![]),
    objects: Mutex::new(vec![]),
    starting: Mutex::new(None),
    refused: Mutex::new(vec![]),
    others: Mutex::new(vec![]),
    scanned: Mutex::new(false),
    scan_ended: Condvar::new(),
    shown: Mutex::new(vec![]),
    mounted: Mutex::new(vec![]),
};

/// The .psb files a boot without a menu needs nothing of, now that something else is wanted: their drivers are there
/// for [`modules::all`], and ask for their firmware as they load.
fn rest() {
    // Who comes second is to find `late` set.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if !psboot_psb::rest().is_empty() {
        // Also for an entry whose files the network is to fetch, whose root is mounted: until [`Files::stop`].
        firmware::again();
        firmware::from(&FILES.devices.lock().unwrap());
        FILES.late.store(true, Ordering::Relaxed);
    }
}

impl crate::Plugin for Files {
    fn name(&self) -> &'static str {
        "plugins"
    }

    fn has_modules(&self, group: &str) -> bool {
        psboot_psb::has(group)
    }

    /// The ones no device asks for, such as Bluetooth HID.
    fn load_modules(&self, group: &str) -> Vec<String> {
        modules::modprobe(&psboot_psb::modules(group));
        vec![]
    }

    fn early(&self, _o: &crate::Opts) {
        modules::before_all(rest);
        load();
    }

    fn scanning(&self, dev: &Path, root: &Path) {
        let dirs: Vec<PathBuf> = home::on(dev, root).map(|d| root.join(d)).into_iter().collect();
        if !psboot_psb::load(&dirs, modules::disks_only()).is_empty() {
            self.new.store(true, Ordering::Relaxed);
        }
        let (dev, root) = (dev.display().to_string(), root.display().to_string());
        all(|| Hook::Scanning { dev: dev.clone(), root: root.clone() });
    }

    fn scanned(&self, roots: &[Root]) {
        let devices: Vec<PathBuf> = roots.iter().map(|r| r.dev.clone()).collect();
        self.devices.lock().unwrap().clone_from(&devices);
        let disks_only = modules::disks_only();
        // Those left to wait while another thread had all drivers loaded.
        if !disks_only {
            rest();
        }
        let (new, late) = (self.new.swap(false, Ordering::Relaxed), self.late.swap(false, Ordering::Relaxed));
        if new || late {
            // Drivers from a .psb (Wi-Fi's) ask for their firmware as they load.
            firmware::from(&devices);
            // Else with the others', once those load.
            if !disks_only {
                modules::coldplug();
            }
            load();
        }
        all(|| Hook::Scanned(roots.iter().map(info).collect()));
        *self.scanned.lock().unwrap() = true;
        self.scan_ended.notify_all();
    }

    fn roots(&self) -> Vec<Root> {
        all(|| Hook::Roots).into_iter().flat_map(|(_, a)| roots(a)).collect()
    }

    fn arguments(&self, roots: &[Root]) -> Vec<String> {
        let words = all(|| Hook::Arguments(roots.iter().map(info).collect())).into_iter();
        words.flat_map(|(_, a)| if let Answer::Words(w) = a { w } else { vec![] }).collect()
    }

    fn start(&self) {
        all(|| Hook::Start);
    }

    fn items(&self, place: Place) -> Vec<ui::Item> {
        let answers = all(|| Hook::Items(abi_place(place)));
        let mut shown = self.shown.lock().unwrap();
        shown.retain(|s| s.0 != place);
        let mut list = vec![];
        for (k, a) in answers {
            for i in if let Answer::Items(i) = a { i } else { vec![] } {
                list.push(ui_item(&i));
                shown.push((place, k, i.id));
            }
        }
        list
    }

    /// Shows what the plugin asks for until it returns, boots what it hands over.
    fn picked(&self, place: Place, n: usize) -> Picked {
        let Some((_, k, id)) = self.shown.lock().unwrap().iter().filter(|s| s.0 == place).nth(n).cloned() else {
            return Picked::Nothing;
        };
        brought(call(k, true, Hook::Picked(abi_place(place), id))).unwrap_or(Picked::Nothing)
    }

    fn prepare(&self, b: &mut Boot) {
        let n = self.objects.lock().unwrap().len();
        for k in 0..n {
            let given = abi::Boot {
                dev: b.dev.display().to_string(),
                spec: b.spec.clone(),
                id: b.id.clone(),
                title: b.title.clone(),
                kernel: b.kernel.display().to_string(),
                initrd: b.initrd.display().to_string(),
                options: b.options.clone(),
                extra: b.extra.clone(),
            };
            if let Answer::Boot(c) = call(k, false, Hook::Prepare(given)) {
                (b.kernel, b.initrd, b.options, b.extra) = (c.kernel.into(), c.initrd.into(), c.options, c.extra);
            }
        }
    }

    /// Unmounts what plugins mounted, and where their firmware is from.
    fn stop(&self) {
        all(|| Hook::Stop);
        firmware::release();
        let Ok(mut mounted) = self.mounted.lock() else { return };
        for (at, _) in mounted.drain(..).rev() {
            if let Ok(c) = CString::new(at) {
                disk::umount(&c);
            }
        }
    }

    fn kexec(&self) {
        all(|| Hook::Kexec);
    }
}

/// `url` into `to` by the plugin that takes it, `max` bytes at most: its size, None when none does. Waits for the
/// plugins of .psb files first.
#[cfg(feature = "net")]
pub fn get(url: &str, to: &Path, max: u64, headers: &[String]) -> Option<std::io::Result<u64>> {
    use std::io::Error;
    drop(FILES.scan_ended.wait_timeout_while(FILES.scanned.lock().unwrap(), SCAN_WAIT, |scanned| !*scanned));
    if FILES.late.swap(false, Ordering::Relaxed) {
        load();
    }
    let n = FILES.objects.lock().unwrap().len();
    (0..n).find_map(|k| {
        let to = to.display().to_string();
        match call(k, false, Hook::Get { url: url.into(), to, max, headers: headers.to_vec() }) {
            Answer::Size(n) => Some(Ok(n)),
            Answer::Error(e) => Some(Err(Error::other(e))),
            Answer::Status(s) => Some(Err(Error::other(http::Status { code: s.code, authenticate: s.authenticate }))),
            _ => None,
        }
    })
}

/// An address typed in the Network menu that is no URL psboot fetches itself, for the first plugin that takes
/// it (`{"address":…}`): None when none does, else what picking it brought.
#[cfg_attr(not(feature = "net"), allow(dead_code))]
pub fn address(text: &str) -> Option<Picked> {
    let n = FILES.objects.lock().unwrap().len();
    (0..n).find_map(|k| brought(call(k, true, Hook::Address(text.into()))))
}

/// What a plugin did; None: nothing, what was asked is not its own.
fn brought(a: Answer) -> Option<Picked> {
    match a {
        Answer::Done => Some(Picked::Nothing),
        Answer::Roots(_) => Some(Picked::Roots(roots(a))),
        Answer::Rescan => Some(Picked::Rescan),
        _ => None,
    }
}

fn abi_place(p: Place) -> abi::Place {
    match p {
        Place::Entries => abi::Place::Entries,
        Place::Advanced => abi::Place::Advanced,
        Place::Corner => abi::Place::Corner,
        Place::Power => abi::Place::Power,
        Place::Menu(id) => abi::Place::Menu(id.into()),
    }
}

fn info(r: &Root) -> abi::Root {
    abi::Root { dev: r.dev.display().to_string(), spec: r.spec.clone(), name: r.name.clone(), icon: String::new() }
}

/// The roots a plugin added: directories of BLS entries.
fn roots(a: Answer) -> Vec<Root> {
    let Answer::Roots(list) = a else { return vec![] };
    let root = |r: abi::Root| {
        let icon = if r.icon.is_empty() { "disk" } else { &r.icon };
        let found = disk::dir_root(Path::new(&r.dev), &r.name, &ui::Look::system(icon, &r.name, ui::accent::DEVICE));
        found.map(|f| if r.spec.is_empty() { f } else { Root { spec: r.spec.clone(), ..f } })
    };
    list.into_iter().filter_map(root).collect()
}

pub(super) fn ui_item(i: &Item) -> ui::Item {
    let icon = if i.icon.is_empty() { "file" } else { &i.icon };
    ui::Item {
        title: i.title.clone(),
        root: i.sub.clone(),
        value: i.value.clone(),
        look: ui::Look::system(icon, &i.title, ui::accent::DEVICE),
        off: i.off,
        role: match i.role {
            abi::Role::Restart => ui::Role::Restart,
            abi::Role::Firmware => ui::Role::Firmware,
            abi::Role::PowerOff => ui::Role::PowerOff,
            abi::Role::Shell => ui::Role::Shell,
            _ => ui::Role::None,
        },
        os: match i.os {
            abi::Os::Linux => ui::Os::Linux,
            abi::Os::Windows => ui::Os::Windows,
            abi::Os::MacOs => ui::Os::MacOs,
            _ => ui::Os::None,
        },
        // One that systemd-boot has too, by its name there.
        id: Some(&i.id).filter(|id| id.starts_with("auto-")).cloned().unwrap_or_default(),
        ..Default::default()
    }
}
