//! psboot's UKI stub, systemd-stub compatible: starts .linux with its .initrd and any initrd a loader registered
//! before it, the arguments given (else .cmdline), addons, .ucode and DeviceTrees; with `chain`, PsbootChain's image.
#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

mod addon;
#[cfg(feature = "chain")]
mod chain;
mod console;
mod devpath;
mod drivers;
mod dt;
mod efi;
#[cfg(target_arch = "x86_64")]
mod handover;
mod initrd;
mod measure;
mod pe;
mod security;
mod text;
mod time;
mod tpm;
#[cfg(all(feature = "uboot", target_arch = "x86_64"))]
mod uboot;
mod vars;
#[cfg(feature = "chain")]
mod vfat;
#[cfg(feature = "chain")]
mod wim;

use addon::Addons;
use core::ffi::c_void;
use core::iter::once;
use core::ptr::{null, null_mut};
use efi::pages;
use pe::{Pe, loaded, section};
use psboot_chain::ucs2::decode;
use text::Text;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Handle, Status, guid};

#[unsafe(export_name = "efi_main")]
unsafe extern "efiapi" fn main(image: Handle, st: *const SystemTable) -> Status {
    let start = time::ticks();
    unsafe { SYSTEM = st };
    #[cfg(all(feature = "uboot", target_arch = "x86_64"))]
    unsafe {
        uboot::find(&*st)
    };
    step(1);
    let s = unsafe { run(image, st, start) }.unwrap_or_else(|s| s);
    step(6);
    s
}

