//! How psboot hands over to the next kernel ([`Loader`]), and whether the kernel is locked down.
use psboot_rt::sys_mount;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

// The libc crate has no SYS_kexec_file_load for musl on arm64.
#[cfg(target_arch = "aarch64")]
pub(crate) const SYS_KEXEC_FILE_LOAD: libc::c_long = 294;
#[cfg(not(target_arch = "aarch64"))]
pub(crate) const SYS_KEXEC_FILE_LOAD: libc::c_long = libc::SYS_kexec_file_load;

/// How the next kernel is loaded and started; [`Loader::pick`] chooses.
pub enum Loader {
    /// kexec_file_load, which passes the running kernel's DeviceTree.
    File,
    /// kexec_load with the entry's own DeviceTree, on arm64 ([`crate::devicetree`]).
    Tree(Vec<u8>),
    /// A kexec-tools stand-in that tests name in PSBOOT_KEXEC.
    StandIn(String),
}

impl Loader {
    /// The stand-in, never one when the kernel is locked down; else the entry's DeviceTree `tree`, on arm64; else
    /// kexec_file_load.
    pub fn pick(tree: Option<&[u8]>) -> Loader {
        if let Some(k) = std::env::var("PSBOOT_KEXEC").ok().filter(|_| !locked_down()) {
            return Loader::StandIn(k);
        }
        match tree.filter(|_| cfg!(target_arch = "aarch64")) {
            Some(dtb) => Loader::Tree(dtb.into()),
            None => Loader::File,
        }
    }

    pub fn load(&self, kernel: &Path, initrd: &Path, cmdline: &str) -> io::Result<()> {
        let plain = |k| crate::image::plain(k, Path::new(psboot_rt::SCRATCH));
        match self {
            Loader::File => file_load(&plain(kernel)?, initrd, cmdline),
            Loader::Tree(dtb) => {
                let kernel = plain(kernel)?;
                match crate::devicetree::load(&kernel, initrd, cmdline, dtb) {
                    Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
                        psboot_rt::log!(
                            "kexec_load refused the entry's DeviceTree (locked down?): booting with the firmware's"
                        );
                        file_load(&kernel, initrd, cmdline)
                    }
                    r => r,
                }
            }
            Loader::StandIn(k) => {
                let st = run(Command::new(k)
                    .arg("-l")
                    .arg(kernel)
                    .arg(format!("--initrd={}", initrd.display()))
                    .arg(format!("--command-line={cmdline}")))?;
                if st.success() { Ok(()) } else { Err(io::Error::other("kexec -l failed")) }
            }
        }
    }

    /// Forgets the kernel loaded.
    pub fn unload(&self) {
        if let Loader::StandIn(k) = self {
            let _ = run(Command::new(k).arg("-u"));
            return;
        }
        let _ = file_unload();
    }

    /// Starts the kernel loaded: returns only why it did not.
    pub fn start(&self) -> io::Error {
        if let Loader::StandIn(k) = self {
            return match run(Command::new(k).arg("-e")) {
                Ok(_) => io::Error::other("kexec -e returned"),
                Err(e) => e,
            };
        }
        unsafe { libc::reboot(libc::LINUX_REBOOT_CMD_KEXEC) };
        io::Error::last_os_error()
    }
}

/// A stand-in's run: what it prints in psboot's log, which is not on the console while psboot is quiet.
fn run(c: &mut Command) -> io::Result<std::process::ExitStatus> {
    if !psboot_rt::hushed() {
        return c.status();
    }
    let o = c.output()?;
    String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).lines().for_each(|l| psboot_rt::log!("{l}"));
    Ok(o.status)
}

