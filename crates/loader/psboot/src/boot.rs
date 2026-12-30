#[cfg(feature = "net")]
use crate::network;
use crate::search::SETTLED;
use crate::stub::Stub;
use crate::{MNT, Opts, Root, Want, bli, bls, disk, each, fail, kexec, log, measure, menu, modules, open};
use crate::{Power, plugins, policy, power, program, scratch, stop, ui};
use modules::QUIET;
pub(crate) use psboot_formats::loader::add;
use psboot_formats::loader::lacking;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// The entry picked, about to be kexec'd.
pub struct Boot {
    pub dev: PathBuf,
    /// How psboot.root= names the root.
    pub spec: String,
    pub id: String,
    pub title: String,
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    /// The entry's own, then `extra`; or as edited in the menu.
    pub options: Vec<String>,
    /// Kernel arguments from the boot loader's command line and the plugins.
    pub extra: Vec<String>,
    /// Named in errors: the entry's file.
    pub file: PathBuf,
    /// A disk's entry as it is, a signed UKI when locked down: what it boots may have secrets, the LUKS
    /// passphrases. Not one typed, edited, from a network or handed over by a plugin.
    #[cfg_attr(not(feature = "luks"), allow(dead_code))]
    pub(crate) trusted: bool,
    pub(crate) stub: Stub,
}

impl Boot {
    /// The boot of an entry with `files`, `uki`'s where it is one: for a plugin's tests.
    pub fn new(title: &str, files: (PathBuf, PathBuf, Vec<String>), uki: Option<PathBuf>) -> Boot {
        let (kernel, initrd, options) = files;
        Boot {
            dev: PathBuf::new(),
            spec: String::new(),
            id: String::new(),
            title: title.into(),
            kernel,
            initrd,
            options,
            extra: vec![],
            file: uki.clone().unwrap_or_default(),
            trusted: true,
            stub: Stub::entry(uki.map(|u| (u.clone(), u, 0))),
        }
    }

    /// What is no disk's entry as it is, on `dev` if any: typed, tried live or handed over by a plugin. `file` is
    /// named in errors.
    #[cfg_attr(not(any(feature = "commands", feature = "plugins", feature = "live")), allow(dead_code))]
    pub(crate) fn other(
        dev: PathBuf,
        title: &str,
        files: (PathBuf, PathBuf, Vec<String>),
        file: PathBuf,
        stub: Stub,
    ) -> Boot {
        let spec = dev.display().to_string();
        Boot { dev, spec, file, trusted: false, stub, ..Boot::new(title, files, None) }
    }

    /// The UKI it boots; none once it boots [`Boot::other_kernel`].
    pub fn uki_file(&self) -> Option<&Path> {
        self.stub.uki_file()
    }

    /// A signed UKI's own command line, locked down: nothing is added to it.
    pub fn sealed(&self) -> bool {
        self.stub.sealed
    }

    /// `kernel` boots in place of the entry's, with `initrd`. `way_out`: how the entry's own boots, for the message
    /// when Secure Boot refuses this one.
    pub fn other_kernel(&mut self, kernel: PathBuf, initrd: PathBuf, way_out: &'static str) {
        (self.kernel, self.initrd) = (kernel, initrd);
        self.stub.other_kernel(way_out);
    }
}

/// How long a kexec waits at most for the devices to be [`quiet`] when `psboot.kexec_device_timeout=` does not say.
const KEXEC_DEVICE_TIMEOUT: Duration = Duration::from_secs(3);

/// A kernel, its initramfs and its arguments.
pub(crate) type Files = (PathBuf, PathBuf, Vec<String>);

/// An entry as changed in its editor: what its lines boot, and the file its `linux` or `uki` names.
#[derive(Debug, PartialEq)]
pub(crate) struct Edited {
    pub files: Files,
    pub named: PathBuf,
}

