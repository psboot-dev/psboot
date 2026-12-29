//! psbootctl: psboot on an ESP from Linux, and what it boots next; `usage()` says how. It comes in psboot.efi:
//! `sh psboot.efi <command>` puts it in /usr/local/bin and runs it.
mod bios;
mod bootvar;
mod count;
mod logo;
mod m1n1;
mod setup;
mod update;

use psboot_core::{config, uki};
use psboot_formats::loader::config_words;
use psboot_rt::efivar;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use update::{BEFORE, copies, machine_of, other_machine, plugins, signed, update, version_of};

type Result<T = ()> = std::result::Result<T, String>;

#[cfg(target_arch = "x86_64")]
const REMOVABLE: &str = "EFI/BOOT/BOOTX64.EFI";
#[cfg(target_arch = "aarch64")]
const REMOVABLE: &str = "EFI/BOOT/BOOTAA64.EFI";
const OWN: &str = "EFI/psboot/psboot.efi";
const LABEL: &str = "psboot";
const SYSTEM_EFI: &str = "/usr/lib/psboot/psboot.efi";

fn usage() -> &'static str {
    "usage: psbootctl [status]               psboot on the ESP, and what booted
       psbootctl install [<psboot.efi>]  as EFI/psboot/psboot.efi, first in the firmware's BootOrder; as
                                         EFI/BOOT/BOOT<ARCH>.EFI without EFI variables, under U-Boot, or with
                                         --removable (over another boot loader or another
                                         machine's psboot: --force)
       psbootctl install [<psboot.efi>] <disk>
                                         on a BIOS PC: as EFI/psboot/psboot.efi on the ESP, else in /boot, of <disk>,
                                         whose MBR then starts it, by uboot-shim from beside <psboot.efi>
       psbootctl update [<psboot.efi>]   psboot where it is on the ESP when <psboot.efi> is newer (as bootctl
                                         update: never older) and for the same machine, with psboot/uboot-shim
                                         and the plugins that are on the ESP from beside it or the release's
                                         unpacked zip it is in, and psbootctl; the one
                                         before stays as psboot.efi.old where there is room;
                                         --graceful: no error without an ESP or psboot on it
       psbootctl remove                  EFI/psboot and its boot entries, or the MBR's boot code, for the one before
                                         it; psboot/ and EFI/BOOT stay
       psbootctl config [set <word>... | unset <key>...]
                                         psboot/config on the ESP: psboot's options (menu=, entry=...; psboot. is
                                         added) and kernel arguments
       psbootctl once <word>...          options for psboot's next boot only (none: no more)
       psbootctl set-default <id> | set-oneshot <id> | set-timeout <seconds>
                                         as bootctl's, for systems without it; \"\" removes
       psbootctl bless [good | bad | status]
                                         as systemd-bless-boot, for the entry psboot.counted= names
       psbootctl health                  the checks in /usr/lib/psboot/health.d and /etc/psboot/health.d
       psbootctl setup [<root>]          this system, or the one mounted on <root>, made ready for the machine psboot.efi
                                         is for (a PS5, a Mac) by the platform's installer in it; --force: also where that
                                         refuses to
  --esp <dir>        the ESP, else $SYSTEMD_ESP_PATH, else /efi, /boot or /boot/efi, the first that is FAT with
                     EFI/ on it; for a boot entry, FAT on a partition of the ESP type
  --no-variables     no boot entry (bootctl's --variables=no too)
  --graceful         (update) nothing to do without a writable ESP or psboot on it
  --plugins <path>   (install) this .psb, or a directory's, in psboot/plugins too
  --esp-path <dir>   as --esp, bootctl's name; an option takes its value after = too
<psboot.efi> left out: the file psbootctl came from (sh psboot.efi <command>), else /usr/lib/psboot/psboot.efi."
}

#[derive(Default)]
struct Opts {
    esp: Option<PathBuf>,
    removable: bool,
    force: bool,
    no_variables: bool,
    graceful: bool,
    plugins: Option<PathBuf>,
}

