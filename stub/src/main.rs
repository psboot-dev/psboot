//! psboot's UKI stub, systemd-stub compatible: starts .linux with its .initrd and any initrd a loader registered
//! before it, the arguments given (else .cmdline), addons, .ucode and DeviceTrees; or PsbootChain's image.
//! Without a .linux it takes these from the file beside it ([`linux`]), and without that it is a boot loader by itself.
#![cfg_attr(not(any(test, target_os = "uefi")), no_main)]
#![cfg_attr(target_os = "uefi", feature(uefi_std, alloc_error_hook))]
// Nothing calls the firmware on the host, where only the tests are built.
#![cfg_attr(not(target_os = "uefi"), allow(dead_code))]

extern crate alloc;

mod addon;
mod asks;
mod chain;
mod console;
mod devpath;
mod direct;
mod drivers;
mod dt;
mod efi;
mod file;
mod fs;
mod fwupdate;
#[cfg(target_arch = "x86_64")]
mod handover;
mod initrd;
mod key;
mod linux;
mod measure;
mod pad;
mod pe;
mod security;
mod text;
mod time;
mod tpm;
#[cfg(target_arch = "x86_64")]
mod uboot;
mod vars;
mod vfat;
mod vm;
mod wim;

use addon::Addons;
use alloc::format;
use alloc::string::String;
use asks::{Asks, First, MENU, Shows};
use core::ffi::c_void;
use core::iter::once;
use core::ptr::{null, null_mut};
#[cfg(target_os = "uefi")]
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use efi::pages;
use key::{Key, has_keyboard};
use pe::{Pe, loaded, section};
use psboot_formats::ucs2::decode;
use psboot_formats::uki::LINUX;
use text::Text;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Handle, Status, guid};

/// std's entry runs `main`, but its status would be a C int: this one's callers get the whole of it.
#[cfg(target_os = "uefi")]
#[unsafe(no_mangle)]
unsafe extern "efiapi" fn psboot_stub(image: Handle, st: *const SystemTable) -> Status {
    unsafe extern "efiapi" {
        fn std_entry(image: Handle, st: *const SystemTable) -> usize;
    }
    START.store(time::ticks(), Relaxed);
    unsafe { std_entry(image, st) };
    Status(STATUS.load(Relaxed))
}

#[cfg(target_os = "uefi")]
static START: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "uefi")]
static STATUS: AtomicUsize = AtomicUsize::new(0);

#[cfg(target_os = "uefi")]
fn main() {
    let (image, st) = (std::os::uefi::env::image_handle(), std::os::uefi::env::system_table());
    let (image, st) = (image.as_ptr(), st.as_ptr().cast::<SystemTable>().cast_const());
    restart_on_panic();
    #[cfg(target_arch = "x86_64")]
    unsafe {
        uboot::find(&*st)
    };
    step(1);
    let s = unsafe { run(image, st, START.load(Relaxed)) }.unwrap_or_else(|s| s);
    unsafe { fs::driver::end() };
    step(6);
    STATUS.store(s.0, Relaxed);
}

fn step(n: u8) {
    #[cfg(target_arch = "x86_64")]
    uboot::step(n);
    #[cfg(not(target_arch = "x86_64"))]
    let _ = n;
}

/// Whether this stub is the boot loader (no loader set LoaderInfo), or one started it. A boot loader starts
/// drop-in drivers; psboot measures what it boots itself, where a stub measures its UKI.
#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Loader,
    Stub,
}

