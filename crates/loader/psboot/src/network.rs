//! Network boot, when asked for ([`asked_for`], or "Boot from network" opened): a wired link up by DHCP, then BLS
//! entries listed at psboot.url= (or a DHCP boot file that is a URL), else PXELINUX's configuration by TFTP, its
//! Linux entries made BLS entries.
use crate::{Opts, Picked, Place, Plugin, Root, Submenu, has_modules, load_modules, log, scratch, title, ui};
use psboot_core::disk;
use psboot_net as net;
use psboot_ui::Look;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::Duration;

const DIR: &str = scratch::NET;
/// What an address typed in the menu brought.
const TYPED: &str = scratch::NET_TYPED;
/// Where the entries are fetched to before they take DIR's place.
const FETCHING: &str = scratch::NET_FETCHING;
const HTTPS: &str = "https://";
// What psboot fetches itself; a plugin takes other URLs (https://).
const HTTP: &str = "http://";
const TFTP: &str = "tftp://";
/// How PXELINUX's entries are named.
const PXE: &str = "pxe-";
/// The Network menu, for its Address; the plugin files' items for their place `network` are in it too.
const MENU_ID: &str = "network";
const TITLE: &str = "Boot from network";
/// psboot.root= for the network's entries.
const SPEC: &str = "net";
const MENU: Place = Place::Menu(MENU_ID);
/// The URLs the Network menu takes.
const SCHEMES: [&str; 3] = [HTTPS, HTTP, TFTP];
/// How long a link and an address, then the roots, are waited for when the network is asked for; and the roots
/// when Wi-Fi started it and a cable is in.
const ASKED: Duration = Duration::from_secs(30);
const CABLE: Duration = Duration::from_secs(3);
/// How long the cables are looked for when the network is not asked for, for the icon.
const CABLES_WAIT: Duration = Duration::from_secs(10);
/// A list of entries.
const LIST_MAX: usize = 1 << 20;

/// The files a list pins (`sha256 <file> <hex>`), by their paths below it. They come with the list, so they make
/// no entry more trusted: whoever can change its files can change its pins.
type Pins = BTreeMap<PathBuf, [u8; 32]>;

/// Where a list came from, the URL its files are relative to and its pins; or why there is none.
type Fetched = Result<(String, String, Pins), String>;

struct State {
    url: Option<String>,
    /// [`asked_for`], or a Wi-Fi network was picked: the roots wait for it.
    asked: bool,
    /// It was started once.
    tried: bool,
    /// The entries, once fetched.
    done: Option<Receiver<Fetched>>,
    started: bool,
    /// Why it brought nothing the last time.
    failed: Option<String>,
    base: Option<String>,
    pins: Pins,
    /// The address typed in the menu, whether all of what it boots is fetched (a unified kernel image), its pins.
    typed: Option<(String, bool, Pins)>,
}

/// Where a root's entries came from.
struct Source {
    /// The URL their files are relative to.
    base: String,
    /// The user named it: psboot.url=, or typed in the menu.
    named: bool,
    /// Nothing more to fetch.
    whole: bool,
    pins: Pins,
}

/// The release's .psb file of a set.
pub(crate) fn psb(set: &str) -> String {
    format!("psboot-{}-{set}.psb", std::env::consts::ARCH)
}

fn look(name: &str) -> Look {
    Look::system("network", name, ui::accent::NETWORK)
}

/// Its state, and whether [`start`]'s thread is bringing the network up and fetching the entries.
pub struct Network(Mutex<State>, AtomicBool);

const NET_STATE: State = State {
    url: None,
    asked: false,
    tried: false,
    done: None,
    started: false,
    failed: None,
    base: None,
    pins: BTreeMap::new(),
    typed: None,
};

pub static NET: Network = Network(Mutex::new(NET_STATE), AtomicBool::new(false));

#[cfg_attr(not(feature = "wifi"), allow(dead_code))]
impl Network {
    /// Starts it now (Wi-Fi is connecting), if it has not started.
    pub fn bring_up(&self) {
        start(&mut self.0.lock().unwrap());
    }