/// Root `dev` mounted on /mnt, its entries, and the one whose file [`bls::loader_id`] names `name`: no other.
/// Of two by that name, the one with psboot's `id`.
pub(crate) fn entry_on(dev: &Path, name: &str, id: &str) -> Result<(Vec<(PathBuf, bls::Entry)>, usize), String> {
    mount(dev).map_err(|e| format!("cannot mount {}: {e}", dev.display()))?;
    let list = bls::mounted().entries();
    let named = |(p, e): &(PathBuf, bls::Entry)| bls::loader_id(p, e) == name;
    let same = |(p, e): &(PathBuf, bls::Entry)| bls::mounted().entry_id(p, e) == id;
    match list.iter().position(|x| named(x) && same(x)).or_else(|| list.iter().position(named)) {
        Some(at) => Ok((list, at)),
        None => {
            disk::umount(psboot_rt::MNT_C);
            Err(format!("{name} is no longer on {}", dev.display()))
        }
    }
}

/// Root `dev` mounted on /mnt, its entries, and the first one that one of `wants` names as psboot.entry= does
/// ([`Want::is`]); else the root's default ([`bls::Mounted::default`]).
pub(crate) fn picked_on(dev: &Path, wants: &[Want]) -> (Vec<(PathBuf, bls::Entry)>, usize) {
    mount(dev).unwrap_or_else(|e| failed_boot(format!("cannot mount {}: {e}", dev.display())));
    let list = bls::mounted().entries();
    if list.is_empty() {
        failed_boot(format!("no BLS entries on {}", dev.display()));
    }
    let local = disk::Kind::of(dev) == disk::Kind::Disk;
    let id = bls::mounted().entry_ids();
    let known = |(p, e): &(PathBuf, bls::Entry)| {
        let dead = e.tries.is_some_and(|t| t.0 == 0);
        (!(local && e.missing)).then(|| (id(p, e), bls::loader_id(p, e), dead))
    };
    let at = wants.iter().find_map(|w| menu::place(&list, w, known)).unwrap_or_else(|| {
        if let Some(w) = wants.first() {
            if open::picked().is_some() {
                failed_boot(format!("no BLS entry {} on {}", w.name, dev.display()));
            }
            log!("no BLS entry {}; booting the default one", w.name);
        }
        bls::mounted().default(&list)
    });
    (list, at)
}

/// The hidden menu was not asked for as psboot started: [`late_key_menu`] looks for a key again.
pub(crate) static LATE: AtomicBool = AtomicBool::new(false);

/// psboot again, with the boot menu, for a key held when the entry is about to start: on a keyboard that came after
/// [`held`] looked (USB ones after a warm reboot, a Mac's seconds late).
///
/// [`held`]: crate::held
fn late_key_menu() {
    if !LATE.swap(false, Ordering::Relaxed) || !ui::key_down() {
        return;
    }
    log!("a key is held: the boot menu");
    fs::write(scratch::AGAIN, "").ok();
    stop();
    let mut args = std::env::args_os();
    let name = args.next().unwrap_or_else(|| "psboot".into());
    let e = Command::new("/proc/self/exe").arg0(name).args(args).exec();
    fail(format!("cannot start psboot again: {e}"))
}

/// Waits until the devices are [`quiet`], [`kexec_device_timeout`] at most in all its calls: a kexec in the middle
/// of a device's start (a USB-C port's and the adapter behind it, the built-in keyboard's) leaves it half set up to
/// the next kernel, which may not bring it up then.
fn device_wait() {
    static WAITED_MS: AtomicU64 = AtomicU64::new(0);
    let asked = psboot_core::option("kexec_device_timeout");
    let most = kexec_device_timeout(asked.as_deref());
    let most = most.saturating_sub(Duration::from_millis(WAITED_MS.load(Ordering::Relaxed)));
    let own_uefi = program::startable();
    // Each time: the driver may come during the wait.
    let still = || {
        let type_c = Path::new("/sys/module/typec").exists();
        !modules::settled(quiet(modules::disks_only(), asked.is_some(), own_uefi, type_c))
    };
    let start = Instant::now();
    if !most.is_zero() && still() {
        log!("devices are still coming: the kexec waits for them, {} s at most", most.as_secs_f32().ceil());
    }
    while start.elapsed() < most && still() {
        sleep(Duration::from_millis(50));
    }
    WAITED_MS.fetch_add(start.elapsed().as_millis() as u64, Ordering::Relaxed);
}

