//! Every root: the installer's runtime, unpacked into RAM, makes it with its [`METHOD`], by the method contract
//! ([`CONTRACTS`], in docs/contracts.md).
use crate::config::{METHOD_DISK, config};
use crate::mounts::mount_points_read;
use crate::platform::names;
use crate::root::Root;
use crate::store::{Layout, SOURCE, registry_of};
use crate::{Res, log, me, out, progress, run, step};
use psboot_blk::probe::probe;
use psboot_images::settings::Filesystem;
use psboot_registry::{checked, find_layer};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// Where the runtime is unpacked, the method's mounts under it.
pub const DIR: &str = "/run/psboot-install-runtime";
/// Held while a run has the runtime at [`DIR`]: a second run is refused rather than removing the first one's.
const LOCK: &str = "/run/psboot-install-runtime.lock";
/// The method contracts the installer speaks, the one it asks for first. A runtime named in the settings, or one in an
/// image store, may speak the other.
const CONTRACTS: [&str; 2] = ["4", "3"];
/// In the runtime: `METHOD install --image IMAGE [--source oci:DIR] --part PART [--esp ESP | --shared-esp ESP]
/// [--home HOME] --filesystem FS --backend BACKEND --label LABEL [-- ARGS]` makes the root's file system on PART (and
/// a FAT on ESP; a shared ESP keeps the platform's loader and is not formatted, composefs's boot files go beside it),
/// mounts it on [`TARGET`] writable, installs IMAGE there (from the OCI image layout DIR, [`crate::store::SOURCE`],
/// when given) with the file system on HOME for its /home, and writes to [`TREE`] where the installed system's tree
/// is. It leaves its mounts; the label is the installer's to set, last: a root without it is unfinished.
pub const METHOD: &str = "/usr/libexec/psboot-install/method";
pub const TARGET: &str = "/target";
pub const TREE: &str = "/run/psboot-install/tree";
/// In the runtime, METHOD_PLATFORM: a copy of the installer, which does the platform's steps the method asks for
/// ([`crate::platform::Platform::step`]).
pub const PLATFORM: &str = "/run/psboot-install/platform";
const FS_IOC_SETFSLABEL: libc::Ioctl = 0x4100_9432;
const WATCH_INTERVAL: Duration = Duration::from_secs(20);
/// How often [`watch`] looks, for the progress it shows.
const LOOK: Duration = Duration::from_millis(250);
/// How long a busy mount is given, and how often it is tried.
const BUSY: Duration = Duration::from_secs(5);
const BUSY_AGAIN: Duration = Duration::from_millis(250);

/// Refused when the mount table cannot be read: then nothing under dir is known to be unmounted.
fn mounts_under(dir: &Path) -> Res<Vec<PathBuf>> {
    Ok(mount_points_read()?.into_iter().filter(|p| p.starts_with(dir)).collect())
}

/// Unmounts what is mounted under dir, deepest first: umount -R, which busybox has not. A busy one is tried again
/// for [`BUSY`]: a loop device lets go of its file, and udev of a partition it probes, a moment after the unmount
/// before.
pub fn unmount(dir: &Path) -> Res {
    let end = Instant::now() + BUSY;
    let mut quiet = false;
    loop {
        let mut m = mounts_under(dir)?;
        m.sort_by_key(|p| std::cmp::Reverse(p.as_os_str().len()));
        for p in &m {
            let mut c = Command::new("umount");
            if quiet {
                c.stderr(Stdio::null());
            }
            let _ = c.arg(p).status();
        }
        match mounts_under(dir)?.first() {
            None => return Ok(()),
            Some(p) if Instant::now() >= end => return Err(format!("{} is still mounted", p.display())),
            Some(_) => thread::sleep(BUSY_AGAIN),
        }
        quiet = true;
    }
}

/// Unmounts what is under dir; removes dir only when nothing is left.
fn clean(dir: &Path) -> Res {
    unmount(dir)?;
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("{}: {e}", dir.display())),
        _ => Ok(()),
    }
}

fn unpack(r: impl Read, dir: &Path) -> io::Result<()> {
    let mut a = tar::Archive::new(r);
    a.set_preserve_permissions(true);
    a.set_preserve_ownerships(true);
    a.unpack(dir)
}