    /// Starts it again if it gave up (a Wi-Fi network was just picked), and the roots it has already: the menu
    /// takes the rest as they come, without waiting.
    pub fn retry(&self) -> Vec<Root> {
        // The first look may find it gave up before.
        for _ in 0..2 {
            {
                let mut s = self.0.lock().unwrap();
                lost(&mut s);
                s.asked = true;
                start(&mut s);
            }
            let r = self.fetched(Duration::ZERO);
            if !r.is_empty() || self.0.lock().unwrap().started {
                return r;
            }
        }
        vec![]
    }

    fn source(&self, root: &Path) -> Option<Source> {
        let s = self.0.lock().unwrap();
        if root == Path::new(TYPED) {
            return s.typed.clone().map(|(base, whole, pins)| Source { base, named: true, whole, pins });
        }
        let base = s.base.clone().filter(|_| root == Path::new(DIR))?;
        Some(Source { base, named: s.url.is_some(), whole: false, pins: s.pins.clone() })
    }

    /// Asks for an address and fetches what is there: the root it makes, or what a plugin makes of one that is
    /// no URL of psboot's own.
    fn other(&self) -> Picked {
        let last = self.0.lock().unwrap().typed.as_ref().map(|t| t.0.clone()).unwrap_or_default();
        let note = "https:// or http://: a list of entries, or a unified kernel image; or one a plugin takes";
        log!("Address?");
        let Some(text) = ui::edit(title(), "Address", note, &last) else { return Picked::Nothing };
        let text = text.trim();
        if text.is_empty() {
            return Picked::Nothing;
        }
        if !SCHEMES.iter().any(|s| text.starts_with(s)) {
            #[cfg(feature = "plugins")]
            if let Some(p) = crate::plugins::address(text) {
                return p;
            }
            ui::tell(title(), "Nothing takes this address", &format!("A URL starts with {}", SCHEMES.join(", ")));
            return Picked::Nothing;
        }
        let busy = ui::busy(title(), &format!("Fetching {text}"), "");
        let got = typed(text);
        drop(busy);
        match got {
            Ok((whole, pins)) => {
                log!("network: entries from {text}");
                self.0.lock().unwrap().typed = Some((text.into(), whole, pins));
                Picked::Roots(disk::dir_root(Path::new(TYPED), origin(text), &look("Network")).into_iter().collect())
            }
            Err(e) => {
                log!("network: {e}");
                ui::tell(title(), "Nothing to boot there", &e);
                Picked::Nothing
            }
        }
    }

    /// Its root, when the entries are fetched within `wait`; a later look finds what is still on its way.
    fn fetched(&self, wait: Duration) -> Vec<Root> {
        let Some(rx) = self.0.lock().unwrap().done.take() else { return vec![] };
        match rx.recv_timeout(wait) {
            Ok(Ok((from, base, pins))) => {
                log!("network: entries from {from}");
                let mut s = self.0.lock().unwrap();
                (s.base, s.pins) = (Some(base), pins);
                drop(s);
                disk::dir_root(Path::new(DIR), "Network", &look("Network"))
                    .map(|r| Root { spec: SPEC.into(), ..r })
                    .into_iter()
                    .collect()
            }
            Ok(Err(e)) => {
                gave_up(&mut self.0.lock().unwrap(), e);
                vec![]
            }
            Err(_) => {
                self.0.lock().unwrap().done = Some(rx);
                vec![]
            }
        }
    }
}

