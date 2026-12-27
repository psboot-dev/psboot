//! Wi-Fi for network boot: wpa_supplicant on each wireless interface, with the networks handed over
//! ([`crate::connection`]) or one picked in the menu, which is not kept.
use crate::connection::texts;
use crate::{Picked, Place, Plugin, Root, has_modules, log, network, policy, scratch, ui};
use psboot_json::Json;
use psboot_net::wpa;
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, Once, OnceLock};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

const SUPPLICANT: &str = "/usr/sbin/wpa_supplicant";
const CTRL: &str = "/run/wpa_supplicant";
/// wpa_supplicant's replies and events.
const REPLY_MAX: usize = 64 << 10;
const EVENT_MAX: usize = 4096;
const ASK_WAIT: Duration = Duration::from_secs(3);
const CONNECT_WAIT: Duration = Duration::from_secs(20);
const SCAN_WAIT: Duration = Duration::from_secs(10);
/// For what a scan found, asked again and again while the network is waited for.
const SCANNED_WAIT: Duration = Duration::from_millis(500);
/// How often the menu of networks looks again, and the most it shows.
const SCAN_EACH: Duration = Duration::from_secs(10);
const SHOWN: usize = 30;
/// The bytes of a network's name.
const SSID_MAX: usize = 32;
/// Its title, and that of the screens it asks on.
const TITLE: &str = "Wi-Fi";
/// For a wireless interface, after the disks are scanned: its driver may be in a plugin.
const LINK_WAIT: Duration = Duration::from_secs(3);
/// For wpa_supplicant's control socket, once it started.
const SOCKET_WAIT: Duration = Duration::from_secs(5);

/// A network: its SSID, and a passphrase or a 64-digit hex key (none: open).
#[derive(Debug, PartialEq, Clone)]
pub struct Known {
    ssid: Vec<u8>,
    psk: Option<String>,
}

/// wpa_supplicant on an interface.
struct Run {
    link: String,
    child: Child,
    /// Its control socket once it has made one, kept for what the menu asks each second.
    ctrl: Option<Ctrl>,
    /// Its last STATUS.
    status: String,
}

impl Run {
    /// The network it is connected to: as it says now, or as it last said when it is slow to.
    fn on(&mut self) -> Option<Vec<u8>> {
        if let Some(c) = &self.ctrl {
            c.refresh("STATUS", &mut self.status);
        }
        connected(&self.status)
    }
}

pub struct Wifi {
    running: Mutex<Vec<Run>>,
    /// Held while a thread looks for the interfaces and starts it.
    starting: Mutex<()>,
    /// The threads that wait for the drivers or for `starting`, or start it.
    threads: AtomicUsize,
    /// [`Plugin::stop`] ran: what starts after it is stopped too.
    stopped: AtomicBool,
}

pub static WIFI: Wifi = Wifi {
    running: Mutex::new(vec![]),
    starting: Mutex::new(()),
    threads: AtomicUsize::new(0),
    stopped: AtomicBool::new(false),
};

/// The networks in a connection.json: `{"networks": [{"ssid": .., "psk": ..}]}` (no psk: open).
fn known(text: &str) -> Vec<Known> {
    let Some(j) = Json::parse(text) else { return vec![] };
    let net = |n: &Json| Some(Known { ssid: n.str("ssid")?.as_bytes().to_vec(), psk: n.str("psk").map(String::from) });
    j.list("networks").iter().filter_map(net).collect()
}

/// The networks handed over, each once.
fn handed() -> Vec<Known> {
    let mut v: Vec<Known> = vec![];
    for k in texts().iter().flat_map(|t| known(t)) {
        if !v.iter().any(|x| x.ssid == k.ssid) {
            v.push(k);
        }
    }
    v
}

/// Whether one of the PCI devices in `dir` is a Wi-Fi card, as its class says: there is no driver to ask.
fn card(dir: &Path) -> bool {
    let class = |d: fs::DirEntry| fs::read_to_string(d.path().join("class")).unwrap_or_default();
    fs::read_dir(dir).into_iter().flatten().flatten().any(|d| class(d).starts_with("0x0280"))
}