/// How long no device may have come or gone and no driver loaded before the kexec. [`SETTLED`] where one may be
/// left half set up: where psboot drives the USB-C ports itself (`type_c`), on a machine without a UEFI of its own
/// (a Mac, a PS5, a board), and when the option is `asked` for. Else [`QUIET`]:
/// the next kernel sets every device up anew, and [`late_key_menu`] asks a keyboard that was being found.
///
/// With the disks' drivers alone, no other device was touched: none, whatever the machine.
fn quiet(disks_only: bool, asked: bool, own_uefi: bool, type_c: bool) -> Duration {
    if disks_only {
        return Duration::ZERO;
    }
    if asked || !own_uefi || type_c { SETTLED } else { QUIET }
}

/// `psboot.kexec_device_timeout=` in seconds, else [`KEXEC_DEVICE_TIMEOUT`].
fn kexec_device_timeout(v: Option<&str>) -> Duration {
    v.and_then(|v| v.parse().ok()).map_or(KEXEC_DEVICE_TIMEOUT, Duration::from_secs)
}

/// Boots the entry chosen, on its root on /mnt.
pub(crate) fn boot_entry(o: &Opts, roots: &[Root], args: &[String], c: menu::Chosen) -> ! {
    bli::report(&c.list, &menu::item_ids(), &c.list[c.at]);
    launch(chosen(o, roots, args, c).unwrap_or_else(|e| failed_boot(e)))
}

/// What the entry chosen boots, its files fetched and read. An EFI program is started here: its error is why not.
fn chosen(o: &Opts, roots: &[Root], args: &[String], c: menu::Chosen) -> Result<Boot, String> {
    let (conf, e) = &c.list[c.at];
    let dev = c.dev;
    if let Some(ask) = &e.confirm {
        // Without a menu there may be no driver for the keyboard yet.
        modules::all();
        let title = bls::title(conf, e);
        if !ui::confirm(crate::title(), &format!("Boot {title}?"), ask) {
            back(format!("{title} not booted"));
        }
    }
    if e.program {
        let file = e.efi.as_deref().and_then(|f| bls::mounted().resolve(f));
        let Some(file) = file.as_deref().and_then(|f| f.strip_prefix(MNT).ok()) else {
            return Err(format!("EFI program of {} not found", conf.display()));
        };
        let (title, file) = (bls::title(conf, e), file.to_string_lossy());
        let _told = e.one_shot.as_deref().map(bli::Told::entry).transpose()?;
        return Err(program::start(&title, &dev, Path::new(MNT), &file, &e.options.join(" ")));
    }
    if let Some(look) = &c.look {
        ui::logo_entry(look);
    }
    // Locked down, a UKI is verified whole below; a Type #1 entry's initrd and arguments are not.
    let from_disk = disk::Kind::of(&dev) == disk::Kind::Disk && e.uki_url.is_none();
    let trusted = c.edited.is_none() && from_disk && (!policy().locked || bls::mounted().uki_file(e).is_some());
    let e = &uki_url(e.clone())?;
    let own = c.edited.as_ref().is_none_or(|n| boots_own(bls::mounted(), e, &n.named));
    let (kernel, initrd, options, extra, stub) = match c.edited {
        Some(Edited { files: (kernel, initrd, options), named }) if !own => {
            log!("{} is not the entry's: without its DeviceTree and what goes with its UKI", named.display());
            (kernel, initrd, options, vec![], Stub::entry(None))
        }
        edited => {
            for p in plugins() {
                p.fetch(&dev, &bls::entry_files(e))?;
            }
            let uki = bls::mounted().uki_file(e);
            let image = uki
                .as_deref()
                .map(|u| measure::staged_checked(u, scratch::UKI).map_err(|err| format!("{}: {err}", u.display())));
            let image = image.transpose()?;
            let read = &bls::Entry { file: image.clone().or_else(|| e.file.clone()), ..e.clone() };
            let checks = uki.as_deref().zip(image.as_deref()).filter(|_| policy().locked);
            let whole = checks.is_some();
            let (kernel, initrd, own) = match (checks, &edited) {
                (Some((u, i)), _) => signed(u, i, e.profile),
                (None, Some(Edited { files: (k, i, _), .. })) if uki.is_none() => Ok((k.clone(), i.clone(), None)),
                _ => bls::mounted().boot_files(conf, read, Path::new(psboot_rt::SCRATCH)).map(|(k, i)| (k, i, None)),
            }?;
            // The editor split the UKI into the same files, of its first profile: its initrd is that one, or the lines'.
            let (initrd, edited) = edited.map_or((initrd, None), |n| (n.files.1, Some(n.files.2)));
            let mut stub = Stub::entry(uki.zip(image).map(|(u, i)| (u, i, e.profile)));
            stub.give(e.extra.iter().filter_map(|p| extra(p)).collect());
            stub.sealed = own.is_some();
            stub.signed = whole.then(|| kernel.clone());
            stub.tree = devicetree(read)?;
            // The lines have the extra arguments already.
            let complete = stub.sealed || edited.is_some();
            let (initrd, own) = stub.files(initrd, edited.or(own).unwrap_or_else(|| bls::options(e)));
            let (options, extra) = if complete { (own, vec![]) } else { arguments(o, args, &dev, own) };
            (kernel, initrd, options, extra, stub)
        }
    };
    let spec = roots.iter().find(|r| r.dev == dev).map_or_else(|| dev.display().to_string(), |r| r.spec.clone());
    let (id, title) = (bls::mounted().entry_id(conf, e), bls::title(conf, e));
    Ok(Boot { spec, id, title, dev, kernel, initrd, options, extra, file: conf.clone(), trusted, stub })
}

