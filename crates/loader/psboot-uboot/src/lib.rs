//! Under U-Boot's UEFI, which keeps its variables in memory only: they are saved (ubootefi.var) on the default root,
//! whatever boots.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use psboot_blk::gpt;
use psboot_core::disk::Kind;
use psboot_formats::cpio::{self, Entry};
use psboot_rt::efivar::{self, LOADER, NV_BS_RT};

/// The script that saves the variables, and where the entry's initrd has it.
const SCRIPT: &str = include_str!("efivars.sh");
const EFIVARS: &str = "/usr/lib/psboot/efivars";
/// In the directory [`with_vars`] writes to: the entry's initrd with the saver.
const INITRD: &str = "initrd";
/// The most of U-Boot's variable file read.
const VAR_FILE_MAX: u64 = 1 << 20;

/// Under U-Boot's UEFI, the initrd and command line by which what boots saves the variables; the initrd may be one made in
/// `tmp`. None under any other firmware. `entry`: the device of the root whose entry boots; none for a file that no entry
/// names.
pub fn with_vars(
    entry: Option<&Path>,
    initrd: &Path,
    cmdline: &str,
    tmp: &Path,
) -> io::Result<Option<(PathBuf, String)>> {
    if !uboot() {
        return Ok(None);
    }
    let (cmdline, more) = with_saver(store(entry).as_ref(), initrd, cmdline);
    fs::create_dir_all(tmp)?;
    forget_in(tmp)?;
    Ok(Some((initrd_and(initrd, &more, tmp)?, cmdline)))
}

/// Removes, wiped, the initrd [`with_vars`] left in `tmp`, which may have LUKS passphrases in it.
pub fn forget_in(tmp: &Path) -> io::Result<()> {
    psboot_rt::remove_wiped(tmp.join(INITRD))
}

/// Below a root's boot partition: what a booted system leaves for psboot (ubootefi.var).
const DIR: &str = "psboot";

/// [`DIR`] below the file system on `root`, relative to it: at its boot partition's top.
fn dir_below(root: &Path) -> String {
    match psboot_core::fslayout::boot_top(root) {
        "" => DIR.into(),
        top => format!("{top}/{DIR}"),
    }
}

/// The root psboot boots by default, once found ([`restore_from`]).
static DEFAULT: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Where the variables are saved: [`DIR`] on the default root. An entry of another drive, or a file on one, boots with
/// the same variables and leaves nothing on its own.
struct Store {
    /// For the saver: DIR, the UUID= of the file system it is on, and its btrfs subvolume.
    at: Vec<String>,
    /// DIR as the booted system sees it, where that has the root's own saver, `init`, and an entry of the root boots.
    init: Option<String>,
}

/// The [`Store`], for a boot of the root `entry`'s ([`with_vars`]). None without a default root, and on a file system that a
/// system which hibernated resumes to, while another boots.
fn store(entry: Option<&Path>) -> Option<Store> {
    let dev = DEFAULT.lock().unwrap().clone()?;
    let own = entry == Some(&dev);
    let fs = psboot_blk::probe::probe(&dev).filter(|f| !f.uuid.is_empty())?;
    if !own && fs.kind != "vfat" && psboot_core::disk::hibernated_for(&dev) {
        psboot_rt::log!("{} is a hibernated system's: this boot's EFI variables are not saved", dev.display());
        return None;
    }
    // The node of an unlocked or a logical volume.
    if !own && dev.file_name().is_some_and(|n| n.as_encoded_bytes().starts_with(b"dm-")) {
        let dev = dev.display();
        psboot_rt::log!("{dev} is in LUKS or LVM: this boot's EFI variables are saved only if what boots opens it");
    }
    fs::create_dir_all(at()).ok()?;
    psboot_core::disk::peek_at(&dev, at(), false).ok()?;
    let store = store_on(Path::new(at()), &fs.uuid, own);
    psboot_core::disk::umount(AT);
    Some(store)
}

