//! A paired Bluetooth game pad for the menu, without bluetoothd: link keys go to the kernel over mgmt, and the
//! pad's HID channels to hidp.
mod hid;
mod keys;
mod kmsg;
mod sdp;
mod sock;
mod trace;

pub use keys::Key;
use keys::show;
pub use kmsg::Kmsg;
pub use trace::trace;

use hid::add;
use psboot_rt::{debug, log};
use sdp::sdp_server;
use sock::{BT_SECURITY_MEDIUM, Mgmt, PAUSE, accept, listen, mgmt, recv};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};
use trace::{monitor, note};

const PSM_CTRL: u16 = 0x11;
const PSM_INTR: u16 = 0x13;

static STATUS: Mutex<String> = Mutex::new(String::new());
/// The pairings, and the adapters that have them.
struct Keys {
    keys: Vec<Key>,
    up: Vec<u16>,
}
static KEYS: Mutex<Keys> = Mutex::new(Keys { keys: vec![], up: vec![] });
/// Devices connected now that are no pads, by their class.
static OTHERS: Mutex<Vec<[u8; 6]>> = Mutex::new(vec![]);
/// Pads connected now.
static PADS: Mutex<Vec<[u8; 6]>> = Mutex::new(vec![]);

/// For the menu: what Bluetooth is doing.
pub fn status() -> String {
    STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

/// Whether the last attempt went wrong; the menu then shows the trace.
static FAILED: AtomicBool = AtomicBool::new(false);

pub fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

fn set(s: String) {
    debug!("Bluetooth: {s}");
    if let Ok(mut st) = STATUS.lock() {
        *st = s;
    }
}

fn fail(s: String) {
    FAILED.store(true, Ordering::Relaxed);
    set(s);
}

/// Pairings, before [`start`] or after it; of a pad's the first stays.
pub fn pair(keys: Vec<Key>) {
    let (up, all) = {
        let mut k = KEYS.lock().unwrap();
        let had = k.keys.len();
        for new in keys {
            if !k.keys.iter().any(|x| x.peer == new.peer) {
                k.keys.push(new);
            }
        }
        if k.keys.len() == had {
            return;
        }
        (k.up.clone(), link_keys(&k.keys))
    };
    if !up.is_empty()
        && let Err(e) = Mgmt::open().and_then(|m| load_keys(&m, &up, &all))
    {
        fail(format!("pairings: {e}"));
    }
}

/// Lets paired pads connect, in the background, until the kexec.
/// `load` loads the adapter's driver; it returns the modules that failed.
pub fn start<F: Fn() -> Vec<String> + Send + Copy + 'static>(load: F) {
    set("loading the driver".into());
    thread::spawn(move || {
        let failed = load();
        if !failed.is_empty() {
            fail(format!("could not load {}", failed.join(", ")));
        }
        if let Err(e) = run(load) {
            fail(format!("{e}"));
        }
    });
}

/// The devices with pairings: what each is called, else its address, and whether it is connected now.
pub fn peers() -> Vec<(String, bool)> {
    let on = PADS.lock().map(|p| p.clone()).unwrap_or_default();
    let named = |k: &Key| (if k.name.is_empty() { show(k.peer) } else { k.name.clone() }, on.contains(&k.peer));
    KEYS.lock().map(|k| k.keys.iter().map(named).collect()).unwrap_or_default()
}

pub fn paired() -> usize {
    KEYS.lock().map_or(0, |k| k.keys.len())
}

pub fn pads() -> usize {
    PADS.lock().map_or(0, |p| p.len())
}

fn address(m: &Mgmt, index: u16) -> Option<[u8; 6]> {
    m.cmd(mgmt::READ_INFO, index, &[]).ok()?.get(..6)?.try_into().ok()
}

/// The indexes in READ_INDEX_LIST's answer: a count, then as many indexes.
fn indexes(l: &[u8]) -> Vec<u16> {
    let n = l.get(..2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]])) as usize;
    l.get(2..).unwrap_or_default().chunks_exact(2).take(n).map(|i| u16::from_le_bytes([i[0], i[1]])).collect()
}

/// Every controller there is, once there is one.
fn controllers() -> io::Result<(Mgmt, Vec<u16>)> {
    let m = Mgmt::open()?;
    let l = indexes(&m.cmd(mgmt::READ_INDEX_LIST, mgmt::NO_INDEX, &[])?);
    if l.is_empty() {
        return Err(io::Error::other("no adapter"));
    }
    Ok((m, l))
}