/// The file an entry names `path` for its UKI; without it the UKI boots all the same, as with systemd-boot.
fn extra(path: &str) -> Option<PathBuf> {
    let file = bls::mounted().resolve(path);
    if file.is_none() {
        log!("extra {path}: not found, left out");
    }
    file
}

/// Whether `named`, the file an edited entry's `linux` or `uki` names, is the one that `e` on `root` boots.
fn boots_own(root: bls::Mounted, e: &bls::Entry, named: &Path) -> bool {
    let own = root.uki_file(e).or_else(|| root.resolve(&e.linux));
    own.and_then(|f| bls::file_id(&f)).is_some_and(|f| bls::file_id(named) == Some(f))
}

pub(crate) const TREE_NOT_TAKEN: &str = "only arm64 kernels take one, and not when locked down";

/// Whether the next kernel takes a DeviceTree: it goes through kexec_load, which lockdown refuses.
pub(crate) fn tree_taken() -> bool {
    cfg!(target_arch = "aarch64") && !policy().locked
}

/// The entry's own DeviceTree for the next kernel, as systemd-boot installs one: its `devicetree`, which must
/// be there, else its UKI's .dtb.
fn devicetree(e: &bls::Entry) -> Result<Option<Vec<u8>>, String> {
    let taken = tree_taken();
    let tree = match (&e.devicetree, bls::mounted().uki_file(e)) {
        (Some(_), _) if !taken => {
            log!("the entry's devicetree is left out: {TREE_NOT_TAKEN}");
            None
        }
        (Some(p), _) => {
            let file = bls::mounted().resolve(p).ok_or_else(|| io::Error::other("not found"));
            let tree = file.and_then(|f| psboot_rt::read_file(f, psboot_core::uki::DTB_MAX));
            Some(tree.map_err(|err| format!("devicetree {p}: {err}"))?)
        }
        (None, Some(u)) if taken => psboot_core::uki::dtb(&u, e.profile, psboot_core::chid::Machine::this())
            .unwrap_or_else(|err| {
                log!("{}: its DeviceTree: {err}; booting with the firmware's", u.display());
                None
            }),
        _ => None,
    };
    if tree.is_some() && !e.overlays.is_empty() {
        log!("the entry's devicetree-overlay is left out: psboot does not apply overlays");
    }
    Ok(tree)
}

