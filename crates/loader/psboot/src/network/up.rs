//! When the network comes up, and the wait for it.
use super::fetch::entries;
use super::{ASKED, CABLE, NET, PXE, State};
use crate::{load_modules, log};
use psboot_net as net;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

/// Once it brought entries, [`start`] may run again when their link is lost.
pub(super) fn lost(s: &mut State) {
    let over = s.base.is_some() && s.done.is_none() && !NET.1.load(Ordering::Relaxed);
    if over && net::lease().is_none() {
        s.started = false;
    }
}

/// It brought nothing, `e` says why: [`start`] may run again.
pub(super) fn gave_up(s: &mut State, e: String) {
    log!("network: {e}");
    (s.started, s.failed) = (false, Some(e));
}

/// [`gave_up`] when it has and no menu took that yet; the entries it brought stay to be taken.
pub(super) fn look_if_failed(s: &mut State) {
    let Some(rx) = s.done.take() else { return };
    match rx.try_recv() {
        Ok(Err(e)) => gave_up(s, e),
        Ok(got) => {
            let (tx, rx) = channel();
            let _ = tx.send(got);
            s.done = Some(rx);
        }
        Err(TryRecvError::Empty) => s.done = Some(rx),
        Err(TryRecvError::Disconnected) => gave_up(s, "it stopped".into()),
    }
}

pub(super) fn start(s: &mut State) {
    if s.started {
        return;
    }
    let (tx, rx) = channel();
    let url = s.url.clone();
    (s.started, s.tried, s.failed, s.done) = (true, true, None, Some(rx));
    NET.1.store(true, Ordering::Relaxed);
    thread::spawn(move || {
        load_modules("net");
        let got = entries(url);
        NET.1.store(false, Ordering::Relaxed);
        let _ = tx.send(got);
    });
}

/// The network up for what asks for it (a download, the installer): started now if it was not, and waited for
/// until there is an address, [`ASKED`] at most; [`CABLE`] when nothing else started it, there is no cable and no
/// Wi-Fi network to join.
pub(crate) fn ready() {
    wait(false);
}

/// [`ready`] for a menu that opens, where a person waits: [`CABLE`] also when something else started it, or when no
/// Wi-Fi network handed over is near.
#[cfg(any(feature = "install", feature = "live"))]
pub(crate) fn ready_soon() {
    wait(true);
}

fn wait(soon: bool) {
    if net::lease().is_some() || host_boots() || net::configured() {
        return;
    }
    let was = {
        let mut s = NET.0.lock().unwrap();
        lost(&mut s);
        let was = s.started;
        s.asked = true;
        start(&mut s);
        was
    };
    #[cfg(feature = "wifi")]
    let wifi = |waited| if soon { crate::wifi::WIFI.near(waited) } else { crate::wifi::WIFI.coming() };
    #[cfg(not(feature = "wifi"))]
    let wifi = |_| false;
    let at = Instant::now();
    while net::lease().is_none() && NET.1.load(Ordering::Relaxed) && at.elapsed() < ASKED {
        if (soon || !was) && at.elapsed() > CABLE && net::wired().is_none() && !wifi(at.elapsed()) {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Whether the network is asked for: psboot.url= (`url`), psboot.root=net, psboot itself started from the network
/// (`fetched`), or an entry to boot (`wanted`) that is one psboot names from PXELINUX's configuration.
pub(super) fn asked_for(url: bool, root: Option<&str>, fetched: bool, wanted: &[String]) -> bool {
    url || root == Some(super::SPEC) || fetched || wanted.iter().any(|w| w.starts_with(PXE))
}

/// psboot was started from the network, as its stub says.
pub(super) fn started_from_network() -> bool {
    ["StubDeviceURL", "LoaderDeviceURL"].iter().any(|v| psboot_rt::efivar::text(v).is_some())
}

/// A host boots the entry itself (psboot.handoff=, a browser's page): the network is its own.
pub(super) fn host_boots() -> bool {
    #[cfg(feature = "handoff")]
    return crate::handoff::port().is_some();
    #[cfg(not(feature = "handoff"))]
    false
}