/// The [`Store`] on the default root, mounted on `root`, its file system's UUID `uuid`; `own`: its entry boots.
fn store_on(root: &Path, uuid: &str, own: bool) -> Store {
    let rel = dir_below(root);
    let dir = root.join(&rel);
    let init = (own && dir.join("init").is_file()).then(|| format!("/{rel}"));
    // The default subvolume, or the one with the entries: named for the save to mount the same one.
    let sub = psboot_core::disk::fs_root(root).filter(|r| r != "/");
    let at = [Some(rel), Some(format!("UUID={uuid}")), sub].into_iter().flatten().collect();
    Store { at, init }
}

/// The command line, and what follows the initrd, for the booted system to save the variables in `store`: its init as
/// init=, else [`saver`]. The saver's unit runs only in an initrd with systemd: under another (Debian's
/// initramfs-tools, Alpine's mkinitfs) the variables are not saved.
fn with_saver(store: Option<&Store>, initrd: &Path, cmdline: &str) -> (String, Vec<u8>) {
    let Some(store) = store else { return (cmdline.into(), vec![]) };
    if let Some(init) = &store.init {
        return (with_init(cmdline, init), vec![]);
    }
    let len = fs::metadata(initrd).map_or(0, |m| m.len());
    (cmdline.into(), saver(&store.at, len).unwrap_or_default())
}

/// `initrd` with `more` after it, as `out`: copied, not read into memory.
fn append_to(initrd: &Path, more: &[u8], out: &Path) -> io::Result<()> {
    fs::copy(initrd, out)?;
    io::Write::write_all(&mut fs::File::options().append(true).open(out)?, more)
}

/// `initrd` with `more` after it, in `tmp` when there is more.
fn initrd_and(initrd: &Path, more: &[u8], tmp: &Path) -> io::Result<PathBuf> {
    if more.is_empty() {
        return Ok(initrd.to_path_buf());
    }
    let out = tmp.join(INITRD);
    append_to(initrd, more, &out)?;
    Ok(out)
}

/// `a` as one argument in a unit's ExecStart=.
fn unit_arg(a: &str) -> String {
    let a = a.replace('%', "%%").replace('$', "$$");
    match a.contains([' ', '\t', '"', '\'', '\\']) {
        true => format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\"")),
        false => a,
    }
}

/// A cpio for after an initrd `len` bytes long: [`SCRIPT`] and a unit that has systemd in the initrd run
/// `efivars setup at...`, which installs the unit saving the variables to [`Store::at`] in /run.
fn saver(at: &[String], len: u64) -> io::Result<Vec<u8>> {
    let at = at.iter().map(|a| unit_arg(a)).collect::<Vec<_>>().join(" ");
    let unit = format!(
        "[Unit]\nDescription=Have psboot-efivars.service save U-Boot's EFI variables\nDefaultDependencies=no\n\
         Before=initrd.target\n\n[Service]\nType=oneshot\nExecStart=/bin/sh {EFIVARS} setup {at}\n"
    );
    let d = |n| Entry::new(n, cpio::DIR | 0o755, &[]);
    let mut b = vec![0; (len.next_multiple_of(4) - len) as usize];
    b.extend(cpio::write([
        d("usr"),
        d("usr/lib"),
        d("usr/lib/psboot"),
        Entry::new(&EFIVARS[1..], cpio::FILE | 0o755, SCRIPT.as_bytes()),
        d("etc"),
        d("etc/systemd"),
        d("etc/systemd/system"),
        d("etc/systemd/system/initrd.target.wants"),
        Entry::new("etc/systemd/system/psboot-efivars-setup.service", cpio::FILE | 0o644, unit.as_bytes()),
        Entry::new(
            "etc/systemd/system/initrd.target.wants/psboot-efivars-setup.service",
            cpio::LINK | 0o777,
            b"../psboot-efivars-setup.service",
        ),
    ])?);
    Ok(b)
}

/// U-Boot's variable holding all the others.
const VAR_TO_FILE: &str = "VarToFile-b2ac5fc9-92b7-4acd-aeac-11e818c3130c";

/// Whether U-Boot's UEFI runs the machine, which keeps its variables in memory only.
pub fn uboot() -> bool {
    efivar::there() && efivar::path(VAR_TO_FILE).exists()
}

/// The variables for one boot, as efivarfs names them.
fn one_shots() -> [String; 3] {
    [
        efivar::loader("LoaderEntryOneShot"),
        efivar::loader("LoaderConfigTimeoutOneShot"),
        efivar::name(efivar::OPTIONS_ONE_SHOT, efivar::PSBOOT),
    ]
}