/// An entry's `uki-url` fetched to a file, which it then boots.
fn uki_url(e: bls::Entry) -> Result<bls::Entry, String> {
    let Some(url) = e.uki_url.clone() else { return Ok(e) };
    #[cfg(feature = "net")]
    {
        let to = Path::new(psboot_rt::SCRATCH).join(scratch::UKI_URL);
        log!("fetching {url}");
        network::fetch(&url, &to)?;
        Ok(bls::Entry { file: Some(to), ..e })
    }
    #[cfg(not(feature = "net"))]
    Err(format!("{url}: psboot is built without the network"))
}

/// A UKI as the firmware starts one under Secure Boot: its kernel and initrd when a Secure Boot key signed it,
/// and its own command line when it has one, which systemd-stub then takes in place of the entry's options.
fn signed(uki: &Path, image: &Path, profile: u32) -> Result<(PathBuf, PathBuf, Option<Vec<String>>), String> {
    let at = |e: io::Error| format!("{}: {e}", uki.display());
    // Read once: what is checked is what boots.
    let b = psboot_rt::open_file(image, 0).and_then(|f| psboot_rt::read_all(f, psboot_rt::room())).map_err(at)?;
    psboot_sig::pe::verify(&b)
        .and_then(|()| psboot_sig::sbat::verify(&b))
        .map_err(|e| format!("Secure Boot refused {}: {e}", uki.display()))?;
    let mut f = io::Cursor::new(&b);
    let own = psboot_core::uki::info_at(&mut f, profile).map_err(at)?.cmdline;
    let to = Path::new(psboot_rt::SCRATCH).join(scratch::SIGNED);
    let (kernel, initrd) = psboot_core::uki::split_at(&mut f, &to, profile).map_err(at)?;
    Ok((kernel, initrd, (!own.is_empty()).then(|| own.split_whitespace().map(String::from).collect())))
}

/// Boots `b`: the plugins change it, one may boot it its own way, else it is kexec'd.
pub(crate) fn launch(mut b: Boot) -> ! {
    device_wait();
    late_key_menu();
    bli::forget_counted();
    if let Some(a) = b.stub.before(&b.dev, &b.file) {
        add(&mut b.options, [a.clone()]);
        b.extra.push(a);
    }
    let more = bli::one_shot_args().to_vec();
    each(|p| p.prepare(&mut b));
    add(&mut b.options, more);
    log!("booting {}", b.title);
    if !b.extra.is_empty() {
        log!("extra kernel arguments: {}", b.extra.join(" "));
    }
    each(|p| p.boot(&b));
    exec_boot(&b, &b.initrd, &b.options.join(" "))
}

/// Kexecs `b` with this initrd and command line, which a plugin may have added to.
pub(crate) fn exec_boot(b: &Boot, initrd: &Path, cmdline: &str) -> ! {
    let staged =
        |f: &Path, name| measure::staged(f, name).unwrap_or_else(|e| failed_boot(format!("{}: {e}", f.display())));
    let (loaded, initrd) = (staged(&b.kernel, scratch::KERNEL), staged(initrd, scratch::INITRD));
    let loaded = checked(b, &b.kernel, loaded);
    let measured = || b.stub.loaded(&loaded, &initrd, cmdline);
    let before = || {
        device_wait();
        stop();
        forget_volumes(b);
        bli::exec_time();
    };
    let let_go = std::cell::Cell::new(false);
    let last = || {
        let_go.set(true);
        each(|p| p.kexec())
    };
    let err = kexec::exec(&loaded, &initrd, cmdline, b.stub.tree.as_deref(), &measured, &before, &last).unwrap_err();
    // What a plugin let go of for the kexec (a Mac's USB-C ports) no menu has again.
    if let_go.get() {
        let because = "the plugins let go of the machine for the kexec";
        restart(format!("kexec failed for {}: {err}", b.file.display()), because);
    }
    let unsigned = matches!(
        err.raw_os_error(),
        Some(libc::EPERM | libc::EKEYREJECTED | libc::ENOKEY | libc::EBADMSG | libc::ENODATA)
    );
    if unsigned && policy().locked {
        failed_boot(format!(
            "kexec refused {} ({err}): the kernel is locked down (Secure Boot) and loads only kernels signed by \
             a key it trusts: built in, in the firmware's db, or in shim's MOK list{}",
            b.kernel.display(),
            way_out(b)
        ));
    }
    failed_boot(format!("kexec failed for {}: {err}", b.file.display()))
}