const USBDEVFS_RESET: libc::Ioctl = 0x5514;

/// The drivers the crate names, of those the platform's Bluetooth modules have: the USB transport's, whose devices
/// [`revive`] resets, and the ones whose kernel lines the menu shows besides the Bluetooth subsystem's ([`Kmsg`]).
const USB_DRIVER: &str = "btusb";
pub(crate) const DRIVERS: [&str; 2] = [USB_DRIVER, "btmtk"];

/// The USB Bluetooth adapters under `sys` (/sys), by bus and device number: the devices with an interface that
/// btusb drives or that is an HCI one by its class (e0/01/01).
fn adapters(sys: &Path) -> BTreeSet<(u32, u32)> {
    let devices = sys.join("bus/usb/devices");
    let read = |p: PathBuf| fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let mut found = BTreeSet::new();
    for i in fs::read_dir(&devices).into_iter().flatten().flatten() {
        let name = i.file_name().to_string_lossy().into_owned();
        // An interface is <device>:<configuration>.<interface>.
        let Some((dev, _)) = name.split_once(':') else { continue };
        let class = ["bInterfaceClass", "bInterfaceSubClass", "bInterfaceProtocol"].map(|f| read(i.path().join(f)));
        let btusb = fs::read_link(i.path().join("driver")).is_ok_and(|d| d.ends_with(USB_DRIVER));
        let number = |f: &str| read(devices.join(dev).join(f)).parse::<u32>();
        if (btusb || class == ["e0", "01", "01"])
            && let (Ok(bus), Ok(dev)) = (number("busnum"), number("devnum"))
        {
            found.insert((bus, dev));
        }
    }
    found
}

fn usb_reset(adapters: &BTreeSet<(u32, u32)>) {
    for (bus, dev) in adapters {
        if let Ok(f) = fs::OpenOptions::new().write(true).open(format!("/dev/bus/usb/{bus:03}/{dev:03}")) {
            unsafe { libc::ioctl(f.as_raw_fd(), USBDEVFS_RESET) };
        }
    }
}

/// Whether [`stop`] was called: nothing powers an adapter on after it.
static OVER: Mutex<bool> = Mutex::new(false);

/// Powers the adapters off before a kexec: the chip's shutdown leaves it
/// clean for the next kernel, and a connected pad lets go. The log says how it went.
pub fn stop() {
    *OVER.lock().unwrap() = true;
    let (m, l) = match controllers() {
        Ok(a) => a,
        Err(e) => return debug!("Bluetooth: nothing to power off: {e}"),
    };
    for i in l {
        match m.cmd(mgmt::SET_POWERED, i, &[0]) {
            Ok(_) => log!("Bluetooth: hci{i} is off"),
            Err(e) => log!("Bluetooth: hci{i} is not powered off: {e}"),
        }
    }
}

/// Set Default System Configuration: interlaced page scan, a window of 11.25 ms every 22.5 ms. An interlaced scan is
/// two windows, one for each half of the frequencies a pad pages on: with an interval under two windows there is
/// room for one half alone, and a pad on the other is not heard for seconds.
fn page_scan() -> Vec<u8> {
    [(0x0000u16, 1u16), (0x0001, 0x0024), (0x0002, 0x0012)]
        .iter()
        .flat_map(|(t, v)| [&t.to_le_bytes()[..], &[2], &v.to_le_bytes()].concat())
        .collect()
}

/// How long the adapter may take to come up: its firmware may still be loading.
const ADAPTER_WAIT: Duration = Duration::from_secs(30);
/// After this long without one, a USB adapter is reset once ([`revive`]).
const RESET_AFTER: Duration = Duration::from_secs(8);

/// A chip that a kernel before left up, with a pad on it, may not set up: btusb's devices are reset and its
/// modules loaded again.
fn revive(load: &impl Fn() -> Vec<String>) {
    fail("the adapter did not come up; resetting it".into());
    // Found before btusb goes: its interfaces say which devices it drove.
    let found = adapters(Path::new("/sys"));
    let _ = std::process::Command::new("rmmod").arg(USB_DRIVER).status();
    usb_reset(&found);
    load();
    // Where `load` does not name it: the device was there before, so nothing else loads its driver.
    let _ = std::process::Command::new("modprobe").arg(USB_DRIVER).status();
}