fn main() -> ExitCode {
    let mut o = Opts::default();
    let mut args = vec![];
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        // bootctl's spellings too: --esp-path, --variables=no, a value after `=`.
        let (flag, value) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        match (flag, value.is_some()) {
            ("--esp" | "--esp-path" | "--plugins", _) => {
                let Some(v) = value.or_else(|| it.next()).filter(|v| !v.is_empty()).map(PathBuf::from) else {
                    eprintln!("psbootctl: {flag} without its path");
                    return ExitCode::FAILURE;
                };
                *if flag == "--plugins" { &mut o.plugins } else { &mut o.esp } = Some(v);
            }
            ("--variables", _) => match value.or_else(|| it.next()).as_deref() {
                Some("no") => o.no_variables = true,
                Some("yes") => o.no_variables = false,
                _ => {
                    eprintln!("psbootctl: --variables=yes or --variables=no");
                    return ExitCode::FAILURE;
                }
            },
            ("--removable", false) => o.removable = true,
            ("--force", false) => o.force = true,
            ("--no-variables", false) => o.no_variables = true,
            ("--graceful", false) => o.graceful = true,
            ("-h" | "--help", false) => {
                println!("{}", usage());
                return ExitCode::SUCCESS;
            }
            _ => args.push(a.clone()),
        }
    }
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = match a[..] {
        [] | ["status"] => status(&o),
        ["install", ref w @ ..] if w.len() <= 2 => {
            let (disk, file): (Vec<&str>, Vec<&str>) = w.iter().partition(|p| psboot_blk::root::is_block(Path::new(p)));
            match (&file[..], &disk[..]) {
                (_, [_, _]) | ([_, _], _) => Err(usage().into()),
                (f, d) => install(&o, f.first().copied(), d.first().copied()),
            }
        }
        ["update"] => update(&o, None),
        ["update", f] => update(&o, Some(f)),
        ["remove"] => remove(&o),
        ["config"] => config_show(&o),
        ["config", "set", ref w @ ..] if !w.is_empty() => config_change(&o, w, &[]),
        ["config", "unset", ref k @ ..] if !k.is_empty() => config_change(&o, &[], k),
        ["once", ref w @ ..] => once(&w.join(" ")),
        ["set-default", id] => loader("LoaderEntryDefault", id),
        ["set-oneshot", id] => loader("LoaderEntryOneShot", id),
        ["set-timeout", s] => loader("LoaderConfigTimeout", s),
        ["bless"] => count::bless("status"),
        ["bless", v @ ("good" | "bad" | "status")] => count::bless(v),
        ["health"] => count::health(),
        ["setup"] => setup::setup(&o, None),
        ["setup", root] => setup::setup(&o, Some(root)),
        _ => Err(usage().into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("psbootctl: {e}");
            ExitCode::FAILURE
        }
    }
}

fn is_fat(p: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return false };
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    unsafe { libc::statfs(c.as_ptr(), &mut s) == 0 && s.f_type as i64 == 0x4d44 }
}

fn given_esp(o: &Opts) -> Option<PathBuf> {
    o.esp.clone().or_else(|| std::env::var_os("SYSTEMD_ESP_PATH").map(PathBuf::from))
}

/// Where psboot may be: --esp's alone, else on the ESP and in a BIOS PC's /boot, on any file system.
fn places(o: &Opts) -> Vec<PathBuf> {
    if let Some(e) = given_esp(o) {
        return vec![e];
    }
    let dev = |d: &Path| fs::metadata(d).map(|m| std::os::unix::fs::MetadataExt::dev(&m)).ok();
    let found = find_esp(is_esp, |d| dev(d).is_some() && dev(d) != d.parent().and_then(dev));
    let boot = Some(PathBuf::from("/boot")).filter(|b| found.as_ref() != Some(b));
    found.into_iter().chain(boot).collect()
}