/// How to boot the entry whose other kernel was refused.
fn way_out(b: &Boot) -> String {
    b.stub.way_out.map(|w| format!(". {w}")).unwrap_or_default()
}

/// Before the kexec of an entry that gets no passphrase, its kernel and initrd loaded: the volumes psboot opened
/// close (which wipes their keys in the kernel), after what psboot mounted from them; the passphrases go, and the
/// initrd that had them. The next system then finds none of them in memory. What fails is said; the boot goes on.
fn forget_volumes(_b: &Boot) {
    #[cfg(feature = "luks")]
    {
        use psboot_dm::{dm, luks};
        if !luks::kept() {
            return;
        }
        forget_wrapped();
        if _b.initrd == Path::new(luks::KEYED) {
            return;
        }
        log!("closing the volumes psboot opened: {} gets no passphrase", _b.title);
        for e in dm::remove_made() {
            log!("{e}: stays");
        }
        if let Err(e) = luks::forget() {
            log!("{}: {e}", luks::KEYED);
        }
    }
}

/// The copy of an initrd made under U-Boot, of this boot or of one that failed, goes too: it has the passphrases it had.
#[cfg(feature = "luks")]
fn forget_wrapped() {
    #[cfg(feature = "uefi")]
    if let Err(e) = psboot_uboot::forget_in(Path::new(scratch::EFI)) {
        log!("{}: {e}", scratch::EFI);
    }
}

/// `kernel` as kexec is to load it: under Secure Boot the copy checked as shim checks a loader's kernel. Its
/// signature is the kernel's to check when that is locked down; no kexec checks SBAT. `given`, before it was staged,
/// is not checked again when it is the kernel of a UKI checked whole.
fn checked(b: &Boot, given: &Path, kernel: PathBuf) -> PathBuf {
    if !policy().locked || b.stub.signed.as_deref() == Some(given) {
        return kernel;
    }
    let refused =
        |e: String| -> ! { failed_boot(format!("Secure Boot refused {}: {e}{}", kernel.display(), way_out(b))) };
    let read = psboot_rt::open_file(&kernel, 0).and_then(|f| psboot_rt::read_all(f, psboot_rt::room()));
    let image = read.unwrap_or_else(|e| refused(e.to_string()));
    if !kexec::kernel_locked_down()
        && let Err(e) = psboot_sig::pe::verify(&image)
    {
        refused(format!("{e} (the kernel is not locked down: psboot checks what it boots)"));
    }
    let to = Path::new(psboot_rt::SCRATCH).join(scratch::CHECKED);
    fs::create_dir_all(psboot_rt::SCRATCH)
        .and_then(|()| fs::write(&to, &image))
        .and_then(|()| match pe(image, &to)? {
            Some(pe) => psboot_sig::sbat::verify(&pe),
            None => Ok(()),
        })
        .unwrap_or_else(|e| refused(e.to_string()));
    to
}

/// The PE file in a kernel's `image`, which is in `file` too: itself (an EFI zboot image's `.sbat` is not in what it
/// unpacks to), or what a gzip holds, as arm64's may be. None for another kind, which has no `.sbat`.
fn pe(image: Vec<u8>, file: &Path) -> io::Result<Option<Vec<u8>>> {
    let image = match image.starts_with(&[0x1f, 0x8b]) {
        true => fs::read(psboot_core::image::plain(file, file.parent().unwrap_or(Path::new("/")))?)?,
        false => image,
    };
    Ok(image.starts_with(b"MZ").then_some(image))
}