/// The runtime into dir from a store's layout, checked already.
fn unpack_stored(runtime: &str, l: &Layout, dir: &Path) -> Res {
    step("Unpacking the installer");
    log(&format!("unpacking the installer runtime {} from {l}", l.digest));
    let layer = psboot_registry::store::first_layer(&l.dir, &l.image)?;
    let tar = File::open(&layer).and_then(psboot_registry::unzstd).map_err(|e| format!("{}: {e}", layer.display()))?;
    unpack(tar, dir).map_err(|e| format!("{runtime}: {e}"))
}

/// A runtime a registry is asked for is named by its digest: under a tag the registry gives what it has now, which
/// would run as root. A build with the tests' hooks takes a tag.
pub(crate) fn by_digest(runtime: &str) -> Res {
    let digest = runtime.split_once("@sha256:").map(|(_, d)| d);
    if digest.is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Ok(());
    }
    if cfg!(feature = "test-hooks") {
        log("the runtime is named by a tag, not a digest: whatever the registry has under it now");
        return Ok(());
    }
    Err(format!("the installer runtime {runtime} is named by a tag, not by its digest (name@sha256:…): not run"))
}

/// The artifact `runtime`, `what`, into dir, by way of a file beside it: unpacked as root only once its digest is
/// checked.
fn fetch(runtime: &str, what: &str, dir: &Path) -> Res {
    by_digest(runtime)?;
    crate::clock::set_if_unset(runtime);
    step(&format!("Downloading the {what}"));
    log(&format!("getting the {what} {runtime} from {}", registry_of(runtime)));
    let blob = find_layer(runtime)?;
    let packed = dir.with_extension("tar.zst");
    let r = checked(&blob, &packed).and_then(|tar| unpack(tar, dir).map_err(|e| e.to_string()));
    let _ = fs::remove_file(&packed);
    r.map_err(|e| format!("{runtime}: {e}"))
}

/// The runtime unpacked at `root`, and the contract its method and the installer both speak.
pub struct Runtime<'a> {
    pub root: &'a Path,
    pub(crate) contract: &'static str,
}

