//! A plugin's calls to psboot through [`Host::call`].
use crate::{Disk, Drive, FromPlugin, GetError, Host, Item, Launch, ToPlugin};
#[cfg(doc)]
use crate::{Plugin, plugin};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicPtr, Ordering};

pub(crate) static HOST: AtomicPtr<Host> = AtomicPtr::new(core::ptr::null_mut());

/// Keeps psboot's [`Host`]; [`plugin!`] does.
///
/// # Safety
/// `h` lives as long as the plugin.
pub unsafe fn set_host(h: *const Host) {
    HOST.store(h.cast_mut(), Ordering::Release);
}

pub(crate) fn host() -> &'static Host {
    let h = HOST.load(Ordering::Acquire);
    assert!(!h.is_null(), "psboot_plugin_start was not called");
    unsafe { &*h }
}

/// The [`MINOR`](crate::MINOR) of the psboot it runs in.
pub fn minor() -> u32 {
    crate::split(host().version).1
}

/// Asks psboot; its answer, None when it makes no sense.
pub fn call(m: &FromPlugin) -> Option<ToPlugin> {
    let line = m.line();
    let mut n = 0;
    let h = host();
    let p = unsafe { (h.call)(line.as_ptr(), line.len(), &mut n) };
    if p.is_null() {
        return None;
    }
    let answer = core::str::from_utf8(unsafe { core::slice::from_raw_parts(p, n) }).ok().and_then(ToPlugin::parse);
    unsafe { (h.free)(p, n, 1) };
    answer
}

/// Runs [`Plugin::thread`] with `id` on a thread of its own.
pub fn spawn(id: &str) {
    call(&FromPlugin::Spawn(id.into()));
}

/// The item picked, None for Esc.
pub fn choose(head: &str, items: Vec<Item>, default: usize) -> Option<usize> {
    match call(&FromPlugin::Choose { head: head.into(), items, default })? {
        ToPlugin::Chose(n) => Some(n),
        _ => None,
    }
}

/// The text typed, starting as `text`; None for Esc.
pub fn ask(label: &str, note: &str, text: &str) -> Option<String> {
    typed(FromPlugin::Ask { label: label.into(), note: note.into(), text: text.into(), secret: false })
}

/// A passphrase typed, shown as dots; None for Esc.
pub fn secret(label: &str, note: &str) -> Option<String> {
    typed(FromPlugin::Ask { label: label.into(), note: note.into(), text: String::new(), secret: true })
}

fn typed(ask: FromPlugin) -> Option<String> {
    match call(&ask)? {
        ToPlugin::Typed(t) => Some(t),
        _ => None,
    }
}

pub fn tell(label: &str, note: &str) {
    call(&FromPlugin::Tell { label: label.into(), note: note.into() });
}

/// Shown until the hook returns or calls [`choose`], [`ask`], [`tell`], [`boot`], [`restart`] or [`open`]; `note`
/// below it.
pub fn busy(text: &str, note: &str) {
    call(&FromPlugin::Busy { text: text.into(), note: note.into() });
}

pub fn log(text: &str) {
    call(&FromPlugin::Log(text.into()));
}

pub fn disks() -> Vec<Disk> {
    match call(&FromPlugin::Disks) {
        Some(ToPlugin::Disks(d)) => d,
        _ => vec![],
    }
}

/// Every whole disk, blank ones too.
pub fn drives() -> Vec<Drive> {
    match call(&FromPlugin::Drives) {
        Some(ToPlugin::Drives(d)) => d,
        _ => vec![],
    }
}

fn text(m: FromPlugin) -> Result<String, String> {
    match call(&m) {
        Some(ToPlugin::Text(t)) => Ok(t),
        Some(ToPlugin::Error(e)) => Err(e),
        _ => Err("psboot did not answer".into()),
    }
}

/// Where `dev` (or an image file on a disk it mounted) is mounted, read-only.
pub fn mount(dev: &str) -> Result<String, String> {
    text(FromPlugin::Mount(dev.into()))
}

/// `url` into the file `to`, `max` bytes at most, asked with `headers`; its size. See [`Plugin::get`].
pub fn get(url: &str, to: &str, max: u64, headers: &[String]) -> Result<u64, GetError> {
    match call(&FromPlugin::Get { url: url.into(), to: to.into(), max, headers: headers.to_vec() }) {
        Some(ToPlugin::Size(n)) => Ok(n),
        Some(ToPlugin::Status(s)) => Err(GetError::Status(s)),
        Some(ToPlugin::Error(e)) => Err(e.into()),
        _ => Err("psboot did not answer".into()),
    }
}

/// `host`'s IPv4 address.
pub fn resolve(host: &str) -> Result<String, String> {
    text(FromPlugin::Resolve(host.into()))
}

/// The cmdline of the UKI `path`, None: of the one the running psboot was started from; an error when it is none.
pub fn uki(path: Option<&str>) -> Result<String, String> {
    text(FromPlugin::Uki(path.map(Into::into)))
}

/// Has psboot boot `l`; returns why it did not.
pub fn boot(l: Launch) -> String {
    match call(&FromPlugin::Boot(l)) {
        Some(ToPlugin::Error(e)) => e,
        _ => "psboot did not boot it".into(),
    }
}

/// Restarts the machine; returns why it did not.
pub fn restart() -> String {
    match call(&FromPlugin::Restart) {
        Some(ToPlugin::Error(e)) => e,
        _ => "psboot did not restart".into(),
    }
}

/// What another plugin would do with `file` ([`Plugin::offers`]), to list: picked, [`open`] has it done.
pub fn offers(file: &str) -> Option<Item> {
    match call(&FromPlugin::Offers(file.into())) {
        Some(ToPlugin::Items(i)) => i.into_iter().next(),
        _ => None,
    }
}

/// Has another plugin open `file`: whether one took it.
pub fn open(file: &str) -> bool {
    matches!(call(&FromPlugin::Open(file.into())), Some(ToPlugin::Ok))
}

/// Whether psboot would [`boot`] what a plugin hands it, before the plugin asks or fetches anything for it; why not.
pub fn may_boot() -> Result<(), String> {
    match call(&FromPlugin::MayBoot) {
        Some(ToPlugin::Ok) => Ok(()),
        Some(ToPlugin::Error(e)) => Err(e),
        _ => Err("psboot did not answer".into()),
    }
}