/// The entry did not start, for `why`: back to the menu, or the restart loader.conf's reboot-on-error asks
/// for, after [`RESTART_AFTER`] as systemd-boot's.
pub fn failed_boot(why: String) -> ! {
    if !bli::restart_on_error() {
        back(why);
    }
    fs::write(scratch::AGAIN, "").ok();
    restart(why, "loader.conf: reboot-on-error")
}

/// To the menu, for `why`.
fn back(why: String) -> ! {
    fs::write(scratch::AGAIN, "").ok();
    fail(why)
}

/// How long `why` a boot failed stays on the console before the machine restarts.
const RESTART_AFTER: Duration = Duration::from_secs(5);

/// Restarts the machine after [`RESTART_AFTER`], with `why` and `because` on the console until then.
fn restart(why: String, because: &str) -> ! {
    ui::quiet(false);
    log!("{why}");
    log!("restarting in {}s ({because})", RESTART_AFTER.as_secs());
    sleep(RESTART_AFTER);
    fail(power(Power::Restart))
}

/// Read-only, its journal replayed; without that on a read-only device (LVM, LUKS), which cannot, and when the
/// system hibernated ([`disk::hibernated_for`]).
pub(crate) fn mount(dev: &Path) -> io::Result<()> {
    disk::mount(dev, libc::MS_RDONLY).or_else(|_| disk::peek(dev))
}

/// The entry's kernel arguments, and after them the extra ones: from the boot
/// loader's command line, the plugins' `args`, and root= if none.
pub(crate) fn arguments(o: &Opts, args: &[String], dev: &Path, mut options: Vec<String>) -> (Vec<String>, Vec<String>) {
    let key = psboot_core::config::key;
    let given = |a: &String| o.pass.iter().any(|x| key(x) == key(a));
    let mut extra = lacking(&options, o.pass.iter().chain(args.iter().filter(|a| !given(a))));
    if !options.iter().chain(&extra).any(|a| a.starts_with("root=")) {
        extra.extend(disk::gpt_auto_root(dev).map(|r| format!("root={r}")));
    }
    add(&mut options, extra.iter().cloned());
    (options, extra)
}

/// The kernel arguments the entry `e` on the root `dev` boots with. `args`: every plugin's [`crate::Plugin::arguments`].
pub fn entry_options(dev: &Path, e: &bls::Entry, args: &[String]) -> Vec<String> {
    arguments(&crate::opts(), args, dev, bls::options(e)).0
}

mod switch;
#[cfg(feature = "plugins")]
pub(crate) use switch::switch;

#[cfg(test)]
mod tests {
    use super::switch::unpack_over;
    use super::*;

    #[test]
    fn the_kexec_device_timeout_as_the_option_says() {
        assert_eq!(kexec_device_timeout(None), Duration::from_secs(3));
        assert_eq!(kexec_device_timeout(Some("10")), Duration::from_secs(10));
        assert_eq!(kexec_device_timeout(Some("0")), Duration::ZERO);
        assert_eq!(kexec_device_timeout(Some("x")), Duration::from_secs(3));
    }

    #[test]
    fn a_short_quiet_only_where_no_device_stays_half_set_up() {
        assert_eq!(quiet(false, false, true, false), QUIET);
        assert_eq!(quiet(true, true, false, true), Duration::ZERO);
        for (asked, own_uefi, type_c) in [(true, true, false), (false, false, false), (false, true, true)] {
            assert_eq!(quiet(false, asked, own_uefi, type_c), SETTLED);
        }
    }