unsafe fn run(image: Handle, st: *const SystemTable, start: u64) -> Result<Status, Status> {
    let (table, bs) = unsafe { (&*st, &*(*st).boot_services) };
    if let Some(s) = unsafe { chain::take(table, bs, image) } {
        return Ok(s);
    }
    let li = unsafe { efi::protocol::<LoadedImageProtocol>(bs, image, &LoadedImageProtocol::GUID) };
    let li = unsafe { &*li.ok_or(Status::LOAD_ERROR)? };
    let (profile, given) = chosen(unsafe { load_options(bs, image, li) });
    let this = Pe::profile(unsafe { loaded(li) }, profile).ok_or(Status::NOT_FOUND)?;
    let whole = this.section(b".linux").is_some();
    if !whole && !linux::own(this.section(b".osrel")) {
        return Err(Status::LOAD_ERROR);
    }
    // Nothing but this stub, which has to be the boot loader then, also under another.
    let alone = !whole && !unsafe { linux::beside(bs, li) };
    let role = unsafe { vars::export(table, bs, li, profile, start, alone) };
    if role == Role::Loader {
        unsafe { fwupdate::install(table, bs, li) };
    }
    // Under Secure Boot only what was verified: this image's sections, the drivers' and the addons'.
    let sb = efi::enforced(table);
    // Before the drivers and the console mode, which take their time.
    let mut key = (role == Role::Loader).then(|| unsafe { Key::new(table, bs) });
    let (given, own) = unsafe { given_or_own(bs, this, given, sb) }?;
    let said = String::from_utf16_lossy(if given.is_empty() { own } else { given });
    let mut asks = (role == Role::Loader).then(|| unsafe { Asks::read(table, bs, li, said, sb, alone) });
    let first = asks.as_ref().map(Asks::first);
    let mut opening =
        key.as_mut().zip(first).and_then(|(k, first)| unsafe { start_option(table, bs, li, k, &first, alone) });
    let dir = if role == Role::Loader { unsafe { vars::dir_option(bs, li) } } else { None };
    if let Some(asks) = &asks {
        unsafe {
            drivers::load(table, bs, image, li, sb);
            fs::driver::begin(bs, image);
        }
        unsafe { console::set(table, bs, asks) };
        if !efi::uboot(table) {
            unsafe { direct::first(table, bs, li, asks) };
        }
    }
    if let Some((key, asks)) = key.as_mut().zip(asks.as_mut()).filter(|_| alone) {
        return Err(unsafe { direct::alone(table, bs, image, li, asks, key) });
    }
    let mut addons = unsafe { addon::load(table, bs, image, li, sb, this.section(b".uname")) };
    if let Some((key, asks)) = key.as_mut().zip(asks.as_mut()) {
        // An addon is for psboot's Linux.
        match key.not_direct.or((!addons.is_empty()).then_some("an addon of psboot.efi's")) {
            Some(why) => unsafe { vars::not_direct(table, why) },
            None => opening = unsafe { direct::boot(table, bs, image, li, asks, key) }.or(opening),
        }
    }
    step(2);
    let from = match whole {
        true => this,
        false => match unsafe { linux::load(bs, image, li, sb) } {
            Ok(from) => from,
            Err(why) => {
                efi::print(table, &vars::ucs2(&format!("psboot-stub: {LINUX}: {why}\r\n")));
                let Some((key, asks)) = key.as_mut().zip(asks.as_mut()) else { return Err(Status::LOAD_ERROR) };
                asks.alone = Some(format!("{LINUX}: {why}"));
                return Err(unsafe { direct::alone(table, bs, image, li, asks, key) });
            }
        },
    };
    let linux = from.section(b".linux").ok_or(Status::LOAD_ERROR)?;
    // Not the PE entry: Linux's EFI stub would leave an INITRD table that kernels kexec'd later wipe (handover.rs).
    #[cfg(target_arch = "x86_64")]
    let handover = psboot_formats::uki::handover(linux);
    #[cfg(not(target_arch = "x86_64"))]
    let handover: Option<usize> = None;
    unsafe { assemble_initrd(bs, from, &addons, sb, handover.is_none()) }?;
    let tree = unsafe { install_devicetree(table, bs, from, &mut addons) };
    step(3);
    let kernel = unsafe { security::load(bs, image, null(), linux, sb, true) }?;
    step(4);
    let kli = unsafe { efi::protocol::<LoadedImageProtocol>(bs, kernel, &LoadedImageProtocol::GUID) };
    let kli = unsafe { &mut *kli.ok_or(Status::LOAD_ERROR)? };
    if opening != Some(MENU) && key.is_some_and(|mut k| unsafe { k.waited(table, bs) }) {
        opening = Some(MENU);
    }
    let args = unsafe { build_cmdline(bs, (given, own), &addons, tree.spin, opening, dir) }?;
    let lead = lead(sb, args.spin);
    // Not named, they reach the next kernel too.
    if !unsafe { vars::added(table, lead) }
        && let Some(words) = lead
    {
        let mut t = Text::new();
        t.ascii(b"psboot-stub: StubOptionsAdded not set; passed on: ").ascii(words).ascii(b"\r\n");
        efi::print(table, t.get());
    }
    unsafe { args.set(bs, kli, lead) }?;
    if role == Role::Stub {
        let parts = [Some(this), (!whole).then_some(from)];
        let (image, params) = unsafe { measure::measure(bs, parts, profile, tree.machine, &args, &addons) };
        unsafe { vars::measured(table, image, params, false) };
        // As the loader psboot sets them again: removing them first would only be two more writes to NVRAM.
        unsafe { vars::forget_earlier(table) };
    }
    step(5);
    unsafe { vars::starting(table) };
    unsafe { start_kernel(st, kernel, kli, linux, handover, &tree) }
}