impl Plugin for Network {
    fn name(&self) -> &'static str {
        "net"
    }

    fn options(&self) -> &'static [&'static str] {
        &["url"]
    }

    fn early(&self, o: &Opts) {
        let url = crate::signed_option("url");
        let wanted: Vec<String> = o.entry.iter().cloned().collect();
        let asked = asked_for(url.is_some(), o.root.as_deref(), started_from_network(), &wanted);
        let mut s = self.0.lock().unwrap();
        (s.url, s.asked) = (url, asked);
        if asked {
            start(&mut s);
        } else if !host_boots() {
            // The drivers and the links only, for the icon to show a cable.
            thread::spawn(|| {
                psboot_core::modules::wait_all();
                load_modules("net");
                net::cables(CABLES_WAIT);
            });
        }
    }

    /// psboot.root=net boots an entry from the network without waiting for disks.
    fn find_root(&self, o: &Opts) -> Option<PathBuf> {
        (o.root.as_deref() == Some(SPEC)).then(|| DIR.into())
    }

    /// The menu waits for them only when the network is asked for (the entries to boot are known now), and a
    /// moment when Wi-Fi started it and a cable is in.
    fn roots(&self) -> Vec<Root> {
        let (asked, started) = {
            let mut s = self.0.lock().unwrap();
            s.asked |= asked_for(false, None, false, &crate::bli::names());
            // A plugin on a disk may have brought the drivers.
            if s.asked && (!s.tried || has_modules("net")) {
                start(&mut s);
            }
            (s.asked, s.started)
        };
        let wait = match asked {
            true => ASKED,
            false if started && net::wired().is_some() => CABLE,
            false => Duration::ZERO,
        };
        self.fetched(wait)
    }

    /// What was still on its way then.
    fn late(&self) -> Vec<Root> {
        self.fetched(Duration::ZERO)
    }

    /// "Boot from network" in Advanced: with an address, or entries from before there was one; else where there
    /// are drivers for it, which opening it starts.
    fn submenu(&self) -> Option<Submenu> {
        let (from, started) = {
            let s = self.0.lock().unwrap();
            (s.base.clone().or(s.typed.clone().map(|t| t.0)), s.started)
        };
        let value = match (net::lease(), from) {
            (Some((_, l)), _) => l.ip.to_string(),
            (None, Some(from)) => origin(&from).into(),
            (None, None) if started => "Asking for an address".into(),
            (None, None) if has_modules("net") || net::wired().is_some() => "Not connected".into(),
            (None, None) => return None,
        };
        let look = look(TITLE);
        let root = "A server's entries, or an address".into();
        let item = ui::Item { title: TITLE.into(), root, value, look, ..Default::default() };
        Some(Submenu { id: MENU_ID, item })
    }

    fn note(&self) -> Option<String> {
        if host_boots() || net::configured() {
            return None;
        }
        let s = self.0.lock().unwrap();
        match (&s.done, &s.failed) {
            (Some(_), _) if net::lease().is_some() => Some("Looking for entries…".into()),
            (Some(_), _) => Some("Asking for an address…".into()),
            (None, Some(e)) => Some(format!("Nothing from the network: {e}")),
            (None, None) => None,
        }
    }

    fn behind(&self, root: &Root) -> bool {
        [DIR, TYPED].iter().any(|d| root.dev == Path::new(d))
    }

    fn untrusted(&self, root: &Root, n: usize) -> Option<String> {
        let url = root.entries.get(n).and_then(|e| e.uki_url.as_deref());
        let behind = self.behind(root);
        if host_boots() || (!behind && url.is_none()) {
            return None;
        }
        let uki = behind && root.entries.get(n).is_some_and(|ours| is_uki(&root.dev, &ours.id));
        let source = || self.source(&root.dev).map_or(("the network".into(), false), |s| (s.base, s.named));
        entry_doubt(behind.then(source), url, uki, crate::policy().locked)
    }

    fn fetch(&self, root: &Path, files: &[String]) -> Result<(), String> {
        let Some(from) = self.source(root).filter(|s| !s.whole) else { return Ok(()) };
        for f in files {
            let (f, to) = local(root, f)?;
            log!("network: {f}");
            fetch(&file_url(&from.base, f, from.pins.contains_key(&below(root, &to)))?, &to)?;
            pinned(&from.pins, root, f, &to)?;
        }
        Ok(())
    }

    /// Its icon: with a cable in, or when there is no Wi-Fi to show instead;
    /// also when it was started without drivers of its own (built in, as in a browser).
    fn items(&self, place: Place) -> Vec<ui::Item> {
        if place == MENU {
            // The menu opens: the network is asked for, again when it brought nothing.
            let mut s = self.0.lock().unwrap();
            look_if_failed(&mut s);
            if !s.started {
                s.asked = true;
                start(&mut s);
            }
            drop(s);
            let look = Look::system("edit", "Address", ui::accent::NETWORK);
            return vec![ui::Item {
                title: "Address".into(),
                root: "Type one to boot from".into(),
                look,
                ..Default::default()
            }];
        }
        {
            let s = self.0.lock().unwrap();
            if place != Place::Corner || !(s.started || s.base.is_some() || has_modules("net")) {
                return vec![];
            }
        }
        let wired = net::wired();
        #[cfg(feature = "wifi")]
        if wired.is_none() && crate::wifi::WIFI.running() {
            return vec![];
        }
        let ip = net::lease().filter(|(i, _)| Some(i) == wired.as_ref()).map(|(_, l)| l.ip.to_string());
        let started = self.0.lock().unwrap().started;
        let root = match (&wired, ip) {
            (Some(_), Some(ip)) => ip,
            (Some(i), None) if !started => format!("{i}: cable in"),
            (Some(i), None) => format!("{i}: no address yet"),
            (None, _) => "No cable".into(),
        };
        let look = Look::system("wired", "Wired network", ui::accent::NETWORK);
        vec![ui::Item {
            title: "Wired network".into(),
            root,
            look,
            tool: true,
            off: wired.is_none(),
            ..Default::default()
        }]
    }

    fn picked(&self, place: Place, _n: usize) -> Picked {
        if place == MENU {
            return self.other();
        }
        // Picked with a cable in, it is asked for.
        let begun = {
            let mut s = self.0.lock().unwrap();
            let begin = !s.started && net::wired().is_some();
            if begin {
                s.asked = true;
                start(&mut s);
            }
            begin
        };
        let s = if begun { "Asking for an address".into() } else { net::status() };
        ui::tell(title(), "Wired network", if s.is_empty() { "No cable" } else { &s });
        Picked::Nothing
    }
}