/// LOAD_LINK_KEYS' parameters.
fn link_keys(keys: &[Key]) -> Vec<u8> {
    let mut p = vec![0];
    p.extend((keys.len() as u16).to_le_bytes());
    for k in keys {
        p.extend(k.peer);
        p.extend([0, k.kind]);
        p.extend(k.val);
        p.push(0);
    }
    p
}

fn load_keys(m: &Mgmt, adapters: &[u16], keys: &[u8]) -> io::Result<()> {
    adapters.iter().try_for_each(|&i| m.cmd(mgmt::LOAD_LINK_KEYS, i, keys).map(drop))
}

/// Sets an adapter up with the pairings `p` ([`link_keys`]) and powers it on, for pads to connect to.
fn bring_up(m: &Mgmt, index: u16, p: &[u8]) -> io::Result<()> {
    let _ = m.cmd(mgmt::SET_SSP, index, &[1]);
    let _ = m.cmd(mgmt::SET_SECURE_CONN, index, &[1]);
    m.cmd(mgmt::LOAD_LINK_KEYS, index, p)?;
    // A pad pages its host; with BlueZ's default page scan (11.25 ms every 1.28 s) that may take seconds.
    if let Err(e) = m.cmd(mgmt::SET_DEF_SYSTEM_CONFIG, index, &page_scan()) {
        note(format!("page scan: {e}"));
    }
    m.cmd(mgmt::SET_CONNECTABLE, index, &[1])?;
    let over = OVER.lock().unwrap();
    if *over {
        return Err(io::Error::other("psboot is leaving"));
    }
    m.cmd(mgmt::SET_POWERED, index, &[1]).map(drop)
}

/// Sets up every adapter there is but those of `up`, which then holds the ones that are up. Returns why one is not.
fn bring_all_up(m: &Mgmt, up: &mut Vec<u16>, p: &[u8]) -> io::Result<Option<io::Error>> {
    let (mut tried, mut failure) = (up.clone(), None);
    loop {
        // Listed again after each: the events of one that came or went meanwhile are lost ([`Mgmt::cmd`]).
        let all = indexes(&m.cmd(mgmt::READ_INDEX_LIST, mgmt::NO_INDEX, &[])?);
        up.retain(|i| all.contains(i));
        let Some(&index) = all.iter().find(|i| !tried.contains(i)) else { return Ok(failure) };
        tried.push(index);
        match bring_up(m, index, p) {
            Ok(()) => up.push(index),
            Err(e) => {
                note(format!("adapter {index}: {e}"));
                failure = Some(e);
            }
        }
    }
}

/// Notes which adapters are up, for [`pair`], and gives them the pairings that came since there were `had`.
/// Returns all of them.
fn note_up(m: &Mgmt, up: &[u16], had: usize) -> io::Result<Vec<Key>> {
    let all = {
        let mut k = KEYS.lock().unwrap();
        k.up = up.to_vec();
        k.keys.clone()
    };
    if all.len() != had {
        load_keys(m, up, &link_keys(&all))?;
    }
    Ok(all)
}

/// A pad's address and its HID channels.
type Channels = ([u8; 6], OwnedFd, OwnedFd);