/// What the kernel returned, if it did; the firmware's tree back in place.
unsafe fn start_kernel(
    st: *const SystemTable,
    kernel: Handle,
    kli: &LoadedImageProtocol,
    linux: &[u8],
    handover: Option<usize>,
    tree: &Tree,
) -> Result<Status, Status> {
    let bs = unsafe { &*(*st).boot_services };
    #[cfg(target_arch = "x86_64")]
    if let Some(entry) = handover {
        unsafe { measure::linux(bs, kli, initrd::get()) };
        return unsafe { handover::boot(bs, kernel, st, kli, linux, entry, initrd::get()) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = (kli, linux, handover);
    let s = unsafe { (bs.start_image)(kernel, null_mut(), null_mut()) };
    if tree.installed {
        unsafe { dt::restore(bs, tree.firmware.map_or(null(), |d| d.as_ptr())) };
    }
    Ok(s)
}

const SHELL_PARAMETERS: Guid = guid!("752f3136-4e16-4fdc-a22a-e5f46812f4ca");

/// The arguments given (UCS-2) up to their NUL, as systemd-stub takes them: none when they start with a control
/// character (a boot entry's data, not text), and after the program's name when the UEFI Shell started this image.
unsafe fn load_options(bs: &BootServices, image: Handle, li: &LoadedImageProtocol) -> &'static [u16] {
    let o = li.load_options as *const u16;
    if o.is_null() || !o.is_aligned() || li.load_options_size <= 2 {
        return &[];
    }
    let o = unsafe { core::slice::from_raw_parts(o, li.load_options_size as usize / 2) };
    let o = &o[..o.iter().position(|&c| c == 0).unwrap_or(o.len())];
    if o.first().is_none_or(|&c| c < 0x20) {
        return &[];
    }
    match unsafe { efi::protocol::<c_void>(bs, image, &SHELL_PARAMETERS) } {
        Some(_) => after_word(o),
        None => o,
    }
}

/// `o` after its first word, quoted parts of it kept whole, and the spaces around it.
fn after_word(o: &[u16]) -> &[u16] {
    let spaces = |o: &[u16]| o.iter().take_while(|&&c| c == b' ' as u16).count();
    let o = &o[spaces(o)..];
    let mut quoted = false;
    let word = o.iter().take_while(|&&c| {
        quoted ^= c == b'"' as u16;
        quoted || c != b' ' as u16
    });
    let o = &o[word.count()..];
    &o[spaces(o)..]
}

/// Up to this many parts make the initrd.
const PARTS: usize = 2 * addon::MAX + 3;

/// Microcode first, the last addon's before the others' and this image's, as the kernel takes the first that fits;
/// then the initrds, the one a loader registered last (not under Secure Boot).
unsafe fn assemble_initrd(
    bs: &BootServices,
    this: Pe<'static>,
    addons: &Addons,
    sb: bool,
    offer: bool,
) -> Result<(), Status> {
    let before = match unsafe { initrd::previous(bs) }? {
        _ if sb => &[][..],
        b => b,
    };
    let mut parts = [&[][..]; PARTS];
    let mut n = 0;
    let ucode = addons.iter().rev().filter_map(|a| section(a.image, b".ucode")).chain(this.section(b".ucode"));
    let initrds =
        this.section(b".initrd").into_iter().chain(addons.iter().filter_map(|a| section(a.image, b".initrd")));
    for p in ucode.chain(initrds).chain([before]).filter(|p| !p.is_empty()) {
        parts[n] = p;
        n += 1;
    }
    unsafe { initrd::install(bs, &parts[..n], offer) }
}

struct Tree {
    firmware: Option<&'static [u8]>,
    /// The firmware's machine, its tree's first compatible.
    machine: Option<&'static [u8]>,
    installed: bool,
    /// CPUs wait on a spin table: Linux cannot take them back for kexec.
    spin: bool,
}

/// The DeviceTree of this image and then of each addon installed, its .dtbauto for the firmware's machine or else its
/// .dtb: the last stays.
unsafe fn install_devicetree(st: &SystemTable, bs: &BootServices, this: Pe<'static>, addons: &mut Addons) -> Tree {
    let firmware = dt::firmware(st);
    let machine = firmware.and_then(dt::compatible);
    let install = |b: Pe<'static>| {
        let auto = b.find(b".dtbauto", |d| machine.is_some() && dt::compatible(d) == machine);
        auto.or(b.section(b".dtb")).filter(|d| unsafe { dt::install(bs, d) }.is_ok())
    };
    let mut tree = install(this);
    for a in addons.iter_mut() {
        a.tree = install(Pe::whole(a.image));
        tree = a.tree.or(tree);
    }
    let spin = tree.or(firmware).is_some_and(dt::spin_table);
    Tree { firmware, machine, installed: tree.is_some(), spin }
}