impl Runtime<'_> {
    /// Runs [`METHOD`] with args, logging its output as it comes.
    fn method(&self, args: &[&str]) -> Res {
        inside(self.root, METHOD, args, &[("METHOD_CONTRACT", self.contract)])
    }

    /// Like [`Runtime::method`], but returns the exit status instead of failing on one that is not 0. At the
    /// terminal: with its stdin, output not logged.
    pub fn method_code(&self, args: &[&str], terminal: bool, env: &[(&str, &str)]) -> Res<i32> {
        inside_code(self.root, METHOD, args, terminal, &[&[("METHOD_CONTRACT", self.contract)], env].concat())
    }

    /// What `METHOD backends` says ([`crate::backends`]); None from a method of contract 3, which has no such command.
    pub fn backends(&self) -> Res<Option<String>> {
        if self.contract == "3" {
            return Ok(None);
        }
        let o = chrooted(self.root, METHOD, &["backends"], false, &[("METHOD_CONTRACT", self.contract)])?.output();
        let o = o.map_err(|e| format!("{METHOD}: {e}"))?;
        if !o.status.success() {
            return Err(format!(
                "{METHOD} backends failed ({}): {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
        Ok(Some(String::from_utf8_lossy(&o.stdout).into_owned()))
    }

    /// Makes root on part (and esp) with the runtime's [`METHOD`], labels it, then runs then on the installed tree,
    /// mounted.
    pub fn install(
        &self,
        image: &str,
        part: &str,
        esp: Option<&Esp>,
        home: Option<&str>,
        r: &Root,
        then: impl FnOnce(&Path) -> Res,
    ) -> Res {
        let s = &r.stored;
        let root = self.root;
        let source = s.image.as_ref().map(|l| bind_source(root, l)).transpose()?;
        let mut args = vec!["install", "--image", image];
        if let Some(src) = &source {
            args.extend(["--source", src]);
        }
        args.extend(["--part", part, "--filesystem", r.fs.name, "--backend", r.backend.name()]);
        args.extend(["--label", &r.label]);
        match esp {
            Some(Esp::Format(e)) => args.extend(["--esp", e]),
            Some(Esp::Shared(e)) => args.extend(["--shared-esp", e]),
            None => {}
        }
        let home = home.map(|h| home_args(self.contract, h)).transpose()?;
        let (home, home_3) = home.unwrap_or_default();
        args.extend(home.iter().map(String::as_str));
        let more: Vec<&str> = config().method_args.iter().chain(&home_3).map(String::as_str).collect();
        if !more.is_empty() {
            args.push("--");
            args.extend(more);
        }
        watch(image, s.image.as_ref(), part, || self.method(&args))?;
        // Without its label the root is an unfinished install, which the next one overwrites.
        crate::auto::cancel_point()?;
        let tree = root.join(TREE.trim_start_matches('/'));
        let tree = fs::read_to_string(&tree).map_err(|e| format!("{}: {e}", tree.display()))?;
        let tree = root.join(tree.trim().trim_start_matches('/'));
        crate::backends::check_tree(self, image, &tree, r)?;
        step("Writing the boot files");
        set_label(&root.join(TARGET.trim_start_matches('/')), &r.label)?;
        then(&tree)?;
        unsafe { libc::sync() };
        Ok(())
    }
}

/// Runs cmd chrooted into the runtime at root, logging its output as it comes.
pub fn inside(root: &Path, cmd: &str, args: &[&str], env: &[(&str, &str)]) -> Res {
    match inside_code(root, cmd, args, false, env)? {
        0 => Ok(()),
        c => Err(format!("{cmd} {} failed (exit status: {c})", args.join(" "))),
    }
}

/// Like [`inside`], but returns the exit status instead of failing on one that is not 0. At the terminal: with its
/// stdin, output not logged.
fn inside_code(root: &Path, cmd: &str, args: &[&str], terminal: bool, env: &[(&str, &str)]) -> Res<i32> {
    let mut c = chrooted(root, cmd, args, terminal, env)?;
    if !terminal {
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    let mut child = c.spawn().map_err(|e| format!("{cmd}: {e}"))?;
    if !terminal {
        let err = child.stderr.take().unwrap();
        let t = thread::spawn(move || lines(err).for_each(|l| out(&l)));
        lines(child.stdout.take().unwrap()).for_each(|l| out(&l));
        let _ = t.join();
    }
    let s = child.wait().map_err(|e| format!("{cmd}: {e}"))?;
    s.code().ok_or_else(|| format!("{cmd} {} failed ({s})", args.join(" ")))
}

/// The lines `r` reads, what is not UTF-8 in them replaced: read to the end, as a program whose pipe closes stops.
fn lines(r: impl Read) -> impl Iterator<Item = String> {
    let text = |l: Vec<u8>| String::from_utf8_lossy(l.strip_suffix(b"\r").unwrap_or(&l)).into_owned();
    BufReader::new(r).split(b'\n').map_while(Result::ok).map(text)
}

/// cmd chrooted into the runtime, with the method contract's environment and env. The disk, when one is named,
/// goes along for [`PLATFORM`].
fn chrooted(root: &Path, cmd: &str, args: &[&str], terminal: bool, env: &[(&str, &str)]) -> Res<Command> {
    let dir = CString::new(root.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut c = Command::new(cmd);
    c.args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin")
        .env("HOME", "/root")
        .env("TERM", if terminal { "linux" } else { "dumb" })
        .env("LANG", "C.UTF-8")
        .env("METHOD_PLATFORM", PLATFORM)
        .envs(env.iter().copied())
        .envs(config().disk.as_deref().map(|d| (METHOD_DISK, d)));
    unsafe {
        c.pre_exec(move || {
            if libc::chroot(dir.as_ptr()) != 0 || libc::chdir(c"/".as_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    };
    Ok(c)
}

/// The one of [`CONTRACTS`] that the runtime's method answers `contract` with, asked for the first.
fn agreed_contract(root: &Path, runtime: &str, stored: Option<&Layout>) -> Res<&'static str> {
    let o = chrooted(root, METHOD, &["contract"], false, &[("METHOD_CONTRACT", CONTRACTS[0])])?
        .output()
        .map_err(|e| format!("{METHOD}: {e}"))?;
    let theirs = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let theirs = if o.status.success() && !theirs.is_empty() { theirs.as_str() } else { "none" };
    CONTRACTS.into_iter().find(|c| *c == theirs).ok_or_else(|| {
        let (cmd, again) = (names().words.command, names().store_again);
        let store = stored.map_or(String::new(), |l| {
            format!("; it is from {l}, which another version of {cmd} stored: store the image again ({again})")
        });
        format!(
            "{runtime}'s method speaks method contract {theirs}, this {cmd} {}: the runtime and {cmd} do not match{store}",
            CONTRACTS.join(" and ")
        )
    })
}

/// The installer, copied into the runtime as [`PLATFORM`].
fn put_platform(root: &Path) -> Res {
    let to = root.join(PLATFORM.trim_start_matches('/'));
    let dir = to.parent().unwrap();
    fs::create_dir_all(dir).and_then(|_| fs::copy(me(), &to)).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(())
}

/// The interfaces downloads come in on: psboot's network (`--net`), else those of the default routes, else all but
/// the loopback. Not a bridge or a container's: what comes through one came in on another too.
fn interfaces() -> Vec<String> {
    if let Some(n) = &config().net {
        return vec![n.clone()];
    }
    let mut v = routed();
    if v.is_empty() {
        let all = fs::read_dir("/sys/class/net").into_iter().flatten().flatten();
        v = all.map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != "lo").collect();
    }
    v
}

/// The interfaces of this system's default routes.
pub(crate) fn routed() -> Vec<String> {
    default_routes(&fs::read_to_string("/proc/net/route").unwrap_or_default())
}

/// /proc/net/route's interfaces with a route to 0.0.0.0/0.
fn default_routes(routes: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for l in routes.lines().skip(1) {
        let w: Vec<&str> = l.split_whitespace().collect();
        if let [name, "00000000", _, _, _, _, _, "00000000", ..] = w[..]
            && !v.iter().any(|n| n == name)
        {
            v.push(name.to_string());
        }
    }
    v
}

/// Bytes `nets` have received.
fn received(nets: &[String]) -> u64 {
    let rx = |n: &String| fs::read_to_string(format!("/sys/class/net/{n}/statistics/rx_bytes")).ok();
    nets.iter().filter_map(|n| rx(n)?.trim().parse::<u64>().ok()).sum()
}

/// Bytes written to part: its stat's seventh field, in sectors.
fn written(part: &str) -> u64 {
    crate::block_stat(part).and_then(|v| v.get(6).copied()).map_or(0, |s| s * 512)
}

/// Logs what was downloaded and written to part every WATCH_INTERVAL while f runs: bootc, for one, prints no
/// progress without a terminal. The registry knows only the compressed size, so the write has no total. From a
/// store nothing is downloaded: the layout's size instead of the registry's. The step is the download, against the
/// registry's size, until that much came; then, as from a store, the install, how far unknown, its progress what was
/// written. What else the machine receives meanwhile counts too, so the download is a guess, and never more than all
/// of it.
fn watch<T>(image: &str, stored: Option<&Layout>, part: &str, f: impl FnOnce() -> T) -> T {
    let from = stored.map(|l| (l.size(), l.dev().to_string()));
    let total = match &from {
        Some(_) => None,
        None => psboot_registry::size(image).ok().filter(|&t| t > 0),
    };
    let (tx, rx) = mpsc::channel::<()>();
    let part = part.to_string();
    let nets = interfaces();
    let t = thread::spawn(move || {
        let (r0, w0) = (received(&nets), written(&part));
        let (mut last, mut at, mut logged) = ((0, 0), Instant::now(), Instant::now());
        let mut installing = from.is_some();
        step(if installing { "Installing the image" } else { "Downloading the image" });
        while rx.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
            let (r, w) = (received(&nets).saturating_sub(r0), written(&part).saturating_sub(w0));
            match total {
                _ if installing => progress(w, None),
                Some(t) if r >= t => {
                    installing = true;
                    step("Installing the image");
                }
                _ => progress(r, total),
            }
            if logged.elapsed() < WATCH_INTERVAL {
                continue;
            }
            let s = at.elapsed().as_secs_f64() * (1 << 20) as f64;
            let rate = |now: u64, then: u64| now.saturating_sub(then) as f64 / s;
            let of = match total {
                Some(t) if r <= t => format!(" of {} MiB", t >> 20),
                Some(t) => format!(", more than the image's {} MiB with all else received", t >> 20),
                None => String::new(),
            };
            let read = match &from {
                Some((size, dev)) => format!("from the image store on {dev}: {} MiB", size >> 20),
                None => format!("download: {} MiB{of}, {:.1} MiB/s", r >> 20, rate(r, last.0)),
            };
            log(&format!("{read}; write: {} MiB to {part}, {:.1} MiB/s", w >> 20, rate(w, last.1)));
            (last, at, logged) = ((r, w), Instant::now(), Instant::now());
        }
    });
    let r = f();
    drop(tx);
    let _ = t.join();
    r
}

pub fn set_label(dir: &Path, label: &str) -> Res {
    let f = File::open(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut buf = [0u8; 256];
    buf[..label.len()].copy_from_slice(label.as_bytes());
    if unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_SETFSLABEL, buf.as_ptr()) } != 0 {
        return Err(format!("label {label}: {}", io::Error::last_os_error()));
    }
    Ok(())
}

/// Mounts under dir stay there. The bind of /dev would otherwise share the host's peer group where / is
/// shared (systemd), and the runtime's tmpfs on dev/shm would cover the host's /dev/shm.
fn make_private(dir: &Path) -> Res {
    let path = CString::new(dir.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let flags = libc::MS_REC | libc::MS_PRIVATE;
    match unsafe { libc::mount(std::ptr::null(), path.as_ptr(), std::ptr::null(), flags, std::ptr::null()) } {
        0 => Ok(()),
        _ => Err(format!("{}: {}", dir.display(), io::Error::last_os_error())),
    }
}

/// from, a directory, read-only at `to`.
fn bind_ro(from: &Path, to: &Path) -> Res {
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string());
    let (src, dst) = (c(from)?, c(to)?);
    let null = std::ptr::null();
    for flags in [libc::MS_BIND, libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY] {
        if unsafe { libc::mount(src.as_ptr(), dst.as_ptr(), null, flags, std::ptr::null()) } != 0 {
            return Err(format!("{} on {}: {}", from.display(), to.display(), io::Error::last_os_error()));
        }
    }
    make_private(to)
}

/// The image's layout read-only at [`SOURCE`] in the runtime at root: the method's `--source`.
pub fn bind_source(root: &Path, l: &Layout) -> Res<String> {
    bind_ro(&l.dir, &root.join(SOURCE.trim_start_matches('/')))?;
    Ok(format!("oci:{SOURCE}"))
}

/// `path` locked (flock) until the returned file is dropped: another lock of it is refused meanwhile, by `what`.
fn lock(path: &Path, what: &str) -> Res<File> {
    let f = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::EWOULDBLOCK) => format!("{what} ({} is locked)", path.display()),
            _ => format!("{}: {e}", path.display()),
        });
    }
    Ok(f)
}