fn step(n: u8) {
    #[cfg(all(feature = "uboot", target_arch = "x86_64"))]
    uboot::step(n);
    #[cfg(not(all(feature = "uboot", target_arch = "x86_64")))]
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
    #[cfg(feature = "chain")]
    if let Some(s) = unsafe { chain::take(table, bs, image) } {
        return Ok(s);
    }
    let li = unsafe { efi::protocol::<LoadedImageProtocol>(bs, image, &LoadedImageProtocol::GUID) };
    let li = unsafe { &*li.ok_or(Status::LOAD_ERROR)? };
    let (profile, given) = chosen(unsafe { load_options(bs, image, li) });
    let this = Pe::profile(unsafe { loaded(li) }, profile).ok_or(Status::NOT_FOUND)?;
    let linux = this.section(b".linux").ok_or(Status::LOAD_ERROR)?;
    let role = unsafe { vars::export(table, bs, li, profile, start) };
    // Under Secure Boot only what was verified: this image's sections, the drivers' and the addons'.
    let sb = efi::enforced(table);
    // Before the drivers and the console mode, which take their time.
    let menu = role == Role::Loader && unsafe { console::key(table, bs) };
    let dir = if role == Role::Loader { unsafe { vars::dir_option(bs, li) } } else { None };
    if role == Role::Loader {
        unsafe { drivers::load(table, bs, image, li, sb) };
        unsafe { console::set(table, bs, li) };
    }
    let mut addons = unsafe { addon::load(table, bs, image, li, sb, this.section(b".uname")) };
    step(2);
    // Not the PE entry: Linux's EFI stub would leave an INITRD table that kernels kexec'd later wipe (handover.rs).
    #[cfg(target_arch = "x86_64")]
    let handover = psboot_chain::uki::handover(linux);
    #[cfg(not(target_arch = "x86_64"))]
    let handover: Option<usize> = None;
    unsafe { assemble_initrd(bs, this, &addons, sb, handover.is_none()) }?;
    let tree = unsafe { install_devicetree(table, bs, this, &mut addons) };
    step(3);
    let kernel = unsafe { security::load(bs, image, null(), linux, sb, true) }?;
    step(4);
    let kli = unsafe { efi::protocol::<LoadedImageProtocol>(bs, kernel, &LoadedImageProtocol::GUID) };
    let kli = unsafe { &mut *kli.ok_or(Status::LOAD_ERROR)? };
    let args = unsafe { build_cmdline(bs, this, given, sb, &addons, tree.spin, menu, dir) }?;
    let lockdown = sb && !locks_down(args.chars(None));
    let lead = lead(lockdown, args.spin);
    // Not named, lockdown=integrity reaches the next kernel too, where it is at worst stricter.
    if !unsafe { vars::added(table, lead) } && lockdown {
        efi::print(
            table,
            Text::new().ascii(b"psboot-stub: StubOptionsAdded not set; lockdown=integrity is passed on\r\n").get(),
        );
    }
    unsafe { args.set(bs, kli, lead) }?;
    if role == Role::Stub {
        let (image, params) = unsafe { measure::measure(bs, this, profile, tree.machine, &args, &addons) };
        unsafe { vars::measured(table, image, params, false) };
        // As the loader psboot sets them again: removing them first would only be two more writes to NVRAM.
        unsafe { vars::forget_earlier(table, bs) };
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
    for p in ucode.chain(initrds) {
        parts[n] = p;
        n += 1;
    }
    parts[n] = before;
    unsafe { initrd::install(bs, &parts[..=n], offer) }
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
    /// For a key pressed at the firmware's console, psboot's menu without a countdown.
    menu: Option<&'static [u8]>,
    /// As the boot loader, the partition it was started from (`psboot.dir=`).
    dir: Option<&'static [u8]>,
}

/// Goes first under Secure Boot, where nothing locks the kernel down.
const LOCKDOWN: &[u8] = b"lockdown=integrity";
pub const ONE_CPU: &[u8] = b"nr_cpus=1";

/// The words that go first on the line, as StubOptionsAdded names them for psboot not to pass on. A `--` in the
/// arguments cannot make them init's there.
fn lead(lockdown: bool, spin: bool) -> Option<&'static [u8]> {
    match (lockdown, spin) {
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
        ascii(lead).chain(text).chain(ascii(self.menu)).chain(ascii(self.dir)).skip(1)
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

/// Under Secure Boot a .cmdline is not overridden.
#[allow(clippy::too_many_arguments)]
unsafe fn build_cmdline(
    bs: &BootServices,
    this: Pe<'static>,
    given: &'static [u16],
    sb: bool,
    addons: &Addons,
    spin: bool,
    menu: bool,
    dir: Option<&'static [u8]>,
) -> Result<Args, Status> {
    let cmdline = this.section(b".cmdline");
    let given = if sb && cmdline.is_some() { &[] } else { given };
    let given = unsafe { line(bs, given.len() + 1, once(given.iter().copied())) }?;
    let own = cmdline.filter(|_| given.is_empty());
    let own = unsafe { line(bs, own.map_or(0, <[u8]>::len) + 1, own.into_iter().map(decode)) }?;
    let texts = || addons.iter().filter_map(|a| section(a.image, b".cmdline"));
    let addons = unsafe { line(bs, texts().map(|t| t.len() + 1).sum(), texts().map(decode)) }?;
    let named = |t: &[u16]| t.windows(DIR.len()).any(|w| w.iter().zip(DIR).all(|(&a, &b)| a == b as u16));
    let dir = dir.filter(|_| ![given, own, addons].into_iter().any(named));
    let menu = menu.then_some(&b"psboot.menu=18446744073709551615"[..]);
    Ok(Args { given, own, addons, spin, menu, dir })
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

/// Whether a kernel argument before any "--" locks the kernel down: such a word of its own, unquoted.
fn locks_down(line: impl Iterator<Item = u16>) -> bool {
    const LOCKS: [&[u8]; 2] = [b"lockdown=integrity", b"lockdown=confidentiality"];
    let (mut word, mut n, mut quoted) = ([0u16; 24], 0, false);
    for c in line.chain(once(b' ' as u16)) {
        quoted ^= c == b'"' as u16;
        if quoted || !(c < 0x80 && (c as u8 == 0x0b || (c as u8).is_ascii_whitespace())) {
            if let Some(w) = word.get_mut(n) {
                *w = c;
            }
            n += 1;
            continue;
        }
        let is = |t: &[u8]| n == t.len() && word.iter().zip(t).all(|(&a, &b)| a == b as u16);
        if is(b"--") {
            return false;
        }
        if LOCKS.iter().any(|&t| is(t)) {
            return true;
        }
        n = 0;
    }
    false
}

/// The profile an "@<n>" before the arguments chooses (else 0), and the arguments after it and one space.
fn chosen(given: &[u16]) -> (usize, &[u16]) {
    let digits = given.iter().skip(1).take_while(|c| (b'0' as u16..=b'9' as u16).contains(c)).count();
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

/// For the panic handler.
static mut SYSTEM: *const SystemTable = null();

/// Says so on the console, and restarts after a while.
#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    if let Some(st) = unsafe { SYSTEM.as_ref() } {
        // Not the message: its locations would bring the build's paths into the image.
        let t = *text::Text::new().ascii(b"psboot-stub: internal error, restarting\r\n");
        unsafe {
            if !st.stdout.is_null() {
                let _ = ((*st.stdout).output_string)(st.stdout, t.get().as_ptr());
            }
            if let Some(bs) = st.boot_services.as_ref() {
                let _ = (bs.stall)(10_000_000);
            }
            if let Some(rt) = st.runtime_services.as_ref() {
                (rt.reset_system)(uefi_raw::table::runtime::ResetType::COLD, Status::ABORTED, 0, null());
            }
        }
    }
    loop {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockdown_is_added_unless_an_argument_locks_down() {
        let locks = |s: &str| locks_down(s.encode_utf16());
        assert!(locks("quiet lockdown=integrity") && locks("lockdown=confidentiality\tquiet"));
        assert!(!locks("") && !locks("quiet loglevel=3"));
        // The kernel takes none of these as lockdown.
        assert!(!locks("lockdown=none") && !locks("lockdown=integrityx") && !locks("xlockdown=integrity"));
        assert!(!locks("a=\"b lockdown=integrity\"") && !locks("\"lockdown=integrity\""));
        assert!(!locks("quiet -- lockdown=integrity"), "init's");
        assert!(locks("lockdown=integrity -- x"));
    }

    #[test]
    fn added_words_go_first_as_the_variable_names_them() {
        assert_eq!(lead(true, true), Some(&[LOCKDOWN, b" ", ONE_CPU].concat()[..]));
        assert_eq!((lead(true, false), lead(false, true), lead(false, false)), (Some(LOCKDOWN), Some(ONE_CPU), None));
        let utf16 = |s: &str| -> &'static [u16] { Vec::leak(s.encode_utf16().collect()) };
        let line = |given: &str, own: &str, addons: &str, lockdown, spin, menu: bool| {
            let menu = menu.then_some(&b"psboot.menu=9"[..]);
            let args = Args { given: utf16(given), own: utf16(own), addons: utf16(addons), spin, menu, dir: None };
            String::from_utf16_lossy(&args.chars(lead(lockdown, spin)).collect::<Vec<_>>())
        };
        let l = line("quiet -- x", "", "é=1", true, true, true);
        assert_eq!(l, "lockdown=integrity nr_cpus=1 quiet -- x é=1 psboot.menu=9");
        assert_eq!(line("quiet", "", "", false, true, false), "nr_cpus=1 quiet");
        assert_eq!(line("", "root=한", "", false, false, false), "root=한");
        assert_eq!(line("", "", "a=1", false, false, false), "a=1");
        assert_eq!(line("", "", "", true, false, false), "lockdown=integrity");
        assert_eq!(line("", "", "", false, false, false), "");
    }
}