/// The kernel's arguments, each part in UCS-2 with a NUL after it, or empty.
pub struct Args {
    /// The loader's.
    pub given: &'static [u16],
    /// This image's .cmdline, unless the loader gave some.
    own: &'static [u16],
    /// The addons' .cmdline.
    pub addons: &'static [u16],
    /// CPUs on a spin table: [`ONE_CPU`] goes first (psboot keeps to one CPU, and the next kernel starts them).
    pub spin: bool,
    /// [`start_option`]'s.
    start: Option<&'static [u8]>,
    /// As the boot loader, the partition it was started from (`psboot.dir=`).
    dir: Option<&'static [u8]>,
}

/// Goes first under Secure Boot, also when the arguments have it: the kernel may not see theirs, cut off or after a
/// `--` as it splits them. A second one never loosens the first.
const LOCKDOWN: &[u8] = direct::LOCKDOWN.as_bytes();
pub const ONE_CPU: &[u8] = b"nr_cpus=1";

/// The words that go first on the line, as StubOptionsAdded names them for psboot not to pass on. A `--` in the
/// arguments cannot make them init's there.
fn lead(sb: bool, spin: bool) -> Option<&'static [u8]> {
    match (sb, spin) {
        (true, true) => Some(b"lockdown=integrity nr_cpus=1"),
        (true, false) => Some(LOCKDOWN),
        (false, true) => Some(ONE_CPU),
        (false, false) => None,
    }
}

/// The option [`vars::dir_option`] gives, unless the arguments name the directory themselves.
const DIR: &[u8] = b"psboot.dir=";