/// Runs f with the runtime unpacked at DIR, ready to chroot into; removes it after. From the store's layout when
/// `stored` is one, else from its registry.
pub fn with_runtime(runtime: &str, stored: Option<&Layout>, f: impl FnOnce(&Runtime) -> Res) -> Res {
    let _lock = lock(Path::new(LOCK), "another install is running")?;
    drop_partitioner();
    let root = Path::new(DIR);
    clean(root)?;
    fs::create_dir_all(root).map_err(|e| format!("{DIR}: {e}"))?;
    let r = (|| {
        match stored {
            Some(l) => unpack_stored(runtime, l, root)?,
            None => fetch(runtime, "installer", root)?,
        }
        // bootc's podman wants cgroup v2 and /dev/shm.
        mount_in(root, &["dev", "dev/shm", "proc", "sys", "sys/fs/cgroup", "tmp"])?;
        // bootc bind-mounts these from PID 1's root, which in stage-1 does not have them.
        for d in ["/var/lib/containers", "/var/tmp", "/run/udev"] {
            fs::create_dir_all(d).map_err(|e| format!("{d}: {e}"))?;
        }
        let resolv = root.join("etc/resolv.conf");
        let _ = fs::remove_file(&resolv);
        let _ = fs::copy("/etc/resolv.conf", &resolv);
        let contract = agreed_contract(root, runtime, stored)?;
        put_platform(root)?;
        f(&Runtime { root, contract })
    })();
    let c = clean(root);
    r.and(c)
}