/// The one of [`places`] this machine's MBR starts psboot from, else the first.
fn esp(o: &Opts) -> Result<PathBuf> {
    let all = places(o);
    let psboots = |d: &&PathBuf| given_esp(o).is_some() || is_esp(d) || d.join(OWN).is_file();
    let found = all.iter().find(|d| bios::starts_here(d)).or_else(|| all.iter().find(psboots));
    found.cloned().ok_or_else(|| "no ESP at /efi, /boot or /boot/efi: --esp <dir>".into())
}

fn is_esp(d: &Path) -> bool {
    d.join("EFI").is_dir() && is_fat(d)
}

/// The ESP where bootctl looks, in its order: /efi, /boot, /boot/efi; but not /boot over an ESP mounted at /boot/efi.
fn find_esp(is_esp: impl Fn(&Path) -> bool, mounted: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let inner = Path::new("/boot/efi");
    let skip = |d: &Path| d == Path::new("/boot") && mounted(inner) && is_esp(inner);
    ["/efi", "/boot", "/boot/efi"].into_iter().map(Path::new).find(|&d| !skip(d) && is_esp(d)).map(Path::to_path_buf)
}

/// Whether an EFI program is psboot (its stub's LoaderInfo), or systemd-boot.
fn loader_of(b: &[u8]) -> Option<&'static str> {
    let has = |m: &[u8]| b.windows(m.len()).any(|w| w == m);
    [("psboot", &b"#### LoaderInfo: psboot-stub "[..]), ("systemd-boot", b"#### LoaderInfo: systemd-boot ")]
        .into_iter()
        .find(|(_, m)| has(m))
        .map(|(n, _)| n)
}