mod fetch;
mod trust;
mod up;
pub use fetch::fetch;
#[cfg(feature = "plugins")]
pub use fetch::get;
use fetch::{below, local, typed};
use trust::{entry_doubt, file_url, is_uki, origin, pinned};
#[cfg(any(feature = "install", feature = "live"))]
pub(crate) use up::ready_soon;
use up::{asked_for, gave_up, host_boots, look_if_failed, lost, start, started_from_network};

#[cfg(test)]
mod tests {
    use super::fetch::{fresh, https_needs, parse, pxe_id, uki_name};
    use super::trust::doubt;
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn asked_for_only_when_asked() {
        let none: [String; 0] = [];
        assert!(!asked_for(false, None, false, &none));
        assert!(!asked_for(false, Some("LABEL=root"), false, &["fedora*".into()]));
        assert!(asked_for(true, None, false, &none) && asked_for(false, Some("net"), false, &none));
        assert!(asked_for(false, None, true, &none));
        assert!(asked_for(false, None, false, &["fedora".into(), "pxe-linux".into()]));
    }

    #[test]
    fn files_stay_below() {
        let local = |f| local(Path::new(DIR), f);
        assert_eq!(local("/loader/entries/a.conf").unwrap().1, Path::new(DIR).join("loader/entries/a.conf"));
        assert!(local("../../usr/lib/psboot/plugins/x.so").is_err());
        assert!(local("a/../../x").is_err());
    }