fn run(load: impl Fn() -> Vec<String>) -> io::Result<()> {
    let start = Instant::now();
    set("waiting for the adapter".into());
    let mut reset = false;
    let (m, all) = loop {
        match controllers() {
            Ok(a) => break a,
            Err(e) if start.elapsed() > ADAPTER_WAIT => return Err(e),
            Err(_) if !reset && start.elapsed() > RESET_AFTER => {
                reset = true;
                revive(&load);
            }
            Err(_) => sleep(Duration::from_millis(50)),
        }
    };
    if reset {
        FAILED.store(false, Ordering::Relaxed);
    }
    let shown = |indexes: &[u16]| {
        let a: Vec<String> = indexes.iter().map(|&i| address(&m, i).map_or("?".into(), show)).collect();
        format!("adapter {}", a.join(", "))
    };
    // Nothing could connect: the adapters stay off.
    let keys = KEYS.lock().unwrap().keys.clone();
    if keys.is_empty() {
        set(format!("no pairings yet ({})", shown(&all)));
        return Ok(());
    }
    thread::spawn(|| monitor().map_err(|e| note(format!("no trace: {e}"))));
    thread::spawn(|| sdp_server().map_err(|e| note(format!("no SDP server: {e}"))));
    let hid = Some(BT_SECURITY_MEDIUM);
    let (ctrl, intr) = (listen(PSM_CTRL, hid)?, listen(PSM_INTR, hid)?);
    // A pairing does not say which controller it was made with: each one takes them all.
    let mut up = vec![];
    let failure = bring_all_up(&m, &mut up, &link_keys(&keys))?;
    if up.is_empty() {
        return Err(failure.unwrap_or_else(|| io::Error::other("no adapter")));
    }
    let all = note_up(&m, &up, keys.len())?;
    let paired: Vec<String> = all.iter().map(|k| show(k.peer)).collect();
    set(format!("{} paired, switch the pad on ({})", paired.join(", "), shown(&up)));
    let mut waiting: Vec<(OwnedFd, [u8; 6])> = vec![];
    let kept: Arc<Mutex<Vec<Channels>>> = Arc::default();
    loop {
        let mut fds =
            [&ctrl, &intr, &m.fd].map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        if unsafe { libc::poll(fds.as_mut_ptr(), 3, -1) } < 0 {
            sleep(PAUSE);
            continue;
        }
        if fds[..2].iter().any(|f| f.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0) {
            return Err(io::Error::other("the sockets pads connect to failed"));
        }
        if fds[2].revents != 0
            && let Some(index) = event(&m, &up)
        {
            up.retain(|i| *i != index);
            let keys = KEYS.lock().unwrap().keys.clone();
            let r = bring_all_up(&m, &mut up, &link_keys(&keys)).and_then(|_| note_up(&m, &up, keys.len()));
            if let Err(e) = r {
                note(format!("an adapter came or went: {e}"));
            }
            // A pad's end may have come meanwhile, and one whose adapter went has none: its channel says so.
            let mut kept = kept.lock().unwrap();
            kept.retain(|(_, c, _)| !hung_up(c));
            PADS.lock().unwrap().retain(|p| kept.iter().any(|(k, _, _)| k == p));
        }
        if fds[0].revents != 0 {
            match accept(&ctrl) {
                Err(e) => {
                    fail(format!("accepting a pad: {e}"));
                    sleep(PAUSE);
                }
                // Anyone may connect this far: the trace says so, the status is the paired pads'.
                Ok((_, peer)) if name(peer).is_none() => note(format!("not paired: {}", show(peer))),
                Ok((c, peer)) => {
                    set(format!("{} connecting", show(peer)));
                    waiting.retain(|(_, p)| *p != peer);
                    waiting.push((c, peer));
                }
            }
        }
        if fds[1].revents != 0 {
            match accept(&intr) {
                Err(e) => {
                    fail(format!("accepting a pad: {e}"));
                    sleep(PAUSE);
                }
                Ok((i, peer)) => {
                    let Some(at) = waiting.iter().position(|(_, p)| *p == peer) else {
                        continue;
                    };
                    let (c, _) = waiting.remove(at);
                    // Its SDP answers may be slow: the other pads do not wait for them.
                    let kept = kept.clone();
                    let added = thread::Builder::new().spawn(move || {
                        match add(&c, &i, peer, &name(peer).unwrap_or_default()) {
                            Ok(()) => {
                                // hidp holds the channels; closing them is the kexec's job. A pad's former ones are dead.
                                let mut kept = kept.lock().unwrap();
                                kept.retain(|(p, _, _)| *p != peer);
                                kept.push((peer, c, i));
                                connected(peer);
                            }
                            Err(e) => fail(format!("a pad connected, but: {e}")),
                        }
                    });
                    if let Err(e) = added {
                        fail(format!("a pad connected, but: {e}"));
                    }
                }
            }
        }
    }
}

/// Whether the other end of a channel is gone.
fn hung_up(fd: &OwnedFd) -> bool {
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: 0, revents: 0 };
    unsafe { libc::poll(&mut p, 1, 0) > 0 }
}

fn name(peer: [u8; 6]) -> Option<String> {
    KEYS.lock().unwrap().keys.iter().find(|k| k.peer == peer).map(|k| k.name.clone())
}

fn connected(peer: [u8; 6]) {
    FAILED.store(false, Ordering::Relaxed);
    PADS.lock().unwrap().push(peer);
    set(format!("{} connected", show(peer)));
}