/// Where the default root is mounted for its variables.
const AT: &std::ffi::CStr = c"/tmp/psboot-efivars";

fn at() -> &'static str {
    AT.to_str().unwrap_or_default()
}

/// `dev` is the default root, which has the variables: under U-Boot, [`restore`] as soon as psboot found it, before
/// psboot reads what bootctl and systemctl asked of this boot. A one-shot variable put back leaves the file, which only
/// the booted system's shutdown saves again: a boot that stops before would take it again.
pub fn restore_from(dev: &Path) {
    let disk = Kind::of(dev) == Kind::Disk;
    *DEFAULT.lock().unwrap() = disk.then(|| dev.into());
    if !uboot() || !disk || fs::create_dir_all(at()).is_err() {
        return;
    }
    if psboot_core::disk::peek_at(dev, at(), false).is_err() {
        return;
    }
    let file = Path::new(&dir_below(Path::new(at()))).join("ubootefi.var");
    let back = restore(&Path::new(at()).join(&file));
    psboot_core::disk::umount(AT);
    let once: Vec<_> = one_shots().into_iter().filter(|n| back.contains(n)).collect();
    if !once.is_empty() {
        forget_on(dev, &file, &once);
    }
}

/// Removes `names` from U-Boot's `file` on `dev`, unless its file system is not to be written
/// ([`psboot_core::disk::unwritable`]).
fn forget_on(dev: &Path, file: &Path, names: &[String]) {
    use psboot_core::disk;
    if disk::mount_at(dev, at(), libc::MS_RDONLY).is_err() {
        return;
    }
    if disk::remount_rw_at(AT) {
        let file = Path::new(at()).join(file);
        match forget(&file, names) {
            Ok(()) => psboot_rt::log!("{} taken from {} for this boot only", names.join(", "), file.display()),
            Err(e) => psboot_rt::log!("cannot take {} from {}: {e}", names.join(", "), file.display()),
        }
        unsafe { libc::sync() };
        disk::remount_ro_at(AT);
    }
    disk::umount(AT);
}

/// U-Boot's `file` without the variables `names`, as efivarfs names them.
fn forget(file: &Path, names: &[String]) -> io::Result<()> {
    let b = psboot_rt::read_file(file, VAR_FILE_MAX)?;
    let kept: Vec<Var> = vars(&b).into_iter().filter(|v| !names.contains(&efivarfs_name(v))).collect();
    psboot_core::config::replace(file, &var_file(&kept))
}

fn efivarfs_name(v: &Var) -> String {
    format!("{}-{}", String::from_utf16_lossy(&v.name), gpt::guid(&v.guid))
}

/// U-Boot keeps its variables in memory only. Started from an ESP that does not have the root's ubootefi.var (a
/// loader's), it does not know them: the non-volatile ones that the runtime can set go back through efivarfs. Those
/// that efivarfs has as the file does now.
fn restore(file: &Path) -> Vec<String> {
    let Ok(b) = psboot_rt::read_file(file, VAR_FILE_MAX) else {
        return vec![];
    };
    let (mut set, mut failed, mut back) = (0, 0, vec![]);
    for (name, value) in saved_vars(&b) {
        let path = efivar::path(&name);
        if fs::read(&path).is_ok_and(|v| v == value) {
            back.push(name);
            continue;
        }
        match efivar::set(&path, &value) {
            Ok(()) => {
                set += 1;
                back.push(name);
            }
            Err(e) => {
                failed += 1;
                psboot_rt::log!("cannot set EFI variable {name}: {e}");
            }
        }
    }
    if set + failed > 0 {
        psboot_rt::log!("{set} EFI variables from {}{}", file.display(), if failed > 0 { ", some not" } else { "" });
    }
    back
}

const LOADER_PART: &str = "LoaderDevicePartUUID";

const MAGIC: u64 = 0x0161566966456255;

/// One variable in U-Boot's file (struct efi_var_entry).
struct Var<'a> {
    attr: u32,
    time: u64,
    guid: [u8; 16],
    name: Vec<u16>,
    data: &'a [u8],
}