    #[test]
    fn trust() {
        assert_eq!(origin("http://10.0.2.2:8088/a/entries.txt"), "http://10.0.2.2:8088");
        assert_eq!(origin("tftp://10.0.2.2/"), "tftp://10.0.2.2");
        assert_eq!(origin("https://boot.example"), "https://boot.example");
        // The user's own https server; a signed unified kernel image under Secure Boot, wherever it is from.
        assert_eq!(doubt("https://boot.example/list", true, false, true), None);
        assert_eq!(doubt("tftp://10.0.2.2/", false, true, true), None);
        // A server DHCP named, http and TFTP, and a unified kernel image nothing checks.
        assert!(doubt("https://boot.example/list", false, false, false).unwrap().contains("https://boot.example is"));
        assert!(doubt("http://10.0.2.2:8088/list", true, false, false).unwrap().contains("from http://10.0.2.2:8088:"));
        assert!(doubt("tftp://10.0.2.2/", false, true, false).is_some());
        assert!(doubt("tftp://10.0.2.2/", false, false, true).unwrap().ends_with("not its initrd or arguments."));
        // A uki-url decides for its entry: a disk's or a trusted list's names it as psboot.url= names a list.
        let list = |base: &str, named| Some((base.to_string(), named));
        assert_eq!(entry_doubt(None, None, false, false), None);
        assert_eq!(entry_doubt(None, Some("https://boot.example/a.efi"), true, false), None);
        let http = entry_doubt(None, Some("http://10.0.2.2/a.efi"), true, false);
        assert!(http.unwrap().contains("from http://10.0.2.2:"));
        assert_eq!(entry_doubt(None, Some("http://10.0.2.2/a.efi"), true, true), None);
        let https = list("https://boot.example/list", true);
        assert!(entry_doubt(https.clone(), Some("tftp://10.0.2.2/a.efi"), true, false).is_some());
        assert_eq!(entry_doubt(https, Some("https://other.example/a.efi"), true, false), None);
        let dhcp = entry_doubt(list("tftp://10.0.2.2/", false), Some("https://boot.example/a.efi"), true, false);
        assert!(dhcp.unwrap().contains("https://boot.example is"));
        // An https list's files are on https, or pinned.
        let base = "https://boot.example/p/list";
        assert_eq!(file_url(base, "e/a.conf", false).unwrap(), "https://boot.example/p/e/a.conf");
        assert_eq!(file_url(base, "https://other.example/k", false).unwrap(), "https://other.example/k");
        assert!(file_url(base, "http://boot.example/k", false).unwrap_err().contains("does not pin it"));
        assert!(file_url(base, "tftp://10.0.2.2/k", false).is_err());
        assert_eq!(file_url(base, "http://boot.example/k", true).unwrap(), "http://boot.example/k");
        assert_eq!(file_url("http://10.0.2.2/list", "tftp://10.0.2.2/k", false).unwrap(), "tftp://10.0.2.2/k");
        let state = State { started: true, ..NET_STATE };
        let n = Network(Mutex::new(state), AtomicBool::new(false));
        let root =
            |dev: &str| Root { dev: dev.into(), spec: String::new(), name: String::new(), entries: vec![], default: 0 };
        assert!(!n.behind(&root("/dev/vda1")) && n.untrusted(&root("/dev/vda1"), 0).is_none());
        n.0.lock().unwrap().base = Some("tftp://10.0.2.2/".into());
        assert!(n.behind(&root(DIR)) && n.untrusted(&root(DIR), 0).is_some());
        // An address typed in the menu is named as psboot.url= names one; one fetched whole has no more to fetch.
        n.0.lock().unwrap().typed = Some(("https://boot.example/a.efi".into(), true, Pins::new()));
        assert!(n.behind(&root(TYPED)) && n.untrusted(&root(TYPED), 0).is_none());
        assert_eq!(n.fetch(Path::new(TYPED), &["../a".into()]), Ok(()));
        assert!(n.fetch(Path::new(DIR), &["../a".into()]).is_err());
        n.0.lock().unwrap().typed = Some(("http://10.0.2.2/list".into(), false, Pins::new()));
        assert!(n.untrusted(&root(TYPED), 0).unwrap().contains("from http://10.0.2.2:"));
        assert_eq!(n.items(MENU).len(), 1);
        assert_eq!(uki_name("https://boot.example/a/fedora 43.efi?x=1"), "fedora43.efi");
        assert_eq!(uki_name("https://boot.example/"), "typed.efi");
        assert_eq!(uki_name("https://boot.example/.."), "typed.efi");
    }