/// For the menu and the log: that the plugin is missing, where there are networks to join or a Wi-Fi card.
pub fn note() -> Option<String> {
    static CARD: OnceLock<bool> = OnceLock::new();
    let card = || *CARD.get_or_init(|| card(Path::new("/sys/bus/pci/devices")));
    if has_modules("wifi") || !(card() || !psboot_net::wireless().is_empty() || !handed().is_empty()) {
        return None;
    }
    let signed = if policy().locked { ", signed" } else { "" };
    Some(format!("Wi-Fi needs {} in psboot/plugins{signed}", network::psb("wifi")))
}

/// wpa_supplicant's configuration for them; one it cannot take is left out.
fn conf(known: &[Known]) -> String {
    let mut s = format!("ctrl_interface={CTRL}\n");
    for k in known {
        match wpa::network(&k.ssid, k.psk.as_deref()) {
            Ok(n) => s += &n,
            Err(e) => log!("Wi-Fi: {}: {e}", name(&k.ssid)),
        }
    }
    s
}

/// wpa_supplicant's control socket for an interface.
struct Ctrl(UnixDatagram, PathBuf);

impl Ctrl {
    fn open(i: &str) -> io::Result<Ctrl> {
        static N: AtomicU32 = AtomicU32::new(0);
        let me = PathBuf::from(format!("{}{}", scratch::WPA_CLIENT, N.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_file(&me);
        let c = Ctrl(UnixDatagram::bind(&me)?, me);
        c.0.connect(Path::new(CTRL).join(i))?;
        Ok(c)
    }

    /// A command's reply, of `max` bytes at most, within `wait`; a late reply to the command before is dropped.
    fn reply(&self, cmd: &str, max: usize, wait: Duration) -> io::Result<String> {
        let mut b = vec![0; max];
        self.drain();
        self.0.set_write_timeout(Some(wait))?;
        self.0.set_read_timeout(Some(wait))?;
        let n = self.0.send(cmd.as_bytes()).and_then(|_| self.0.recv(&mut b))?;
        Ok(String::from_utf8_lossy(&b[..n]).into_owned())
    }

    /// A command's reply; empty when there is none.
    fn ask(&self, cmd: &str) -> String {
        self.reply(cmd, REPLY_MAX, ASK_WAIT).unwrap_or_default()
    }

    /// A command's reply for the menu, which asks each second and does not wait for it: `last` stays when
    /// the reply is slow, and is empty when wpa_supplicant is not there.
    fn refresh(&self, cmd: &str, last: &mut String) {
        match self.reply(cmd, EVENT_MAX, Duration::from_millis(100)) {
            Ok(r) => *last = r,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(_) => last.clear(),
        }
    }

    /// The first event with one of `want` in it, within `wait`; after ATTACH.
    fn wait(&self, want: &[&str], wait: Duration) -> Option<String> {
        let end = Instant::now() + wait;
        let mut b = vec![0; EVENT_MAX];
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || self.0.set_read_timeout(Some(left)).is_err() {
                return None;
            }
            let n = self.0.recv(&mut b).ok()?;
            let e = String::from_utf8_lossy(&b[..n]);
            if want.iter().any(|w| e.contains(w)) {
                return Some(e.into_owned());
            }
        }
    }

    /// Drops the events and replies so far.
    fn drain(&self) {
        let mut b = vec![0; EVENT_MAX];
        let _ = self.0.set_nonblocking(true);
        while self.0.recv(&mut b).is_ok() {}
        let _ = self.0.set_nonblocking(false);
    }

    /// The id of the network it has for `ssid`.
    fn listed(&self, ssid: &[u8]) -> Option<String> {
        self.ask("LIST_NETWORKS").lines().skip(1).find_map(|l| {
            let mut f = l.split('\t');
            let id = f.next()?;
            (unescape(f.next()?) == ssid).then(|| id.to_string())
        })
    }

    fn set(&self, id: &str, k: &str, v: &str) -> bool {
        self.ask(&format!("SET_NETWORK {id} {k} {v}")).starts_with("OK")
    }
}

impl Drop for Ctrl {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.1);
    }
}