fn read(p: &Path) -> Result<Vec<u8>> {
    fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// The psboot.efi to install: `given`, else the one psbootctl came from, else the system's (an image's or a package's).
fn source(given: Option<&str>) -> Result<(PathBuf, Vec<u8>)> {
    let p = given.map(PathBuf::from).or_else(|| std::env::var_os("PSBOOT_EFI").map(PathBuf::from));
    let p = p.or_else(|| Some(PathBuf::from(SYSTEM_EFI)).filter(|p| p.exists()));
    let p = p.ok_or("which psboot.efi? (psbootctl install <psboot.efi>, or sh psboot.efi install)")?;
    let b = read(&p)?;
    if loader_of(&b) != Some("psboot") || uki::info_at(&mut Cursor::new(&b), 0).is_err() {
        return Err(format!("{}: not psboot", p.display()));
    }
    Ok((p, b))
}

/// The file `name` that comes with the psboot.efi `src`: beside it, else in `dir` of the release's zip `src` is in.
fn comes_with(src: &Path, name: &str, dir: &str) -> PathBuf {
    let beside = src.with_file_name(name);
    let src = fs::canonicalize(src).unwrap_or(src.into());
    let top = src.ancestors().nth(3).filter(|_| src.ends_with(REMOVABLE));
    let zip = top.map(|t| t.join(dir).join(name)).filter(|z| !beside.is_file() && z.is_file());
    zip.unwrap_or(beside)
}

/// `data` at `p`, all or nothing.
fn put(p: &Path, data: &[u8]) -> Result {
    let at = |e: std::io::Error| format!("{}: {e}", p.display());
    fs::create_dir_all(p.parent().unwrap()).map_err(at)?;
    bios::pin(p, false);
    config::replace(p, data).map_err(at)
}

/// What an ELF program runs on: its class, byte order and machine.
fn machine(elf: &[u8]) -> Option<(&[u8], &[u8])> {
    elf.starts_with(b"\x7fELF").then_some((elf.get(4..6)?, elf.get(18..20)?))
}

/// psbootctl from `efi`, in place of this one when that differs and runs on the same machine; not one of the
/// system's, which its image or package manager owns.
fn refresh_self(efi: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(me) = std::env::current_exe() else { return };
    if me.starts_with("/usr") && !me.starts_with("/usr/local") {
        return;
    }
    let Ok(Some(gz)) = uki::section(&mut Cursor::new(efi), 0, psboot_formats::pe::CTL, 64 << 20) else { return };
    let (z, tmp) = (me.with_file_name(".psbootctl.gz"), me.with_file_name(".psbootctl.new"));
    let r = fresh(&z).and_then(|mut f| std::io::Write::write_all(&mut f, &gz)).and_then(|()| gunzip(&z, &tmp));
    let _ = fs::remove_file(&z);
    let r = r.and_then(|()| {
        let (new, mine) = (fs::read(&tmp)?, fs::read(&me)?);
        if new == mine {
            return fs::remove_file(&tmp).map(|()| false);
        }
        if machine(&new).is_none() || machine(&new) != machine(&mine) {
            return Err(std::io::Error::other("the one in this psboot.efi is for another kind of machine"));
        }
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        fs::rename(&tmp, &me).map(|()| true)
    });
    match r {
        Ok(false) => {}
        Ok(true) => println!("{}: updated", me.display()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            eprintln!("psbootctl: {} not updated: {e}", me.display());
        }
    }
}

pub fn uboot() -> bool {
    efivar::text("LoaderFirmwareInfo").is_some_and(|f| f.contains("U-Boot"))
}

fn install(o: &Opts, given: Option<&str>, disk: Option<&str>) -> Result {
    let (src, data) = source(given)?;
    let mbr = match bios::target(o, disk, &data)? {
        Some(p) => Some((p.shim(&src)?, p)),
        None => None,
    };
    let esp = mbr.as_ref().map_or_else(|| esp(o), |(_, p)| Ok(p.dir.clone()))?;
    let vars = efivar::there();
    let removable = mbr.is_none() && (o.removable || !vars || uboot());
    if removable && !o.removable {
        let why = if vars { "under U-Boot" } else { "no EFI variables" };
        println!("{why}: psboot goes where the firmware starts it without a boot entry");
    }
    // A boot entry only for an ESP, as bootctl checks one: FAT, on a partition of the ESP type. Before anything is
    // written.
    let own = format!("\\{}", OWN.replace('/', "\\"));
    let entry = match !removable && !o.no_variables && mbr.is_none() {
        true if !is_fat(&esp) => {
            return Err(format!("{}: not FAT, so not an ESP (--no-variables: no boot entry)", esp.display()));
        }
        true => Some(
            bootvar::new_path(&esp, &own)
                .map_err(|e| format!("{e}: no boot entry made (--removable or --no-variables)"))?,
        ),
        false => None,
    };
    let rel = if removable { REMOVABLE } else { OWN };
    let to = esp.join(rel);
    let other = fs::read(&to).ok().and_then(|b| match loader_of(&b) {
        Some("psboot") => other_machine(&b, &data).map(|m| format!("psboot for {m}, which {} is not", src.display())),
        l => Some(l.unwrap_or("another boot loader").into()),
    });
    if let Some(l) = other.filter(|_| !o.force) {
        return Err(format!("{} is {l}: --force to put psboot over it", to.display()));
    }
    let next = mbr.map(|(shim, p)| p.next(&data, &shim)).transpose()?;
    if efivar::secure_boot() && !signed(&data) {
        println!("warning: Secure Boot is on and {} is not signed: the firmware does not start it", src.display());
    }
    if let Some(p) = &o.plugins {
        let files = match p.is_file() {
            true => vec![p.clone()],
            false => psboot_rt::listed(p).map_err(|e| format!("{}: {e}", p.display()))?.map(|e| e.path()).collect(),
        };
        for f in files.iter().filter(|f| f.extension().is_some_and(|x| x == "psb")) {
            let to = esp.join("psboot/plugins").join(f.file_name().unwrap());
            put(&to, &read(f)?)?;
            println!("{}", to.display());
        }
    }
    match next {
        Some(n) => n.put()?,
        None => put(&to, &data)?,
    }
    println!("{}: psboot from {}", to.display(), src.display());
    update::keep_logo(&esp);
    if let Some(at) = entry {
        let n = bootvar::add(&at, &own, LABEL)
            .map_err(|e| format!("{e}: no boot entry made (--removable or --no-variables)"))?;
        println!("Boot{n:04X}: {LABEL}, first in BootOrder");
    }
    refresh_self(&data);
    Ok(())
}

fn remove(o: &Opts) -> Result {
    let esp = esp(o)?;
    let own = esp.join(OWN);
    bios::undo(&esp, o.force)?;
    match fs::remove_file(&own) {
        Ok(()) => println!("{}: removed", own.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", own.display())),
    }
    for old in [BEFORE, "psboot.efi.new"] {
        let _ = fs::remove_file(own.with_file_name(old));
    }
    let _ = fs::remove_dir(own.parent().unwrap());
    let _ = fs::remove_dir_all(esp.join("psboot/cache"));
    if efivar::there() {
        for n in bootvar::remove(&esp, &format!("\\{}", OWN.replace('/', "\\")))? {
            println!("Boot{n:04X}: removed");
        }
    }
    Ok(())
}

/// psboot's config file, in its directory at the ESP's top.
fn config_file(esp: &Path) -> PathBuf {
    esp.join("psboot/config")
}

fn words(f: &Path) -> Result<Vec<String>> {
    match fs::read_to_string(f) {
        Ok(t) => Ok(config_words(&t).map(String::from).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{}: {e}", f.display())),
    }
}

fn config_show(o: &Opts) -> Result {
    let f = config_file(&esp(o)?);
    println!("{}: {}", f.display(), words(&f)?.join(" "));
    Ok(())
}

fn config_change(o: &Opts, set: &[&str], unset: &[&str]) -> Result {
    let f = config_file(&esp(o)?);
    let mut w = words(&f)?;
    changed(&mut w, set, unset)?;
    put(&f, (w.join(" ") + "\n").as_bytes())?;
    println!("{}: {}", f.display(), w.join(" "));
    set.iter().flat_map(|s| s.split_whitespace()).filter_map(for_kernels).for_each(|l| println!("{l}"));
    Ok(())
}

/// What is said of a word to set that is no option of psboot's: a plugin's looks the same without `psboot.`.
fn for_kernels(w: &str) -> Option<String> {
    if config::word_of(w, &config::OPTIONS).starts_with("psboot.") {
        return None;
    }
    let plugins = config::word_to_set(&format!("psboot.{w}"), &[]).map(|p| format!(" (a plugin's option: {p})"));
    Some(format!("{w}: a kernel argument, for the systems psboot starts{}", plugins.unwrap_or_default()))
}

/// `w` with the words `set` and without the keys `unset`, psboot's options with or without `psboot.`, as the menu's
/// command line takes them.
fn changed(w: &mut Vec<String>, set: &[&str], unset: &[&str]) -> Result {
    for s in set.iter().flat_map(|s| s.split_whitespace()) {
        config::put(w, &config::word_to_set(s, &config::OPTIONS)?);
    }
    for k in unset {
        let own = config::word_of(k, &config::OPTIONS);
        let k = if w.iter().any(|x| config::key(x) == own) { &own } else { *k };
        w.retain(|x| config::key(x) != k);
    }
    Ok(())
}

fn vars() -> Result {
    if efivar::there() { Ok(()) } else { Err("no EFI variables".into()) }
}

fn once(words: &str) -> Result {
    vars()?;
    let given = words;
    let words = words.split_whitespace().map(|w| config::word_to_set(w, &config::OPTIONS));
    let words = words.collect::<Result<Vec<_>>>()?.join(" ");
    let p = efivar::path(&efivar::name(efivar::OPTIONS_ONE_SHOT, efivar::PSBOOT));
    let r = match words.is_empty() {
        true => efivar::unset(&p).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        false => efivar::set(&p, &[&efivar::NV_BS_RT.to_le_bytes()[..], &efivar::utf16([&*words])].concat()),
    };
    r.map_err(|e| format!("{}: {e}", efivar::OPTIONS_ONE_SHOT))?;
    given.split_whitespace().filter_map(for_kernels).for_each(|l| println!("{l}"));
    Ok(())
}

fn loader(name: &str, value: &str) -> Result {
    vars()?;
    let r = match value.is_empty() {
        true => efivar::unset(&efivar::path(&efivar::loader(name)))
            .or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        false => efivar::set_loader(name, &efivar::utf16([value])),
    };
    r.map_err(|e| format!("{name}: {e}"))
}

fn status(o: &Opts) -> Result {
    match esp(o) {
        Ok(esp) => {
            println!("ESP: {}", esp.display());
            if let Some(dev) = psboot_core::home::started_from().filter(|d| !update::is_on(&esp, d)) {
                println!("  psboot was started from another: {}", dev.display());
            }
            for p in [OWN, REMOVABLE].iter().map(|r| esp.join(r)) {
                let Ok(b) = fs::read(&p) else { continue };
                let what = match loader_of(&b) {
                    Some("psboot") => {
                        let rel = uki::info_at(&mut Cursor::new(&b), 0).map(|i| i.osrel).unwrap_or_default();
                        let hash: String = Sha256::digest(&b)[..6].iter().map(|x| format!("{x:02x}")).collect();
                        let machine = machine_of(&b).map(|m| format!(" for {m}")).unwrap_or_default();
                        let name = uki::osrel(&rel, "PRETTY_NAME").unwrap_or("psboot");
                        format!("{name}, version {}{machine}, sha256 {hash}…", version_of(&b))
                    }
                    Some(l) => l.into(),
                    None => "another boot loader".into(),
                };
                println!("  {}: {what}", p.display());
            }
            let plugins = plugins(&esp);
            if !plugins.is_empty() {
                let top = esp.join("psboot");
                let names = plugins.iter().map(|p| p.strip_prefix(&top).unwrap_or(p).to_string_lossy());
                println!("  plugins: {}", names.collect::<Vec<_>>().join(" "));
            }
            let f = config_file(&esp);
            println!("  config: {}", words(&f).unwrap_or_default().join(" "));
            if let Some(s) = bios::status(&esp) {
                println!("{s}");
            }
        }
        Err(e) => println!("{e}"),
    }
    if !efivar::there() {
        println!("No EFI variables.");
        return Ok(());
    }
    println!("Secure Boot: {}", if efivar::secure_boot() { "on" } else { "off" });
    for (what, v) in [
        ("Firmware", "LoaderFirmwareInfo"),
        ("Boot loader", "LoaderInfo"),
        ("Stub", "StubInfo"),
        ("Booted entry", "LoaderEntrySelected"),
        ("Default entry", "LoaderEntryDefault"),
        ("One-shot entry", "LoaderEntryOneShot"),
        ("Timeout", "LoaderConfigTimeout"),
    ] {
        if let Some(t) = efivar::text(v) {
            println!("{what}: {t}");
        }
    }
    if let Some(t) = efivar::text_of(&efivar::name(efivar::OPTIONS_ONE_SHOT, efivar::PSBOOT)) {
        println!("Next boot's options: {t}");
    }
    let order = bootvar::order();
    for (n, label, file) in bootvar::list() {
        if file.as_deref().is_some_and(|f| f.to_ascii_lowercase().contains("psboot")) || label == LABEL {
            let at = order
                .iter()
                .position(|&x| x == n)
                .map_or("not in BootOrder".into(), |i| format!("BootOrder {}", i + 1));
            println!("Boot{n:04X}: {label} {} ({at})", file.unwrap_or_default());
        }
    }
    Ok(())
}

/// A new file at `p`, a leftover there removed first; not through a link another user planted.
fn fresh(p: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let _ = fs::remove_file(p);
    fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(p)
}

/// `gz` unpacked into `to` by the system's gzip, as the shell script in psboot.efi does it (std::process costs 15 KB).
fn gunzip(gz: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let o = fresh(to)?;
    let z = std::ffi::CString::new(gz.as_os_str().as_bytes())?;
    let argv = [c"gzip".as_ptr(), c"-dc".as_ptr(), z.as_ptr(), std::ptr::null()];
    let mut st = 0;
    // SAFETY: the child calls only dup2, execvp and _exit.
    let ok = unsafe {
        match libc::fork() {
            0 => {
                libc::dup2(o.as_raw_fd(), 1);
                libc::execvp(argv[0], argv.as_ptr());
                libc::_exit(127)
            }
            -1 => false,
            pid => libc::waitpid(pid, &mut st, 0) == pid && libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0,
        }
    };
    if ok { Ok(()) } else { Err(std::io::Error::other("gzip -dc failed")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_esp_is_found_in_bootctl_order() {
        let find = |esps: &[&str], mounted: bool| {
            find_esp(|d| esps.iter().any(|e| Path::new(e) == d), |_| mounted).map(|p| p.display().to_string())
        };
        assert_eq!(find(&["/boot/efi", "/boot", "/efi"], true).as_deref(), Some("/efi"));
        assert_eq!(find(&["/boot", "/boot/efi"], false).as_deref(), Some("/boot"));
        assert_eq!(find(&["/boot", "/boot/efi"], true).as_deref(), Some("/boot/efi"));
        assert_eq!(find(&["/boot/efi"], true).as_deref(), Some("/boot/efi"));
        assert_eq!(find(&[], true), None);
    }

    /// A link planted at the temporary name is replaced, the file it names left as it was.
    #[test]
    fn a_fresh_file_is_not_written_through_a_link() {
        let t = std::env::temp_dir().join(format!("psbootctl-fresh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join("victim"), "kept").unwrap();
        std::os::unix::fs::symlink(t.join("victim"), t.join(".psbootctl.new")).unwrap();
        std::io::Write::write_all(&mut fresh(&t.join(".psbootctl.new")).unwrap(), b"new").unwrap();
        assert_eq!(fs::read_to_string(t.join("victim")).unwrap(), "kept");
        assert_eq!(fs::read_to_string(t.join(".psbootctl.new")).unwrap(), "new");
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn the_machine_of_a_program() {
        let elf = |class: u8, machine: u16| {
            let mut b = b"\x7fELF".to_vec();
            b.extend([class, 1]);
            b.resize(18, 0);
            b.extend(machine.to_le_bytes());
            b
        };
        let (x86, arm) = (elf(2, 62), elf(2, 183));
        assert_eq!(machine(&x86), machine(&elf(2, 62)));
        assert_ne!(machine(&x86), machine(&arm));
        assert_ne!(machine(&x86), machine(&elf(1, 62)));
        assert_eq!(machine(b"#!/bin/sh\n"), None);
        assert_eq!(machine(&x86[..19]), None);
        let me = fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(machine(&me).is_some());
    }

    #[test]
    fn config_words_as_the_menu_takes_them() {
        let mut w: Vec<String> = ["psboot.menu=3", "quiet", "root=x"].map(String::from).into();
        changed(&mut w, &["menu=5", "wait=5 loglevel=3", "psboot.shell"], &[]).unwrap();
        assert_eq!(w, ["psboot.menu=5", "quiet", "root=x", "psboot.wait=5", "loglevel=3", "psboot.shell"]);
        // A kernel argument of an option's name goes once the option is not there.
        changed(&mut w, &[], &["quiet", "wait", "psboot.shell", "root", "none"]).unwrap();
        assert_eq!(w, ["psboot.menu=5", "loglevel=3"]);
        let e = changed(&mut w, &["psboot.quiet=0"], &[]).unwrap_err();
        assert_eq!(e, "psboot.quiet: only on the kernel command line");
        assert!(["menu=5", "psboot.kernel=previous"].iter().all(|w| for_kernels(w).is_none()));
        assert!(for_kernels("kernel=previous").unwrap().ends_with("psboot.kernel=previous)"));
        assert!(for_kernels("quiet").unwrap().ends_with("psboot starts"));
    }
}