/// The machine's directories `dirs` in the one at `root`, to chroot into.
fn mount_in(root: &Path, dirs: &[&str]) -> Res {
    for d in dirs {
        let how = match *d {
            "dev" => ["-o", "bind", "/dev"],
            "proc" => ["-t", "proc", "proc"],
            "sys" => ["-t", "sysfs", "sysfs"],
            "sys/fs/cgroup" => ["-t", "cgroup2", "cgroup2"],
            // tmp without nosuid, which /run has: SELinux lets bootc's copy of itself there enter install_t.
            _ => ["-t", "tmpfs", "tmpfs"],
        };
        let at = root.join(d);
        fs::create_dir_all(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        run("mount", &[&how[..], &[&*at.to_string_lossy()]].concat(), 0)?;
        make_private(&at)?;
    }
    Ok(())
}

/// Where the partitioner is unpacked, and its program: a partitioning tool with a screen of its own.
const PARTITIONER: &str = "/run/psboot-partitioner";
const PARTITIONER_RUN: &str = "/usr/libexec/psboot-partitioner";

/// Held while a run fills, uses or removes the partitioner's directory `dir`: another run is refused meanwhile.
fn lock_partitioner(dir: &Path) -> Res<File> {
    lock(&dir.with_extension("lock"), "the partitioning tool is in use")
}

/// Beside `dir`, once it is whole: the artifact it was unpacked from.
fn partitioners_name(dir: &Path) -> PathBuf {
    dir.with_extension("from")
}

/// `partitioner`: the one this build pins downloaded and unpacked into RAM, for [`partitioner`]. It stays there
/// until an install needs the room ([`drop_partitioner`]).
pub fn get_partitioner() -> Res {
    crate::store::watch_cancel();
    get_partitioner_at(Path::new(PARTITIONER), &config().partitioner)
}

fn get_partitioner_at(dir: &Path, reference: &str) -> Res {
    let _lock = lock_partitioner(dir)?;
    let name = partitioners_name(dir);
    if fs::read_to_string(&name).is_ok_and(|n| n == reference) {
        log("the partitioning tool is here already");
        return Ok(());
    }
    remove_partitioner(dir)?;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let r = fetch(reference, "partitioning tool", dir)
        .and_then(|()| fs::write(&name, reference).map_err(|e| format!("{}: {e}", name.display())));
    if r.is_err() {
        let _ = remove_partitioner(dir);
    }
    r
}

/// Its name first: what is left of it is not whole.
fn remove_partitioner(dir: &Path) -> Res {
    let _ = fs::remove_file(partitioners_name(dir));
    clean(dir)
}

/// The partitioner's memory given back, if it is not in use.
fn drop_partitioner() {
    let dir = Path::new(PARTITIONER);
    if dir.exists()
        && let Err(e) = lock_partitioner(dir).and_then(|_lock| remove_partitioner(dir))
    {
        log(&e);
    }
}

/// The partitioner [`get_partitioner`] unpacked, ready to run on the disks `env` names.
pub fn partitioner<T>(env: &[(&str, &str)], f: impl FnOnce(&mut Command) -> Res<T>) -> Res<T> {
    partitioner_at(Path::new(PARTITIONER), env, f)
}

fn partitioner_at<T>(dir: &Path, env: &[(&str, &str)], f: impl FnOnce(&mut Command) -> Res<T>) -> Res<T> {
    let _lock = lock_partitioner(dir)?;
    if !dir.join(PARTITIONER_RUN.trim_start_matches('/')).exists() {
        return Err("the partitioning tool is not there: get it first".into());
    }
    let r = mount_in(dir, &["dev", "dev/shm", "proc", "sys", "run", "tmp"])
        .and_then(|()| match Path::new("/lib/modules").exists() {
            true => bind_ro(Path::new("/lib/modules"), &dir.join("usr/lib/modules")),
            false => Ok(()),
        })
        .and_then(|()| f(&mut chrooted(dir, PARTITIONER_RUN, &[], false, env)?));
    let u = unmount(dir);
    if u.is_err() {
        // Got again before its next run, which tries once more.
        let _ = fs::remove_file(partitioners_name(dir));
    }
    r.and_then(|t| u.map(|()| t))
}

/// The ESP the method is given with a root: one it formats for the root's boot files (`--esp`), or one that keeps
/// the platform's loader, which it puts them beside (`--shared-esp`).
#[derive(Clone, Debug, PartialEq)]
pub enum Esp {
    Format(String),
    Shared(String),
}

/// The method's arguments by `contract` for a /home on the partition `home`, and those after `--`: contract 3 knows no
/// `--home`, and its method, bootc's, gets the kernel argument that mounts it.
fn home_args(contract: &str, home: &str) -> Res<(Vec<String>, Vec<String>)> {
    if contract != "3" {
        return Ok((vec!["--home".into(), home.into()], vec![]));
    }
    let on = probe(Path::new(home)).ok_or_else(|| format!("{home}, for /home, has no file system"))?;
    Ok((vec![], vec!["--karg".into(), home_karg(Filesystem::named(on.kind)?, &on.uuid)]))
}

/// As psboot-method's of the same name.
fn home_karg(fs: &Filesystem, uuid: &str) -> String {
    format!("systemd.mount-extra=UUID={uuid}:/var/home:{}:{}", fs.name, fs.mount_options.replace(':', "\\x3a"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn output_that_is_not_utf8() {
        let l: Vec<_> = super::lines(&b"a\r\nb\xff\n\nlast"[..]).collect();
        assert_eq!(l, ["a", "b\u{fffd}", "", "last"]);
    }
    #[test]
    fn default_routes() {
        let routes = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                      eth0\t00000000\t0102A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
                      eth0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n\
                      docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n\
                      wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n";
        assert_eq!(super::default_routes(routes), ["eth0", "wlan0"]);
        assert!(super::default_routes("Iface\tDestination\n").is_empty());
    }

    #[test]
    fn homes_arguments() {
        let s = |a: &[&str]| a.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(super::home_args("4", "/dev/sda3"), Ok((s(&["--home", "/dev/sda3"]), vec![])));
        assert!(super::home_args("3", "/dev/null").is_err());
        let karg = |fs| super::home_karg(psboot_images::settings::Filesystem::named(fs).unwrap(), "ab");
        assert_eq!(karg("ext4"), "systemd.mount-extra=UUID=ab:/var/home:ext4:defaults");
        assert_eq!(karg("btrfs"), r"systemd.mount-extra=UUID=ab:/var/home:btrfs:compress=zstd\x3a1");
    }

    #[test]
    fn a_second_run_is_refused() {
        let p = std::env::temp_dir().join(format!("psboot-install-lock-{}", std::process::id()));
        let first = super::lock(&p, "in use").unwrap();
        let second = super::lock(&p, "in use").map(drop);
        assert_eq!(second, Err(format!("in use ({} is locked)", p.display())));
        drop(first);
        // A child another test has forked holds the file, and so the lock, until it execs.
        let mut tries = 0;
        while super::lock(&p, "in use").is_err() {
            tries += 1;
            assert!(tries < 200, "still locked");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn a_partitioner_stays_until_another_is_asked_for() {
        let dir = std::env::temp_dir().join(format!("psboot-partitioner-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tool = dir.join("tool");
        std::fs::write(&tool, "").unwrap();
        let first = super::lock_partitioner(&dir).unwrap();
        let lock = dir.with_extension("lock");
        let refused = Err(format!("the partitioning tool is in use ({} is locked)", lock.display()));
        assert_eq!(super::get_partitioner_at(&dir, "x@sha256:"), refused);
        assert_eq!(super::partitioner_at(&dir, &[], |_| Ok(())), refused);
        assert!(tool.exists());
        drop(first);
        // Whole, it is not got again; another one is, here from no registry.
        std::fs::write(super::partitioners_name(&dir), "x@sha256:").unwrap();
        assert_eq!(super::get_partitioner_at(&dir, "x@sha256:"), Ok(()));
        assert!(tool.exists());
        assert!(super::get_partitioner_at(&dir, "y").is_err());
        assert!(!dir.exists() && !super::partitioners_name(&dir).exists());
        std::fs::remove_file(&lock).unwrap();
    }

    #[test]
    fn a_runtime_by_its_digest_only() {
        let digest = format!("ghcr.io/o/runtime@sha256:{}", "0a".repeat(32));
        assert_eq!(super::by_digest(&digest), Ok(()));
        for tag in ["ghcr.io/o/runtime:latest", "ghcr.io/o/runtime", "ghcr.io/o/runtime@sha256:0a", "x@sha256:"] {
            assert_eq!(super::by_digest(tag).is_err(), !cfg!(feature = "test-hooks"), "{tag}");
        }
    }
}