    #[test]
    fn the_pe_file_in_a_kernel() {
        let d = std::env::temp_dir().join(format!("psboot-pe-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let f = d.join("vmlinuz");
        let found = |b: &[u8]| {
            fs::write(&f, b).unwrap();
            pe(b.to_vec(), &f)
        };
        let zboot = [&b"MZ\0\0zimg"[..], &[0; 24]].concat();
        assert_eq!(found(&zboot).unwrap(), Some(zboot));
        // gzip's of "MZkernel".
        let gzip = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\x03\xf3\x8d\xca\x4e\x2d\xca\x4b\xcd\x01\x00\xa4\x85\x0f\xbc\x08\x00\x00\x00";
        assert_eq!(found(gzip).unwrap().as_deref(), Some(&b"MZkernel"[..]));
        assert!(found(&gzip[..12]).is_err());
        assert_eq!(found(b"\x7fELF").unwrap(), None);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_edited_entry_with_its_own_kernel() {
        let d = std::env::temp_dir().join(format!("psboot-edited-{}", std::process::id()));
        fs::create_dir_all(d.join("EFI/Linux")).unwrap();
        for f in ["vmlinuz", "other", "EFI/Linux/a.efi"] {
            fs::write(d.join(f), f).unwrap();
        }
        let linux = bls::Entry { linux: "/vmlinuz".into(), ..Default::default() };
        let uki = bls::Entry { efi: Some("/EFI/Linux/a.efi".into()), ..Default::default() };
        let own = |e, named: &str| boots_own(bls::Mounted(&d), e, &d.join(named));
        assert_eq!(
            ["vmlinuz", "other", "EFI/Linux/a.efi", "none"].map(|f| own(&linux, f)),
            [true, false, false, false]
        );
        assert_eq!(["vmlinuz", "EFI/Linux/a.efi"].map(|f| own(&uki, f)), [false, true]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn extra_arguments_stay_the_kernels() {
        let s = |w: &[&str]| w.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let o = Opts { pass: s(&["quiet", "root=/dev/x"]), ..Default::default() };
        let (options, extra) = arguments(&o, &s(&["a=1", "quiet"]), Path::new("/"), s(&["ro", "--", "single"]));
        assert_eq!(extra, ["quiet", "root=/dev/x", "a=1"]);
        assert_eq!(options, ["ro", "quiet", "root=/dev/x", "a=1", "--", "single"]);
        let mut options = s(&["ro"]);
        add(&mut options, s(&["psboot.counted=u:/x"]));
        assert_eq!(options, ["ro", "psboot.counted=u:/x"]);
    }

    #[test]
    fn an_initrd_that_does_not_unpack_leaves_the_root() {
        use psboot_formats::cpio::{Entry, FILE, write};
        let d = std::env::temp_dir().join(format!("psboot-switch-{}", std::process::id()));
        let (root, initrd, staged) = (d.join("root"), d.join("initrd"), d.join("root/staged"));
        fs::create_dir_all(root.join("usr/lib")).unwrap();
        std::os::unix::fs::symlink("usr/lib", root.join("lib")).unwrap();
        fs::write(root.join("init"), "old").unwrap();
        let file = |name, data| Entry::new(name, FILE | 0o755, data);
        // What is no archive after its first file, and a file where the root has a directory.
        let mut cut = write([file("init", b"new")]).unwrap();
        cut.extend([b'x'; 128]);
        for bad in [cut, write([file("init", b"new"), file("usr", b"")]).unwrap()] {
            fs::write(&initrd, bad).unwrap();
            assert!(unpack_over(&initrd, &root, &staged).is_err());
            assert_eq!(fs::read(root.join("init")).unwrap(), b"old");
            assert!(!staged.exists());
        }
        fs::write(&initrd, write([file("init", b"new"), file("lib/m", b"m"), file("etc/x", b"x")]).unwrap()).unwrap();
        unpack_over(&initrd, &root, &staged).unwrap();
        let read = |f: &str| fs::read(root.join(f)).unwrap();
        assert_eq!((read("init"), read("usr/lib/m"), read("etc/x")), (b"new".to_vec(), b"m".to_vec(), b"x".to_vec()));
        assert!(!staged.exists());
        fs::remove_dir_all(d).unwrap();
    }
}