/// The network a STATUS says it is connected to.
fn connected(status: &str) -> Option<Vec<u8>> {
    let get = |k: &str| status.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
    (get("wpa_state") == Some("COMPLETED")).then(|| unescape(get("ssid").unwrap_or_default()))
}

/// Whether a STATUS says it found a network and is joining it, or has.
fn joining(status: &str) -> bool {
    let state = status.lines().find_map(|l| l.strip_prefix("wpa_state=")).unwrap_or_default();
    ["AUTHENTICATING", "ASSOCIATING", "ASSOCIATED", "4WAY_HANDSHAKE", "GROUP_HANDSHAKE", "COMPLETED"].contains(&state)
}

/// Whether SCAN_RESULTS has one of `known`, or nothing yet: a scan may take [`SCAN_WAIT`].
fn in_range(results: &str, known: &[Known], waited: Duration) -> bool {
    let found = seen(results);
    match found.is_empty() {
        true => !known.is_empty() && waited < SCAN_WAIT,
        false => found.iter().any(|s| known.iter().any(|k| k.ssid == s.ssid)),
    }
}

/// An SSID as wpa_supplicant prints it: \\, \", \e, \n, \r, \t and \xNN escaped.
fn unescape(s: &str) -> Vec<u8> {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    let hex = |i: usize| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            match (b[i], hex(i)) {
                (b'x', Some(v)) => {
                    out.push(v);
                    i += 2;
                }
                (b'e', _) => out.push(0x1b),
                (b'n', _) => out.push(b'\n'),
                (b'r', _) => out.push(b'\r'),
                (b't', _) => out.push(b'\t'),
                (c, _) => out.push(c),
            }
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    out
}

/// How a network is joined: with no passphrase, or with one.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Kind {
    Open,
    /// WPA without WPA2, or a network typed in, which could be any of the three.
    Wpa,
    Wpa2,
    Wpa3,
}

impl Kind {
    fn of(flags: &str) -> Option<Kind> {
        Some(match flags {
            f if f.contains("SAE") => Kind::Wpa3,
            f if f.contains("PSK") && (f.contains("WPA2") || f.contains("RSN")) => Kind::Wpa2,
            f if f.contains("PSK") => Kind::Wpa,
            f if ["WPA", "RSN", "WEP", "OWE"].iter().any(|k| f.contains(k)) => return None,
            _ => Kind::Open,
        })
    }
}

/// A network a scan found, or one typed in.
#[derive(Debug, PartialEq, Clone)]
struct Seen {
    ssid: Vec<u8>,
    signal: i32,
    kind: Kind,
    hidden: bool,
}

/// SCAN_RESULTS: the networks it can join, the strongest first, each once.
fn seen(results: &str) -> Vec<Seen> {
    let mut v: Vec<Seen> = results
        .lines()
        .skip(1)
        .filter_map(|l| {
            let [_, _, signal, flags, ssid] = l.splitn(5, '\t').collect::<Vec<_>>()[..] else { return None };
            let kind = Kind::of(flags)?;
            Some(Seen { ssid: unescape(ssid), signal: signal.parse().unwrap_or(-100), kind, hidden: false })
        })
        .filter(|s| !s.ssid.is_empty() && !s.ssid.contains(&0))
        .collect();
    v.sort_by_key(|s| -s.signal);
    let mut had = vec![];
    v.retain(|s| {
        !had.contains(&s.ssid) && {
            had.push(s.ssid.clone());
            true
        }
    });
    v
}