/// The class of device in a connected event's EIR data, when it has one.
fn class(mut eir: &[u8]) -> Option<u32> {
    // Each part: how long the rest of it is, its type, its data.
    while let [len, kind, rest @ ..] = eir {
        let data = rest.get(..usize::from(*len).checked_sub(1)?)?;
        if let (0x0d, [a, b, c]) = (kind, data) {
            return Some(u32::from_le_bytes([*a, *b, *c, 0]));
        }
        eir = &rest[data.len()..];
    }
    None
}

/// Whether a class of device is neither a pad's nor one that says nothing: its major class is not Peripheral,
/// Miscellaneous or Uncategorized. A headphone paired with the same adapter looks for its host too.
fn other(class: u32) -> bool {
    !matches!(class >> 8 & 0x1f, 0 | 5 | 0x1f)
}

/// A mgmt event about a BR/EDR device: its code, the device, the byte after the address type (a disconnect's
/// reason, a failure's status), and the class of device a connected event gives.
#[derive(Debug, PartialEq)]
struct Event {
    code: u16,
    peer: [u8; 6],
    reason: u8,
    class: Option<u32>,
}

/// A mgmt event for one of the adapters `indexes`, as read from its socket; None for another adapter's, an LE
/// device's and one too short.
fn read_event(r: &[u8], indexes: &[u16]) -> Option<Event> {
    let u = |i: usize| Some(u16::from_le_bytes([*r.get(i)?, *r.get(i + 1)?]));
    let p = r.get(6..).filter(|p| p.len() >= 8 && u(2).is_some_and(|i| indexes.contains(&i)))?;
    // LE: phones and the like nearby, with addresses that change.
    if p[6] != 0 {
        return None;
    }
    // After the address and its type: flags, the EIR data's length, the data.
    let class = p.get(13..).and_then(class);
    Some(Event { code: u(0)?, peer: p[..6].try_into().ok()?, reason: p[7], class })
}

/// The adapter that an INDEX_ADDED or INDEX_REMOVED event is about.
fn change(r: &[u8]) -> Option<u16> {
    let [a, b, c, d, ..] = *r else { return None };
    matches!(u16::from_le_bytes([a, b]), mgmt::INDEX_ADDED | mgmt::INDEX_REMOVED).then(|| u16::from_le_bytes([c, d]))
}