impl Args {
    /// `lead`, then the arguments, a space between two parts.
    fn chars(&self, lead: Option<&'static [u8]>) -> impl Iterator<Item = u16> + '_ {
        let ascii = |t: Option<&'static [u8]>| t.into_iter().flat_map(|t| b" ".iter().chain(t)).map(|&b| b as u16);
        let text = [self.given, self.own, self.addons].into_iter().filter(|t| !t.is_empty());
        let text = text.flat_map(|t| once(b' ' as u16).chain(t.iter().copied()));
        ascii(lead).chain(text).chain(ascii(self.start)).chain(ascii(self.dir)).skip(1)
    }

    /// As the kernel's load options.
    unsafe fn set(
        &self,
        bs: &BootServices,
        kli: &mut LoadedImageProtocol,
        lead: Option<&'static [u8]>,
    ) -> Result<(), Status> {
        let len = self.chars(lead).count();
        if len > 0 {
            let w = unsafe { core::slice::from_raw_parts_mut(pages(bs, (len + 1) * 2)? as *mut u16, len + 1) };
            w.iter_mut().zip(self.chars(lead).chain(once(0))).for_each(|(w, c)| *w = c);
            kli.load_options = w.as_ptr() as *const c_void;
            kli.load_options_size = ((len + 1) * 2) as u32;
        }
        Ok(())
    }
}

/// For a key pressed at the firmware's console by now, or a pad's button held, psboot's menu without a countdown. For
/// none, where the firmware would have seen one, no menu is to show and psboot's disk is a plain one,
/// `psboot.disk_first`: psboot needs no other device then. `key` is told whether an entry may start from here
/// ([`asks::not_direct`]).
unsafe fn start_option(
    st: &SystemTable,
    bs: &BootServices,
    li: &LoadedImageProtocol,
    key: &mut Key,
    first: &First,
    alone: bool,
) -> Option<&'static [u8]> {
    unsafe {
        key.off = !first.keys;
        let (mut pressed, keyboard) = (key.now(st), has_keyboard(st, bs));
        key.not_direct = asks::not_direct(first, efi::uboot(st), keyboard).filter(|_| !alone);
        // Else psboot's Linux looks at the pads, as only it has a menu for them.
        pressed |= !pressed && !alone && key.not_direct.is_none() && key.pad(bs);
        key.pressed = pressed;
        key.menu = match () {
            _ if pressed || first.once => Shows::Once,
            _ if first.no_menu => Shows::No,
            _ => Shows::Always,
        };
        let plain = || vars::disk_first(bs, li).filter(|_| first.no_menu && first.disk_first && keyboard);
        if pressed { Some(MENU) } else { plain() }
    }
}

/// The arguments `given`, or where there are none this image's .cmdline, each as a [`line`]. Under Secure Boot a .cmdline
/// is not overridden.
unsafe fn given_or_own(
    bs: &BootServices,
    this: Pe<'static>,
    given: &'static [u16],
    sb: bool,
) -> Result<(&'static [u16], &'static [u16]), Status> {
    let cmdline = this.section(b".cmdline");
    let given = if sb && cmdline.is_some() { &[] } else { given };
    let given = unsafe { line(bs, given.len() + 1, once(given.iter().copied())) }?;
    let own = cmdline.filter(|_| given.is_empty());
    let own = unsafe { line(bs, own.map_or(0, <[u8]>::len) + 1, own.into_iter().map(decode)) }?;
    Ok((given, own))
}

unsafe fn build_cmdline(
    bs: &BootServices,
    (given, own): (&'static [u16], &'static [u16]),
    addons: &Addons,
    spin: bool,
    start: Option<&'static [u8]>,
    dir: Option<&'static [u8]>,
) -> Result<Args, Status> {
    let texts = || addons.iter().filter_map(|a| section(a.image, b".cmdline"));
    let addons = unsafe { line(bs, texts().map(|t| t.len() + 1).sum(), texts().map(decode)) }?;
    let named = |t: &[u16]| t.windows(DIR.len()).any(|w| w.iter().zip(DIR).all(|(&a, &b)| a == b as u16));
    let dir = dir.filter(|_| ![given, own, addons].into_iter().any(named));
    Ok(Args { given, own, addons, spin, start, dir })
}

/// [`text::join`]'s in memory of its own, `max` the most it can be, and a NUL after them.
unsafe fn line<P: IntoIterator<Item = u16>>(
    bs: &BootServices,
    max: usize,
    parts: impl Iterator<Item = P>,
) -> Result<&'static [u16], Status> {
    let w = unsafe { core::slice::from_raw_parts_mut(pages(bs, (max + 1) * 2)? as *mut u16, max + 1) };
    let n = text::join(w, parts);
    w[n] = 0;
    Ok(&w[..n])
}