/// For the screen and the console: no control characters.
fn name(ssid: &[u8]) -> String {
    String::from_utf8_lossy(ssid).chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

impl Wifi {
    /// The network interface `link` is connected to.
    fn on(&self, link: &str) -> Option<Vec<u8>> {
        self.running.lock().unwrap().iter_mut().find(|r| r.link == link)?.on()
    }

    /// Whether it runs on some interface, and answers there.
    pub fn running(&self) -> bool {
        self.first().is_some()
    }

    /// The interface the menu's picks go to.
    fn first(&self) -> Option<String> {
        self.running.lock().unwrap().iter().find(|r| r.ctrl.is_some()).map(|r| r.link.clone())
    }

    /// Whether it may still join a network handed over.
    pub fn coming(&self) -> bool {
        let up = self.threads.load(Ordering::Relaxed) > 0 || !self.running.lock().unwrap().is_empty();
        up && !handed().is_empty()
    }

    /// Whether it is joining a network, or may soon join one handed over, `waited` for so long.
    pub fn near(&self, waited: Duration) -> bool {
        if self.threads.load(Ordering::Relaxed) > 0 {
            return self.coming();
        }
        let known = handed();
        self.running.lock().unwrap().iter_mut().any(|r| {
            r.on();
            let found = |c: &Ctrl| c.reply("SCAN_RESULTS", REPLY_MAX, SCANNED_WAIT).unwrap_or_default();
            joining(&r.status) || in_range(&r.ctrl.as_ref().map(found).unwrap_or_default(), &known, waited)
        })
    }

    /// Starts wpa_supplicant on each wireless interface, with the networks handed over.
    fn start(&self) {
        if !Path::new(SUPPLICANT).exists() {
            log!("Wi-Fi: no wpa_supplicant");
            return;
        }
        let known = handed();
        // Drivers load as the disks are scanned, and take a moment for their firmware.
        let end = Instant::now() + LINK_WAIT;
        let mut links = psboot_net::wireless();
        while links.is_empty() && Instant::now() < end {
            sleep(Duration::from_millis(100));
            links = psboot_net::wireless();
        }
        if links.is_empty() {
            return;
        }
        fs::create_dir_all("/run").ok();
        let written = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(scratch::WIFI_CONF)
            .and_then(|mut f| f.write_all(conf(&known).as_bytes()));
        if let Err(e) = written {
            log!("Wi-Fi: {}: {e}", scratch::WIFI_CONF);
            return;
        }
        for link in links {
            let c = Command::new(SUPPLICANT)
                .args(["-i", &link, "-c", scratch::WIFI_CONF, "-D", "nl80211"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match c {
                Ok(child) => {
                    self.running.lock().unwrap().push(Run { link, child, ctrl: None, status: String::new() });
                }
                Err(e) => log!("Wi-Fi: {e}"),
            }
        }
        if self.stopped.load(Ordering::Relaxed) {
            return self.stop();
        }
        // It makes its control socket once it has the interface; the icon is there from then.
        let end = Instant::now() + SOCKET_WAIT;
        loop {
            let (last, mut waiting) = (Instant::now() > end, false);
            for r in self.running.lock().unwrap().iter_mut().filter(|r| r.ctrl.is_none()) {
                r.ctrl = Ctrl::open(&r.link).ok();
                match r.ctrl {
                    Some(_) => log!("Wi-Fi: {}, {} networks known", r.link, known.len()),
                    None if last => log!("Wi-Fi: no control socket for {}", r.link),
                    None => waiting = true,
                }
            }
            if !waiting {
                break;
            }
            sleep(Duration::from_millis(100));
        }
        if !known.is_empty() && !self.running.lock().unwrap().is_empty() {
            network::NET.bring_up();
        }
    }

    /// Connects to `s`, asking its passphrase when it has none or the one it has is wrong.
    fn join(&self, c: &Ctrl, ev: &Ctrl, s: &Seen) -> bool {
        let n = name(&s.ssid);
        let status = c.ask("STATUS");
        if status.is_empty() {
            ui::tell(
                TITLE,
                "Wi-Fi is not answering",
                "Its driver or its firmware may have stopped: restart the machine",
            );
            return false;
        }
        if connected(&status).as_deref() == Some(&s.ssid[..]) {
            return true;
        }
        let (mut id, mut added, mut note) = (c.listed(&s.ssid), false, String::new());
        for _ in 0..5 {
            if id.is_none() || !note.is_empty() {
                let key = match s.kind {
                    Kind::Wpa | Kind::Wpa2 | Kind::Wpa3 => {
                        let label = format!("Passphrase for {n}");
                        log!("{label}?");
                        let Some(p) = ui::secret(TITLE, &label, &note) else {
                            note.clear();
                            break;
                        };
                        let key = wpa::key(Some(&p));
                        psboot_rt::wipe_text(p);
                        match key {
                            Ok(k) => k,
                            Err(e) => {
                                let e = e.to_string();
                                note = e[..1].to_uppercase() + &e[1..];
                                continue;
                            }
                        }
                    }
                    Kind::Open => wpa::key(None).unwrap_or_default(),
                };
                let i = match id.take() {
                    Some(i) => i,
                    None => {
                        added = true;
                        c.ask("ADD_NETWORK").trim().to_string()
                    }
                };
                let ok = wpa::ssid(&s.ssid).is_ok_and(|x| c.set(&i, "ssid", &x))
                    && (!s.hidden || c.set(&i, "scan_ssid", "1"))
                    && key.iter().all(|(k, v)| c.set(&i, k, v));
                key.into_iter().for_each(|(_, v)| psboot_rt::wipe_text(v));
                id = Some(i);
                if !ok {
                    ui::tell(TITLE, &format!("Cannot connect to {n}"), "wpa_supplicant did not take the network");
                    note.clear();
                    break;
                }
            }
            let Some(i) = &id else { break };
            let _b = ui::busy(TITLE, &format!("Connecting to {n}…"), "");
            ev.drain();
            c.ask(&format!("SELECT_NETWORK {i}"));
            let e =
                ev.wait(&["CTRL-EVENT-CONNECTED", "CTRL-EVENT-SSID-TEMP-DISABLED"], CONNECT_WAIT).unwrap_or_default();
            if e.contains("CTRL-EVENT-CONNECTED") {
                log!("Wi-Fi: connected to {n}");
                return true;
            }
            // A wrong SAE (WPA3) password shows as a failed connection.
            note = match (e.contains("WRONG_KEY"), e.is_empty() || s.kind == Kind::Open) {
                (true, _) => "Wrong passphrase",
                (false, false) => "Could not connect: is the passphrase right?",
                (false, true) => "Could not connect",
            }
            .into();
            let why = e.split_whitespace().find(|w| w.starts_with("reason=")).unwrap_or("no answer");
            log!("Wi-Fi: {n}: {note} ({why})");
            if s.kind == Kind::Open {
                break;
            }
        }
        if let Some(i) = id.filter(|_| added) {
            c.ask(&format!("REMOVE_NETWORK {i}"));
        }
        c.ask("ENABLE_NETWORK all");
        // Esc, or a refusal told already, leaves none.
        if !note.is_empty() {
            ui::tell(TITLE, &format!("Not connected to {n}"), &note);
        }
        false
    }
}

/// `new`, the strongest first; with `keep`, `old` stays in its order, what is new after it.
fn merged(old: Vec<Seen>, mut new: Vec<Seen>, keep: bool) -> Vec<Seen> {
    if !keep {
        new.truncate(SHOWN);
        return new;
    }
    let mut take = |s: Seen| match new.iter().position(|n| n.ssid == s.ssid) {
        Some(i) => new.remove(i),
        None => s,
    };
    let mut v: Vec<Seen> = old.into_iter().map(&mut take).collect();
    v.extend(new);
    v.truncate(SHOWN);
    v
}

/// The menu's rows: the networks `found`, the one joined, `on`, checked, then one that does not show its name.
fn rows(found: &[Seen], on: Option<&[u8]>) -> Vec<ui::Item> {
    let row = |s: &Seen| {
        let on = on == Some(&s.ssid[..]);
        let bars = match s.signal {
            -60.. => "signal-3",
            -72.. => "signal-2",
            _ => "signal-1",
        };
        ui::Item {
            title: name(&s.ssid),
            value: if on { "Connected" } else { "" }.into(),
            marks: (s.kind != Kind::Open).then_some("locked").into_iter().chain([bars]).collect(),
            on,
            ..Default::default()
        }
    };
    let root = "One that does not show its name".into();
    let other = ui::Item { title: "Other network".into(), root, ..Default::default() };
    found.iter().map(row).chain([other]).collect()
}

/// A network that does not show its name, typed in: one with a passphrase, which is asked for.
fn hidden() -> Option<Seen> {
    log!("Network name?");
    let ssid = ui::ask(TITLE, "Network name", "Of a network that does not show it")?;
    if ssid.len() > SSID_MAX {
        ui::tell(TITLE, "This name is too long", "A network's name is at most 32 bytes");
        return None;
    }
    (!ssid.is_empty()).then(|| Seen { ssid: ssid.into_bytes(), signal: 0, kind: Kind::Wpa, hidden: true })
}

impl Plugin for Wifi {
    fn name(&self) -> &'static str {
        "wifi"
    }

    /// In a thread: the menu does not wait for an interface the machine may not have. A boot without a menu has the
    /// plugin unpacked only as all drivers load.
    fn scanned(&self, _roots: &[Root]) {
        self.threads.fetch_add(1, Ordering::Relaxed);
        thread::spawn(|| {
            psboot_core::modules::wait_all();
            let one = WIFI.starting.lock().unwrap();
            if !has_modules("wifi") {
                static SAID: Once = Once::new();
                SAID.call_once(|| note().into_iter().for_each(|n| log!("{n}")));
            } else if WIFI.running.lock().unwrap().is_empty() {
                WIFI.start();
            }
            drop(one);
            WIFI.threads.fetch_sub(1, Ordering::Relaxed);
        });
    }

    /// Only while no cable is in: the wired network's icon is there then.
    fn items(&self, place: Place) -> Vec<ui::Item> {
        if place != Place::Corner || psboot_net::wired().is_some() {
            return vec![];
        }
        let mut running = self.running.lock().unwrap();
        let Some(r) = running.iter_mut().find(|r| r.ctrl.is_some()) else { return vec![] };
        let on = r.on();
        vec![ui::Item {
            title: "Wi-Fi".into(),
            root: on.as_deref().map_or_else(|| "Not connected".into(), name),
            look: ui::Look::system("wifi", "Wi-Fi", ui::accent::DEVICE),
            tool: true,
            off: on.is_none(),
            ..Default::default()
        }]
    }

    /// The networks around, until one is joined or Esc; then the network's entries. It looks again every
    /// [`SCAN_EACH`]; the rows picked from stay in their places as more are found.
    fn picked(&self, _place: Place, _n: usize) -> Picked {
        let Some(i) = self.first() else { return Picked::Nothing };
        let (Ok(c), Ok(ev)) = (Ctrl::open(&i), Ctrl::open(&i)) else {
            log!("Wi-Fi: no control socket for {i}");
            return Picked::Nothing;
        };
        ev.ask("ATTACH");
        // FAIL-BUSY: it is scanning already.
        c.ask("SCAN");
        let mut found = merged(vec![], seen(&c.ask("SCAN_RESULTS")), false);
        let (looks, scanning) = (Cell::new(Instant::now()), Cell::new(true));
        let (mut at, mut touched, mut said) = (0, false, String::new());
        loop {
            let on = self.on(&i);
            let shown = rows(&found, on.as_deref());
            let names = shown.iter().map(|i| i.title.as_str()).collect::<Vec<_>>().join(", ");
            if said != names {
                log!("Wi-Fi networks: {names}");
                said = names;
            }
            let come = RefCell::new(None);
            let news = || {
                if scanning.get() {
                    let done = ev.wait(&["CTRL-EVENT-SCAN-RESULTS"], Duration::from_millis(1)).is_some();
                    if done || looks.get().elapsed() > SCAN_WAIT {
                        scanning.set(false);
                        *come.borrow_mut() = Some(seen(&c.ask("SCAN_RESULTS")));
                    }
                } else if looks.get().elapsed() > SCAN_EACH {
                    c.ask("SCAN");
                    (looks.set(Instant::now()), scanning.set(true));
                }
                let now = come.borrow().clone().map_or_else(|| found.clone(), |new| merged(found.clone(), new, true));
                rows(&now, self.on(&i).as_deref()) != shown
            };
            let notes = || match (found.is_empty(), scanning.get()) {
                (true, true) => vec!["Looking for networks…".to_string()],
                (true, false) => vec!["No networks found".to_string()],
                (false, _) => vec![],
            };
            let menu = ui::Menu {
                title: TITLE,
                entries: &shown,
                default: at,
                notes: &notes,
                back: true,
                news: &news,
                ..Default::default()
            };
            match ui::choose(menu) {
                ui::Choice::News(k, _, t) => {
                    touched |= t;
                    let was = found.get(k).map(|s| s.ssid.clone());
                    if let Some(new) = come.take() {
                        found = merged(found, new, touched);
                    }
                    at = match was {
                        _ if !touched => 0,
                        Some(w) => found.iter().position(|s| s.ssid == w).unwrap_or(0),
                        None => found.len(),
                    };
                }
                ui::Choice::Boot(k) => {
                    (at, touched) = (k, true);
                    let Some(s) = found.get(k).cloned().or_else(hidden) else { continue };
                    if self.join(&c, &ev, &s) {
                        return Picked::Roots(network::NET.retry());
                    }
                    c.ask("SCAN");
                    (looks.set(Instant::now()), scanning.set(true));
                }
                _ => return Picked::Nothing,
            }
        }
    }

    /// Its configuration goes too: it has the networks' passphrases, and what boots next on this kernel keeps /run.
    fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        for mut r in self.running.lock().unwrap().drain(..) {
            unsafe { libc::kill(r.child.id() as i32, libc::SIGTERM) };
            let _ = r.child.wait();
        }
        let _ = fs::remove_file(scratch::WIFI_CONF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handed() {
        let k = |s: &str, p: Option<&str>| Known { ssid: s.as_bytes().to_vec(), psk: p.map(String::from) };
        let j = r#"{"version": 2, "devices": [], "networks": [{"ssid": "Home Net", "psk": "correct horse"}, {"ssid": "Hi"}, {"psk": "x"}]}"#;
        assert_eq!(known(j), [k("Home Net", Some("correct horse")), k("Hi", None)]);
        let c = conf(&[k("Home Net", Some("correct horse")), k("Hi", None), k("Bad", Some("short"))]);
        assert!(c.starts_with("ctrl_interface=/run/wpa_supplicant\nnetwork={\n\tssid=486f6d65204e6574\n"));
        assert!(c.contains("ssid=4869\n") && !c.contains("426164"));
    }

    #[test]
    fn a_card_without_a_driver() {
        let dir = std::env::temp_dir().join(format!("psboot-wifi-card-{}", std::process::id()));
        let add = |name: &str, class: &str| {
            fs::create_dir_all(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("class"), class).unwrap();
        };
        add("0000:00:1f.6", "0x020000\n");
        assert!(!card(&dir));
        add("0000:00:14.3", "0x028000\n");
        assert!(card(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scan() {
        assert_eq!(unescape(r#"caf\xc3\xa9 \\ \"x\""#), "café \\ \"x\"".as_bytes());
        let r = "bssid / frequency / signal level / flags / ssid\n\
            02:00:00:00:01:00\t2412\t-60\t[WPA2-PSK-CCMP][ESS]\tHome\n\
            02:00:00:00:02:00\t2412\t-40\t[WPA2-PSK+SAE-CCMP][ESS]\tHome\n\
            02:00:00:00:03:00\t2437\t-50\t[ESS]\tCafe\n\
            02:00:00:00:04:00\t2437\t-30\t[WPA2-EAP-CCMP][ESS]\tWork\n\
            02:00:00:00:05:00\t2437\t-30\t[ESS]\t\n\
            02:00:00:00:06:00\t2462\t-70\t[WPA-PSK-TKIP][ESS]\tOld\n\
            02:00:00:00:07:00\t2462\t-80\t[WPA-PSK-CCMP+TKIP][WPA2-PSK-CCMP+TKIP][ESS]\tBoth\n";
        let s = |ssid: &str, signal, kind| Seen { ssid: ssid.into(), signal, kind, hidden: false };
        let want = [
            s("Home", -40, Kind::Wpa3),
            s("Cafe", -50, Kind::Open),
            s("Old", -70, Kind::Wpa),
            s("Both", -80, Kind::Wpa2),
        ];
        assert_eq!(seen(r), want);
        let shown = rows(&want, Some(b"Cafe"));
        let said: Vec<_> = shown.iter().map(|i| (i.title.as_str(), i.on, i.marks.join(" "))).collect();
        let row = |t, on, marks: &str| (t, on, marks.to_string());
        assert_eq!(
            said,
            [
                row("Home", false, "locked signal-3"),
                row("Cafe", true, "signal-3"),
                row("Old", false, "locked signal-2"),
                row("Both", false, "locked signal-1"),
                row("Other network", false, ""),
            ]
        );
        // Looked at again: the rows stay where they are, one that is gone too; before anything was picked they do not.
        let again = vec![s("New", -20, Kind::Open), s("Old", -50, Kind::Wpa)];
        let names = |v: Vec<Seen>| v.iter().map(|s| (name(&s.ssid), s.signal)).collect::<Vec<_>>();
        let n = |s: &str, d| (s.to_string(), d);
        assert_eq!(
            names(merged(want.to_vec(), again.clone(), true)),
            [n("Home", -40), n("Cafe", -50), n("Old", -50), n("Both", -80), n("New", -20)]
        );
        assert_eq!(names(merged(want.to_vec(), again, false)), [n("New", -20), n("Old", -50)]);
    }

    #[test]
    fn a_network_near() {
        let known = [Known { ssid: b"Home".to_vec(), psk: None }];
        let results = |ssid: &str| format!("bssid / ...\n02:00:00:00:01:00\t2412\t-60\t[WPA2-PSK-CCMP][ESS]\t{ssid}\n");
        let (soon, late) = (Duration::from_secs(3), SCAN_WAIT);
        assert!(in_range(&results("Home"), &known, late));
        assert!(!in_range(&results("Cafe"), &known, soon));
        assert!(in_range("bssid / ...\n", &known, soon) && !in_range("bssid / ...\n", &known, late));
        assert!(!in_range("", &[], soon));
        assert!(joining("wpa_state=ASSOCIATING\n") && !joining("wpa_state=SCANNING\n") && !joining(""));
    }

    #[test]
    fn status() {
        let dir = std::env::temp_dir().join(format!("psboot-wifi-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        let peer = UnixDatagram::bind(&b).unwrap();
        let c = Ctrl(UnixDatagram::bind(&a).unwrap(), a.clone());
        c.0.connect(&b).unwrap();
        let mut last = "old".to_string();
        c.refresh("STATUS", &mut last);
        assert_eq!(last, "old", "no reply in time");
        // Its reply comes late, and is not taken for the next one's.
        let mut q = [0; 16];
        peer.recv(&mut q).unwrap();
        peer.send_to(b"wpa_state=SCANNING\n", &a).unwrap();
        let t = thread::spawn(move || {
            peer.recv(&mut q).unwrap();
            peer.send_to(b"wpa_state=COMPLETED\nssid=Home\n", &a).unwrap();
        });
        c.refresh("STATUS", &mut last);
        t.join().unwrap();
        assert_eq!(connected(&last).as_deref(), Some(&b"Home"[..]));
        // wpa_supplicant is gone: once a child another test has forked, which holds its socket until it execs, has
        // let it go too, and a connect to it is refused.
        let mut tries = 0;
        while UnixDatagram::unbound().unwrap().connect(&b).is_ok() {
            tries += 1;
            assert!(tries < 200, "the peer's socket is still open");
            thread::sleep(Duration::from_millis(10));
        }
        c.refresh("STATUS", &mut last);
        assert_eq!(last, "");
        drop(c);
        fs::remove_dir_all(&dir).unwrap();
    }
}