    #[test]
    fn pins() {
        let dir = std::env::temp_dir().join(format!("psboot-pins-{}", std::process::id()));
        let sum = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"; // hello
        let list = format!("loader/entries/a.conf\n# sha256 x y\nsha256 /images/vmlinuz {sum}\n");
        let (files, pins) = parse(&list, &dir).unwrap();
        assert_eq!(files, ["loader/entries/a.conf"]);
        assert_eq!(pins.keys().collect::<Vec<_>>(), [Path::new("images/vmlinuz")]);
        for bad in [
            "sha256 a",
            "sha256 a 2cf2",
            &format!("sha256 a +{}", &sum[1..]),
            &format!("sha256 ../a {sum}"),
            &format!("sha256 a {sum} b"),
        ] {
            assert!(parse(bad, &dir).is_err(), "{bad}");
        }
        let to = dir.join("images/vmlinuz");
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(&to, "hello").unwrap();
        assert_eq!(pinned(&pins, &dir, "/images/vmlinuz", &to), Ok(()));
        assert_eq!(pinned(&pins, &dir, "other", &dir.join("other")), Ok(()), "not pinned");
        std::fs::write(&to, "hullo").unwrap();
        assert!(pinned(&pins, &dir, "/images/vmlinuz", &to).unwrap_err().contains("not what the list pins"));
        assert!(!to.exists(), "a file that is not what the list pins goes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn https_without_its_plugin() {
        let left = [("wifi.psb".to_string(), "x".to_string()), ("https.psb".into(), "not signed".into())];
        assert_eq!(https_needs("https.psb", &left), "https needs https.psb, which was left out: not signed");
        assert_eq!(https_needs("https.psb", &left[..1]), "https needs https.psb in psboot/plugins");
    }

    #[test]
    fn pxe_labels_that_meet_get_a_number() {
        let taken = ["pxe-a-b", "pxe-a-b-2"];
        assert_eq!(pxe_id("Fedora 43", 0, |_| false), "pxe-Fedora-43");
        assert_eq!(pxe_id("a-b", 1, |id| taken.contains(&id)), "pxe-a-b-1");
        assert_eq!(pxe_id("a b", 2, |id| taken.contains(&id)), "pxe-a-b-3");
        assert_eq!(pxe_id("", 0, |_| false), "pxe-");
    }

    #[test]
    fn a_fetch_takes_the_place_of_the_last_only_whole() {
        let d = std::env::temp_dir().join(format!("psboot-fresh-{}", std::process::id()));
        let (new, dir) = (d.join("new"), d.join("dir"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.conf"), "").unwrap();
        let half = fresh(&new, &dir, |n| {
            std::fs::write(n.join("half.conf"), "").unwrap();
            Err::<(), _>("cut".to_string())
        });
        assert_eq!(half, Err("cut".into()));
        assert!(dir.join("old.conf").exists() && !new.exists());
        fresh(&new, &dir, |n| std::fs::write(n.join("a.conf"), "").map_err(|e| e.to_string())).unwrap();
        assert!(dir.join("a.conf").exists() && !dir.join("old.conf").exists() && !new.exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn late_answer() {
        let (tx, rx) = channel();
        let state = State { done: Some(rx), started: true, ..NET_STATE };
        let n = Network(Mutex::new(state), AtomicBool::new(false));
        assert!(n.late().is_empty());
        assert!(n.0.lock().unwrap().done.is_some(), "still on its way");
        tx.send(Err("no network".into())).unwrap();
        assert!(n.late().is_empty());
        let s = n.0.lock().unwrap();
        assert!(!s.started && s.done.is_none(), "it gave up");
        assert_eq!(s.failed.as_deref(), Some("no network"));
    }

    #[test]
    fn a_failure_no_menu_took_is_seen_and_entries_are_kept() {
        let sent = |got: Option<Fetched>| {
            let (tx, rx) = channel();
            got.into_iter().for_each(|g| tx.send(g).unwrap());
            let mut s = State { done: Some(rx), started: true, ..NET_STATE };
            look_if_failed(&mut s);
            // The sender lives until here, as start's thread does.
            drop(tx);
            s
        };
        assert!(!sent(Some(Err("no network".into()))).started);
        let s = sent(None);
        assert!(s.started && s.done.is_some());
        let s = sent(Some(Ok(("a".into(), "b".into(), Pins::new()))));
        assert!(s.started && s.done.unwrap().try_recv().unwrap().is_ok());
    }
}