/// The variables in U-Boot's file (struct efi_var_file).
fn vars(b: &[u8]) -> Vec<Var<'_>> {
    let u32_at = |o: usize| b.get(o..o + 4).map(|x| u32::from_le_bytes(x.try_into().unwrap()));
    let mut out = vec![];
    // As U-Boot reads it: one whose header, length or CRC is wrong has no variables.
    let end = u32_at(16).map_or(0, |l| l as usize);
    let body = b.get(24..end.max(24));
    if b.get(..8) != Some(&[0; 8]) || b.get(8..16) != Some(&MAGIC.to_le_bytes()[..]) || body.is_none() {
        return out;
    }
    if u32_at(20) != body.map(gpt::crc32) {
        return out;
    }
    let mut at = 24;
    while at + 32 <= end {
        let (len, attr) = (u32_at(at).unwrap() as usize, u32_at(at + 4).unwrap());
        let time = u64::from_le_bytes(b[at + 8..at + 16].try_into().unwrap());
        let guid = b[at + 16..at + 32].try_into().unwrap();
        let mut name = vec![];
        let mut p = at + 32;
        while let Some(c) = b.get(p..p + 2).map(|c| u16::from_le_bytes([c[0], c[1]])) {
            p += 2;
            if c == 0 {
                break;
            }
            name.push(c);
        }
        let Some(data) = b.get(p..p + len) else {
            break;
        };
        out.push(Var { attr, time, guid, name, data });
        at = (p + len).next_multiple_of(8);
    }
    out
}

/// U-Boot's file with `vars`.
fn var_file(vars: &[Var]) -> Vec<u8> {
    let mut e = vec![];
    for v in vars {
        e.extend((v.data.len() as u32).to_le_bytes());
        e.extend(v.attr.to_le_bytes());
        e.extend(v.time.to_le_bytes());
        e.extend(v.guid);
        e.extend(v.name.iter().chain(&[0]).flat_map(|c| c.to_le_bytes()));
        e.extend(v.data);
        e.resize(e.len().next_multiple_of(8), 0);
    }
    let mut b = vec![0; 8];
    b.extend(MAGIC.to_le_bytes());
    b.extend((24 + e.len() as u32).to_le_bytes());
    b.extend(gpt::crc32(&e).to_le_bytes());
    b.extend(e);
    b
}

#[cfg(test)]
/// U-Boot's file `b` with the variable `name` of `guid` set to `data`, or without it.
fn with_var(b: &[u8], name: &str, guid: &str, attr: u32, data: Option<&[u8]>) -> Vec<u8> {
    let (name, guid): (Vec<u16>, _) = (name.encode_utf16().collect(), gpt::guid_bytes(guid));
    let mut v: Vec<Var> = vars(b).into_iter().filter(|v| v.name != name || v.guid != guid).collect();
    if let Some(data) = data {
        v.push(Var { attr, time: 0, guid, name, data });
    }
    var_file(&v)
}

/// Each variable in U-Boot's file `b` that the runtime can set, as its efivarfs name and file (attributes, then data).
/// Not LoaderDevicePartUUID: a saved one names the partition an earlier loader was started from.
fn saved_vars(b: &[u8]) -> Vec<(String, Vec<u8>)> {
    const NV: u32 = 1;
    const RT: u32 = 4;
    const AUTH: u32 = 0x10 | 0x20;
    let mut out = vec![];
    for v in vars(b) {
        let (name, guid) = (String::from_utf16_lossy(&v.name), gpt::guid(&v.guid));
        // The name becomes a file's in efivarfs: not a path out of it.
        if v.attr & NV != 0
            && v.attr & RT != 0
            && v.attr & AUTH == 0
            && !name.contains(['/', '\0'])
            && !secure_boot_state(&name, &guid)
            && !(name == LOADER_PART && guid.eq_ignore_ascii_case(LOADER))
        {
            // Only the attributes a variable keeps: not APPEND_WRITE, which efivarfs takes as an append.
            let mut value = (v.attr & NV_BS_RT).to_le_bytes().to_vec();
            value.extend(v.data);
            out.push((format!("{name}-{guid}"), value));
        }
    }
    out
}