/// The profile an "@<n>" before the arguments chooses (else 0), and the arguments after it and one space.
fn chosen(given: &[u16]) -> (usize, &[u16]) {
    let digits = given.iter().skip(1).copied().take_while(|c| (b'0' as u16..=b'9' as u16).contains(c)).count();
    let rest = &given[(1 + digits).min(given.len())..];
    if given.first() != Some(&(b'@' as u16))
        || digits == 0
        || digits > 9
        || rest.first().is_some_and(|&c| c != b' ' as u16)
    {
        return (0, given);
    }
    let n = given[1..=digits].iter().fold(0, |n, &c| n * 10 + (c - b'0' as u16) as usize);
    (n, rest.get(1..).unwrap_or(&[]))
}

const MAGIC: &str = concat!("#### LoaderInfo: psboot-stub ", env!("CARGO_PKG_VERSION"), " ####\0");

/// The version bootctl shows for the image, as systemd-stub's.
#[used]
#[unsafe(link_section = ".sdmagic")]
static SDMAGIC: [u8; MAGIC.len()] = *MAGIC.as_bytes().first_chunk().unwrap();

/// What every psboot's [`SDMAGIC`] starts with, read from this one's: bootctl before it read the section, and the
/// PS5's tools, take the first "#### LoaderInfo: " in the file for the version, so the file has it once.
fn magic_of_psboot() -> &'static [u8] {
    &SDMAGIC[.."#### LoaderInfo: psboot".len()]
}

/// A panic, or no memory left, says so on the console, and restarts after a while.
#[cfg(target_os = "uefi")]
fn restart_on_panic() {
    fn restart() {
        let st = unsafe { std::os::uefi::env::system_table().cast::<SystemTable>().as_ref() };
        efi::print(st, Text::new().ascii(b"psboot-stub: internal error, restarting\r\n").get());
        unsafe {
            if let Some(bs) = st.boot_services.as_ref() {
                let _ = (bs.stall)(10_000_000);
            }
            if let Some(rt) = st.runtime_services.as_ref() {
                (rt.reset_system)(uefi_raw::table::runtime::ResetType::COLD, Status::ABORTED, 0, null());
            }
        }
    }
    std::panic::set_hook(Box::new(|_| restart()));
    std::alloc::set_alloc_error_hook(|_| restart());
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn added_words_go_first_as_the_variable_names_them() {
        assert_eq!(lead(true, true), Some(&[LOCKDOWN, b" ", ONE_CPU].concat()[..]));
        assert_eq!((lead(true, false), lead(false, true), lead(false, false)), (Some(LOCKDOWN), Some(ONE_CPU), None));
        let utf16 = |s: &str| -> &'static [u16] { Vec::leak(s.encode_utf16().collect()) };
        let line = |given: &str, own: &str, addons: &str, sb, spin, menu: bool| {
            let start = menu.then_some(&b"psboot.menu=9"[..]);
            let args = Args { given: utf16(given), own: utf16(own), addons: utf16(addons), spin, start, dir: None };
            String::from_utf16_lossy(&args.chars(lead(sb, spin)).collect::<Vec<_>>())
        };
        let l = line("quiet -- x", "", "é=1", true, true, true);
        assert_eq!(l, "lockdown=integrity nr_cpus=1 quiet -- x é=1 psboot.menu=9");
        for given in ["lockdown=integrity", "xà-- lockdown=integrity", "a=1 lockdown=none"] {
            assert_eq!(line(given, "", "", true, false, false), format!("lockdown=integrity {given}"));
        }
        assert_eq!(line("quiet", "", "", false, true, false), "nr_cpus=1 quiet");
        assert_eq!(line("", "root=한", "", false, false, false), "root=한");
        assert_eq!(line("", "", "a=1", false, false, false), "a=1");
        assert_eq!(line("", "", "", true, false, false), "lockdown=integrity");
        assert_eq!(line("", "", "", false, false, false), "");
    }
}