/// KEXEC_FILE_UNLOAD, which forgets one kexec_load loaded too.
pub fn file_unload() -> io::Result<()> {
    const KEXEC_FILE_UNLOAD: libc::c_ulong = 1;
    let r = unsafe { libc::syscall(SYS_KEXEC_FILE_LOAD, -1, -1, 0, std::ptr::null::<u8>(), KEXEC_FILE_UNLOAD) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn file_load(kernel: &Path, initrd: &Path, cmdline: &str) -> io::Result<()> {
    let (k, i) = (File::open(kernel)?, File::open(initrd)?);
    let c = CString::new(cmdline).map_err(io::Error::other)?;
    let r = unsafe {
        libc::syscall(
            SYS_KEXEC_FILE_LOAD,
            k.as_raw_fd(),
            i.as_raw_fd(),
            c.as_bytes_with_nul().len(),
            c.as_ptr(),
            0 as libc::c_ulong,
        )
    };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Loads the next kernel, with the running one's DeviceTree.
pub fn load(kernel: &Path, initrd: &Path, cmdline: &str) -> io::Result<()> {
    Loader::pick(None).load(kernel, initrd, cmdline)
}

/// Whether psboot is locked down: the kernel is, or the firmware enforces Secure Boot, whatever the kernel
/// says. Only kernels signed by a key trusted then boot.
pub fn locked_down() -> bool {
    static LOCKED: OnceLock<bool> = OnceLock::new();
    *LOCKED.get_or_init(|| only_given(locked(read_lockdown(), psboot_rt::efivar::secure_boot())))
}

/// When `locked`, has PSBOOT_CMDLINE not stand in for the kernel's command line from now on. Returns `locked`.
fn only_given(locked: bool) -> bool {
    if locked {
        psboot_rt::set_kernel_cmdline(&psboot_rt::given_cmdline());
    }
    locked
}

fn locked(kernel: bool, secure_boot: bool) -> bool {
    kernel || secure_boot
}

/// psboot-build's /init asks psboot whether there may be a shell: `psboot --locked` exits 0 when [`locked_down`],
/// [`NOT_LOCKED`] when not. /init takes any other end, or no psboot, as locked.
pub const ASK_LOCKED: &str = "--locked";
pub const NOT_LOCKED: i32 = 4;

/// The exit status that answers [`ASK_LOCKED`].
pub fn locked_answer(locked: bool) -> i32 {
    if locked { 0 } else { NOT_LOCKED }
}

/// Under Secure Boot, a kernel that did not lock itself down (its command line has no lockdown=) is locked down
/// now, for kexec to check signatures.
pub fn lock_down() {
    if !psboot_rt::efivar::secure_boot() || read_lockdown() {
        return;
    }
    match std::fs::write(lockdown_file(), "integrity") {
        Ok(()) => psboot_rt::log!("Secure Boot: the kernel was not locked down; it is now"),
        Err(e) => {
            psboot_rt::log!("Secure Boot, but the kernel cannot be locked down ({e}): it checks no kernel it loads")
        }
    }
}

/// Whether the running kernel is locked down itself, so that kexec checks a kernel's signature.
pub fn kernel_locked_down() -> bool {
    read_lockdown()
}

fn lockdown_file() -> PathBuf {
    const AT: &CStr = c"/sys/kernel/security";
    let p = Path::new(psboot_rt::text(AT)).join("lockdown");
    if !p.exists() {
        let _ = sys_mount(Some(c"securityfs"), AT, Some(c"securityfs"), 0, None);
    }
    p
}

fn read_lockdown() -> bool {
    match std::fs::read_to_string(lockdown_file()) {
        Ok(s) => !s.contains("[none]"),
        // A kernel without securityfs does not say; its command line locked it down, or nothing did.
        Err(_) => locks(&psboot_rt::given_cmdline()),
    }
}

fn locks(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|a| matches!(a, "lockdown=integrity" | "lockdown=confidentiality"))
}

/// Does not return when it works. `tree`: the entry's own DeviceTree. `loaded` runs once the kernel is loaded
/// (its error unloads it), then `before` once the root is unmounted, then `last` once all is synced; not while the
/// root stays mounted, whose disk `last` may take away (a USB drive behind a port it resets).
pub fn exec(
    kernel: &Path,
    initrd: &Path,
    cmdline: &str,
    tree: Option<&[u8]>,
    loaded: &dyn Fn() -> io::Result<()>,
    before: &dyn Fn(),
    last: &dyn Fn(),
) -> io::Result<()> {
    let l = Loader::pick(tree);
    l.load(kernel, initrd, cmdline)?;
    if let Err(e) = loaded() {
        l.unload();
        return Err(e);
    }
    let mut unmounted = true;
    if unsafe { libc::umount(psboot_rt::MNT_C.as_ptr()) } != 0 {
        let e = io::Error::last_os_error();
        // EINVAL: nothing is mounted there.
        if e.raw_os_error() != Some(libc::EINVAL) {
            psboot_rt::log!("{} stays mounted: {e}", psboot_rt::MNT);
            unmounted = false;
        }
    }
    before();
    // The kexec reboot syncs nothing.
    unsafe { libc::sync() };
    if unmounted {
        last();
    }
    Err(l.start())
}

#[cfg(test)]
mod tests {
    /// Run again on its own, with the variable set.
    #[test]
    fn locked_down_no_variable_is_the_command_line() {
        const NAME: &str = "kexec::tests::locked_down_no_variable_is_the_command_line";
        let given = || psboot_rt::kernel_option("lockdown-test");
        if std::env::var_os("PSBOOT_CMDLINE").is_some_and(|v| v == "psboot.lockdown-test=1") {
            assert!(!super::only_given(false) && given().as_deref() == Some("1"));
            assert!(super::only_given(true) && given().is_none());
            assert_eq!(psboot_rt::kernel_cmdline(), psboot_rt::given_cmdline());
            return;
        }
        let again = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME])
            .env("PSBOOT_CMDLINE", "psboot.lockdown-test=1")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&again.stdout);
        assert!(again.status.success() && out.contains("1 passed"), "{out}");
    }

    #[test]
    fn secure_boot_locks_whatever_the_kernel_says() {
        assert!(super::locked(false, true) && super::locked(true, false) && !super::locked(false, false));
    }

    #[test]
    fn the_locked_answer_opens_a_shell_only_when_not_locked() {
        assert_eq!(super::locked_answer(true), 0);
        // Not what psboot's failure (1), its PSBOOT_SWITCH (3), a panic (101) or a missing psboot (127) ends with.
        assert_eq!(super::locked_answer(false), super::NOT_LOCKED);
        assert!(![0, 1, 3, 101, 127].contains(&super::NOT_LOCKED));
    }

    #[test]
    fn locks() {
        assert!(super::locks("console=ttyS0 lockdown=integrity") && super::locks("lockdown=confidentiality quiet"));
        assert!(!super::locks("psboot.lockdown=integrity lockdown=none quiet"));
    }
}