/// What decides what Secure Boot trusts, or reports its state: a file on a disk must not set it.
fn secure_boot_state(name: &str, guid: &str) -> bool {
    use psboot_rt::efivar::{GLOBAL, SECURITY_DB};
    const SHIM: &str = "605dab50-e046-4300-abb6-3dd810dd8b23";
    const GLOBAL_SECURITY: &[&str] = &[
        "PK",
        "KEK",
        "SecureBoot",
        "SetupMode",
        "AuditMode",
        "DeployedMode",
        "VendorKeys",
        "SignatureSupport",
        "OsIndicationsSupported",
        "PKDefault",
        "KEKDefault",
        "dbDefault",
        "dbxDefault",
        "dbtDefault",
        "dbrDefault",
    ];
    let guid = guid.to_ascii_lowercase();
    guid == SECURITY_DB || guid == SHIM || (guid == GLOBAL && GLOBAL_SECURITY.contains(&name))
}

/// `cmdline` with `seen`/init as its init=, the entry's own init= kept as EFIVARS_INIT=, which the kernel hands to init
/// in its environment.
fn with_init(cmdline: &str, seen: &str) -> String {
    let mut args: Vec<String> = cmdline
        .split_whitespace()
        .map(|a| a.strip_prefix("init=").map_or_else(|| a.to_string(), |i| format!("EFIVARS_INIT={i}")))
        .collect();
    let at = args.iter().position(|a| a == "--").unwrap_or(args.len());
    args.insert(at, format!("init={seen}/init"));
    args.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_initrd_made_for_a_boot_goes_wiped() {
        use std::io::Read;
        let d = std::env::temp_dir().join(format!("psboot-uboot-forget-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let from = d.join("from");
        fs::write(&from, b"passphrase").unwrap();
        let initrd = initrd_and(&from, b"+more", &d).unwrap();
        let mut held = fs::File::open(&initrd).unwrap();
        forget_in(&d).unwrap();
        assert!(!initrd.exists() && from.exists());
        let mut left = vec![];
        held.read_to_end(&mut left).unwrap();
        assert!(!left.is_empty() && left.iter().all(|&b| b == 0));
        forget_in(&d).unwrap();
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn init_is_the_wrapper() {
        assert_eq!(
            with_init("root=/dev/vda rw init=/lib/sd -- single", "/boot/psboot"),
            "root=/dev/vda rw EFIVARS_INIT=/lib/sd init=/boot/psboot/init -- single"
        );
    }

    #[test]
    fn saved_vars_settable_at_runtime() {
        let var = |attr: u32, name: &str, data: &[u8]| {
            let mut v = (data.len() as u32).to_le_bytes().to_vec();
            v.extend(attr.to_le_bytes());
            v.extend([0; 8]);
            v.extend([0x24, 0xc3, 0xac, 0x7a, 0xc3, 0x7f, 0xf2, 0x47, 0x92, 0x1e, 0x44, 0x0e, 0xc6, 0x70, 0xfa, 0x9e]);
            name.encode_utf16().chain([0]).for_each(|c| v.extend(c.to_le_bytes()));
            v.extend(data);
            v.resize(v.len().next_multiple_of(8), 0);
            v
        };
        let mut b = vec![0; 8];
        b.extend(0x0161566966456255u64.to_le_bytes());
        b.extend([0; 8]);
        b.extend(var(7, "Boot0000", b"entry"));
        b.extend(var(3, "BsOnly", b"x"));
        b.extend(var(0x27, "Auth", b"x"));
        b.extend(var(7, "../../../etc/shadow", b"x"));
        b.extend(var(0x47, "BootOrder", &[0, 0]));
        let n = b.len() as u32;
        b[16..20].copy_from_slice(&n.to_le_bytes());
        let crc = gpt::crc32(&b[24..]);
        b[20..24].copy_from_slice(&crc.to_le_bytes());
        let got = saved_vars(&b);
        let names: Vec<_> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["Boot0000-7aacc324-7fc3-47f2-921e-440ec670fa9e", "BootOrder-7aacc324-7fc3-47f2-921e-440ec670fa9e"]
        );
        assert_eq!(got[0].1, b"\x07\0\0\0entry");
        assert_eq!(got[1].1, b"\x07\0\0\0\0\0", "set, not appended to");
    }

    #[test]
    fn no_secure_boot_state_from_a_disk() {
        let global = efivar::GLOBAL;
        let mut b = vec![];
        for (name, guid) in [
            ("PK", global),
            ("KEK", global),
            ("SecureBoot", global),
            ("SetupMode", global),
            ("db", "d719b2cb-3d3a-4596-a3bc-dad00e67656f"),
            ("dbx", "D719B2CB-3D3A-4596-A3BC-DAD00E67656F"),
            ("MokListRT", "605dab50-e046-4300-abb6-3dd810dd8b23"),
            ("SbatLevel", "605dab50-e046-4300-abb6-3dd810dd8b23"),
            ("BootOrder", global),
            ("LoaderEntryDefault", LOADER),
        ] {
            b = with_var(&b, name, guid, NV_BS_RT, Some(b"x"));
        }
        let names: Vec<_> = saved_vars(&b).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, [format!("BootOrder-{global}"), efivar::loader("LoaderEntryDefault")]);
    }

    #[test]
    fn a_variable_set_and_removed_in_the_file() {
        let g = "7aacc324-7fc3-47f2-921e-440ec670fa9e";
        let b = with_var(&with_var(&[], "A", g, 7, Some(b"one")), "B", g, 7, Some(b"two"));
        let b = with_var(&b, "A", g, 7, Some(b"three"));
        let names = |b: &[u8]| saved_vars(b).into_iter().map(|(n, v)| (n[..1].to_string(), v)).collect::<Vec<_>>();
        assert_eq!(names(&b), [("B".into(), b"\x07\0\0\0two".to_vec()), ("A".into(), b"\x07\0\0\0three".to_vec())]);
        // U-Boot checks the length and the CRC of what follows the header.
        assert_eq!(u32::from_le_bytes(b[16..20].try_into().unwrap()) as usize, b.len());
        assert_eq!(u32::from_le_bytes(b[20..24].try_into().unwrap()), gpt::crc32(&b[24..]));
        let b = with_var(&b, "B", g, 7, None);
        assert_eq!(names(&b), [("A".into(), b"\x07\0\0\0three".to_vec())]);
        assert_eq!(with_var(b"not U-Boot's", "A", g, 7, None).len(), 24);
        let mut bad = b.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(saved_vars(&bad).is_empty(), "a CRC that does not match");
        assert!(saved_vars(&b[..b.len() - 8]).is_empty(), "shorter than its length");
    }

    #[test]
    fn a_one_shot_leaves_the_file() {
        let d = std::env::temp_dir().join(format!("psboot-uboot-once-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let file = d.join("ubootefi.var");
        let mut b = with_var(&[], "BootOrder", efivar::GLOBAL, NV_BS_RT, Some(&[0, 0]));
        b = with_var(&b, "LoaderEntryOneShot", LOADER, NV_BS_RT, Some(b"o\0"));
        b = with_var(&b, efivar::OPTIONS_ONE_SHOT, efivar::PSBOOT, NV_BS_RT, Some(b"q\0"));
        b = with_var(&b, "LoaderEntryDefault", LOADER, NV_BS_RT, Some(b"d\0"));
        fs::write(&file, &b).unwrap();
        let once = one_shots();
        assert_eq!(saved_vars(&b).iter().filter(|(n, _)| once.contains(n)).count(), 2);
        forget(&file, &once).unwrap();
        let left: Vec<_> = saved_vars(&fs::read(&file).unwrap()).into_iter().map(|(n, _)| n).collect();
        assert_eq!(left, [format!("BootOrder-{}", efivar::GLOBAL), efivar::loader("LoaderEntryDefault")]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_argument_of_a_unit() {
        assert_eq!(unit_arg("/@/boot-1"), "/@/boot-1");
        assert_eq!(unit_arg("/a%i$x"), "/a%%i$$x");
        assert_eq!(unit_arg(r#"/my "root"\1"#), r#""/my \"root\"\\1""#);
    }

    /// Set up and saved by sh as the unit does it, its /run and variable in a directory and mount a stand-in.
    #[test]
    fn the_script_saves_to_a_subvolume_of_any_name() {
        let d = std::env::temp_dir().join(format!("psboot-uboot-script-{}", std::process::id()));
        fs::create_dir_all(d.join("bin")).unwrap();
        let run = d.join("run").display().to_string();
        let var = d.join("var");
        fs::write(&var, b"\x07\0\0\0VARS").unwrap();
        let script = SCRIPT.replace("/run/", &format!("{run}/"));
        let script = script.replace(&format!("/sys/firmware/efi/efivars/{VAR_TO_FILE}"), var.to_str().unwrap());
        fs::write(d.join("efivars"), script).unwrap();
        for (name, does) in [("findmnt", ""), ("umount", ""), ("mount", "printf '%s\n' \"$@\" > \"$MOUNTED\"")] {
            let p = d.join("bin").join(name);
            fs::write(&p, format!("#!/bin/sh\n{does}\n")).unwrap();
            fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        let sh = |args: &[&str]| {
            let path = format!("{}:{}", d.join("bin").display(), std::env::var("PATH").unwrap());
            let mut c = std::process::Command::new("sh");
            assert!(c.args(args).env("PATH", path).env("MOUNTED", d.join("mounted")).status().unwrap().success());
        };
        let sub = r"/my  root %i$HOME\1";
        sh(&[d.join("efivars").to_str().unwrap(), "setup", "boot/psboot", "UUID=1234-ABCD", sub]);
        let unit = fs::read_to_string(d.join("run/systemd/system/psboot-efivars.service")).unwrap();
        assert!(unit.contains(&format!("ExecStop=/bin/sh {run}/psboot/efivars save\n")), "{unit}");
        sh(&[&format!("{run}/psboot/efivars"), "save"]);
        let at = d.join("run/psboot/fs");
        let mounted = format!("-o\nsubvol={sub}\nUUID=1234-ABCD\n{}\n", at.display());
        assert_eq!(fs::read_to_string(d.join("mounted")).unwrap(), mounted);
        assert_eq!(fs::read(at.join("boot/psboot/ubootefi.var")).unwrap(), b"VARS");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn saved_on_the_default_root_whatever_boots() {
        let d = std::env::temp_dir().join(format!("psboot-uboot-store-{}", std::process::id()));
        fs::create_dir_all(d.join("boot/psboot")).unwrap();
        fs::write(d.join("boot/psboot/init"), "").unwrap();
        let at = ["boot/psboot", "UUID=1234-ABCD"];
        for (own, init) in [(true, Some("/boot/psboot")), (false, None)] {
            let s = store_on(&d, "1234-ABCD", own);
            assert_eq!((&s.at[..2], s.init.as_deref()), (&at.map(String::from)[..], init));
        }
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(with_saver(None, &d, "quiet init=/lib/sd"), ("quiet init=/lib/sd".into(), vec![]));
    }

    #[test]
    fn saver_follows_the_initrd() {
        let b = saver(&["boot/psboot".into(), "UUID=1234-ABCD".into()], 5).unwrap();
        assert_eq!(&b[..3], &[0; 3]);
        let d = std::env::temp_dir().join(format!("psboot-uboot-saver-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("initrd"), b"07070").unwrap();
        append_to(&d.join("initrd"), &b, &d.join("out")).unwrap();
        let both = fs::read(d.join("out")).unwrap();
        assert_eq!((&both[..8], &both[8..]), (&b"07070\0\0\0"[..], &b[3..]));
        fs::remove_dir_all(&d).unwrap();
        let e = cpio::read(&b[3..]).unwrap();
        let file = |n: &str| e.iter().find(|e| e.name == n).map(|e| (e.mode, e.data));
        assert_eq!(file("usr/lib/psboot/efivars"), Some((cpio::FILE | 0o755, SCRIPT.as_bytes())));
        let unit = file("etc/systemd/system/psboot-efivars-setup.service").unwrap().1;
        assert!(
            String::from_utf8_lossy(unit)
                .contains("ExecStart=/bin/sh /usr/lib/psboot/efivars setup boot/psboot UUID=1234-ABCD\n")
        );
        assert_eq!(
            file("etc/systemd/system/initrd.target.wants/psboot-efivars-setup.service"),
            Some((cpio::LINK | 0o777, &b"../psboot-efivars-setup.service"[..]))
        );
    }
}