/// What the adapter says about a paired pad, for the menu. What is no pad, or not paired, comes and goes in the
/// trace alone. Returns the index of an adapter that came or went.
fn event(m: &Mgmt, indexes: &[u16]) -> Option<u16> {
    let mut r = [0u8; 512];
    let n = recv(&m.fd, &mut r).ok()?;
    let index = change(&r[..n]);
    if index.is_some() {
        return index;
    }
    let Event { code, peer, reason, class } = read_event(&r[..n], indexes)?;
    let who = show(peer);
    let mut others = OTHERS.lock().unwrap();
    match code {
        mgmt::DEVICE_CONNECTED if class.is_some_and(other) => {
            note(format!("{who} is no pad"));
            others.retain(|o| *o != peer);
            others.push(peer);
        }
        mgmt::DEVICE_DISCONNECTED if others.contains(&peer) => others.retain(|o| *o != peer),
        mgmt::CONNECT_FAILED | mgmt::AUTH_FAILED if others.contains(&peer) => {}
        mgmt::DEVICE_CONNECTED | mgmt::DEVICE_DISCONNECTED | mgmt::CONNECT_FAILED | mgmt::AUTH_FAILED
            if name(peer).is_none() =>
        {
            note(format!("{who}, not paired: event {code:#06x}"));
        }
        mgmt::DEVICE_CONNECTED => set(format!("{who} connected")),
        mgmt::DEVICE_DISCONNECTED => {
            let mut pads = PADS.lock().unwrap();
            let had = pads.len();
            pads.retain(|a| *a != peer);
            // A pad that worked was switched off or fell asleep; one that did not get that far failed.
            let say = if pads.len() < had { set } else { fail };
            drop(pads);
            say(format!(
                "{who} disconnected ({})",
                match reason {
                    1 => "timeout",
                    2 => "by psboot",
                    3 => "by the pad",
                    4 => "authentication failed",
                    _ => "unknown",
                }
            ))
        }
        mgmt::CONNECT_FAILED => fail(format!("{who} could not connect: {reason:#04x}")),
        mgmt::AUTH_FAILED => fail(format!("{who} authentication failed: {reason:#04x}")),
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use std::fs;

    #[test]
    fn adapters() {
        let sys = std::env::temp_dir().join(format!("psboot-bt-{}", std::process::id()));
        let devices = sys.join("bus/usb/devices");
        let add = |name: &str, files: &[(&str, &str)]| {
            fs::create_dir_all(devices.join(name)).unwrap();
            files.iter().for_each(|(f, v)| fs::write(devices.join(name).join(f), format!("{v}\n")).unwrap());
        };
        let hci = [("bInterfaceClass", "e0"), ("bInterfaceSubClass", "01"), ("bInterfaceProtocol", "01")];
        let other = [("bInterfaceClass", "ff"), ("bInterfaceSubClass", "01"), ("bInterfaceProtocol", "01")];
        // An adapter by its class, with two interfaces; one by its driver; a device that is neither.
        add("1-2", &[("busnum", "1"), ("devnum", "3")]);
        add("1-2:1.0", &hci);
        add("1-2:1.1", &hci);
        add("2-1.4", &[("busnum", "2"), ("devnum", "17")]);
        add("2-1.4:1.0", &other);
        std::os::unix::fs::symlink("../../drivers/btusb", devices.join("2-1.4:1.0/driver")).unwrap();
        add("3-1", &[("busnum", "3"), ("devnum", "2")]);
        add("3-1:1.0", &other);
        std::os::unix::fs::symlink("../../drivers/usbhid", devices.join("3-1:1.0/driver")).unwrap();
        add("usb1", &[("busnum", "1"), ("devnum", "1")]);
        let found = super::adapters(&sys);
        fs::remove_dir_all(&sys).unwrap();
        assert_eq!(found.into_iter().collect::<Vec<_>>(), [(1, 3), (2, 17)]);
    }

    /// A mgmt event cut short anywhere is none; another adapter's and an LE device's are none.
    #[test]
    fn events_cut_short() {
        use super::{Event, mgmt, read_event};
        let peer = [1, 2, 3, 4, 5, 6];
        let mut e = [&mgmt::DEVICE_CONNECTED.to_le_bytes()[..], &[0, 0, 0, 0], &peer, &[0, 0, 0, 0, 0, 5, 0]].concat();
        e.extend([4, 0x0d, 0x08, 0x25, 0x00]);
        let class = Some(0x002508);
        assert_eq!(read_event(&e, &[0]), Some(Event { code: mgmt::DEVICE_CONNECTED, peer, reason: 0, class }));
        assert_eq!(read_event(&e, &[1, 2]), None);
        assert!(read_event(&e, &[1, 0]).is_some());
        for n in 0..14 {
            assert_eq!(read_event(&e[..n], &[0]), None, "{n}");
        }
        for n in 14..e.len() {
            assert_eq!(read_event(&e[..n], &[0]).unwrap().class, None, "{n}");
        }
        e[12] = 1;
        assert_eq!(read_event(&e, &[0]), None);
    }

    #[test]
    fn index_lists() {
        assert_eq!(super::indexes(&[2, 0, 0, 0, 1, 0]), [0, 1]);
        // A count beyond what came, and bytes beyond the count.
        assert_eq!(super::indexes(&[3, 0, 5, 0, 7]), [5]);
        assert_eq!(super::indexes(&[1, 0, 5, 0, 7, 0]), [5]);
        assert!(super::indexes(&[0, 0, 1, 0]).is_empty() && super::indexes(&[1]).is_empty());
    }

    #[test]
    fn page_scan() {
        assert_eq!(super::page_scan(), [0, 0, 2, 1, 0, 1, 0, 2, 0x24, 0, 2, 0, 2, 0x12, 0]);
    }

    #[test]
    fn a_headphone_is_no_pad() {
        // A name, then the class: a DualSense's, a headset's, a phone's; none, and data cut short.
        let eir = |class: [u8; 3]| [&[5, 0x09, b'W', b'H', b'-', b'1', 4, 0x0d][..], &class].concat();
        assert_eq!(super::class(&eir([0x08, 0x25, 0x00])), Some(0x002508));
        assert!(!super::other(0x002508) && super::other(0x240404) && super::other(0x5a020c));
        assert!(!super::other(0) && !super::other(0x001f00));
        assert_eq!(super::class(&[5, 0x09, b'W', b'H', b'-', b'1']), None);
        assert_eq!(super::class(&[4, 0x0d, 0x08]), None);
        assert_eq!(super::class(&[0, 0x0d, 0x08, 0x25, 0x00]), None);
        assert_eq!(super::class(&[]), None);
    }
}
