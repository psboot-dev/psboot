//! Commands, mounts and the installer's platform steps.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

pub type Res<T = ()> = Result<T, String>;

pub fn out(line: &str) {
    println!("{line}");
}

pub fn log(msg: &str) {
    out(&format!("method: {msg}"));
}

pub fn ask(yes: bool, what: &str, word: &str) -> Res {
    if yes {
        return Ok(());
    }
    print!("{what} Type {word} to go on: ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    (answer.trim() == word).then_some(()).ok_or_else(|| "nothing written".into())
}

/// Runs cmd, then logs its output.
pub fn run(cmd: &str, args: &[&str]) -> Res {
    let o = Command::new(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}"))?;
    String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).lines().for_each(out);
    match o.status.success() {
        true => Ok(()),
        false => Err(format!("{cmd} {} failed ({})", args.join(" "), o.status)),
    }
}

/// Runs cmd and returns its standard output. Its standard error is logged.
pub fn output(cmd: &str, args: &[&str]) -> Res<String> {
    let o = Command::new(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}"))?;
    String::from_utf8_lossy(&o.stderr).lines().for_each(out);
    match o.status.success() {
        true => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
        false => Err(format!("{cmd} {} failed ({})", args.join(" "), o.status)),
    }
}

pub fn ok(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Runs cmd with its output going straight to ours, which the installer logs as it comes.
pub fn live(cmd: &str, args: &[&str]) -> Res {
    live_env(cmd, args, &[])
}

pub fn live_env(cmd: &str, args: &[&str], env: &[(&str, &str)]) -> Res {
    match Command::new(cmd).args(args).envs(env.iter().copied()).status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{cmd} {} failed ({s})", args.join(" "))),
        Err(e) => Err(format!("{cmd}: {e}")),
    }
}

/// Fails while anything on dev is mounted: O_EXCL on a block device.
pub fn unused(dev: &str) -> Res {
    let block = fs::metadata(dev).map_err(|_| format!("no {dev}"))?.file_type().is_block_device();
    let mut o = OpenOptions::new();
    o.read(true);
    if block {
        o.custom_flags(libc::O_EXCL);
    }
    o.open(dev).map(drop).map_err(|e| match e.raw_os_error() {
        Some(libc::EBUSY) => format!("{dev} is in use: something on it is mounted"),
        _ => format!("{dev}: {e}"),
    })
}

/// Puts all that was written to the file system `dir` is on onto the disk.
pub fn syncfs(dir: &Path) -> Res {
    let f = fs::File::open(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    match unsafe { libc::syncfs(f.as_raw_fd()) } {
        0 => Ok(()),
        _ => Err(format!("{}: {}", dir.display(), std::io::Error::last_os_error())),
    }
}

/// dev's file system and its UUID, as blkid finds them on the device itself.
pub fn probe(dev: &str) -> Res<(String, String)> {
    let o = Command::new("blkid").args(["-p", "-o", "export", dev]).output().map_err(|e| format!("blkid: {e}"))?;
    parse_probe(dev, &String::from_utf8_lossy(&o.stdout))
}

/// `blkid -o export`'s TYPE and UUID: the file system's, not btrfs's UUID_SUB (the device's) or the partition's.
fn parse_probe(dev: &str, text: &str) -> Res<(String, String)> {
    let tag = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(String::from);
    let kind = tag("TYPE").ok_or_else(|| format!("{dev}: no file system"))?;
    // The UUID goes into root= on the kernel's command line.
    match tag("UUID") {
        Some(u) if !u.is_empty() && u.chars().all(|c| c.is_ascii_hexdigit() || c == '-') => Ok((kind, u)),
        _ => Err(format!("{dev}: its {kind} has no UUID")),
    }
}

/// Runs f with dev mounted on a new directory in /run.
pub fn with_mounted(dev: &str, f: impl FnOnce(&Path) -> Res) -> Res {
    with_mounted_as(dev, &[], f)
}

/// [`with_mounted`] with mount's options, such as `-o ro`.
pub fn with_mounted_as(dev: &str, opts: &[&str], f: impl FnOnce(&Path) -> Res) -> Res {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let m = Path::new("/run").join(format!("method.{}.{n}", std::process::id()));
    fs::create_dir_all("/run").and_then(|_| fs::create_dir(&m)).map_err(|e| format!("{}: {e}", m.display()))?;
    let dir = m.to_string_lossy().into_owned();
    let r = run("mount", &[opts, &[dev, &dir]].concat()).and_then(|_| {
        let r = f(&m);
        r.and(run("umount", &[&dir]))
    });
    let _ = fs::remove_dir(&m);
    r
}

/// The installer's program for what the method cannot do itself (the method contract's METHOD_PLATFORM).
pub fn platform_program() -> Res<String> {
    named(std::env::var("METHOD_PLATFORM").ok())
}

fn named(program: Option<String>) -> Res<String> {
    program
        .filter(|p| !p.is_empty())
        .ok_or_else(|| "METHOD_PLATFORM is not set: the installer's steps cannot be run".into())
}

/// Runs a step of [`platform_program`]. It does nothing when the installer names no program.
pub fn platform(step: &[&str]) -> Res {
    match platform_program() {
        Ok(p) => live(&p, step),
        Err(_) => Ok(()),
    }
}

/// The environment that the platform's drives need the method's tools to have: `METHOD_PLATFORM env`'s lines.
pub fn platform_env() -> Res<Vec<(String, String)>> {
    parse_env(&output(&platform_program()?, &["env"])?)
}

fn parse_env(lines: &str) -> Res<Vec<(String, String)>> {
    let key = |k: &str| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let pair = |l: &str| l.split_once('=').filter(|(k, _)| key(k)).map(|(k, v)| (k.into(), v.into()));
    lines.lines().map(|l| pair(l).ok_or_else(|| format!("METHOD_PLATFORM env: {l:?} is not KEY=value"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_programs() {
        assert_eq!(named(Some("/run/psboot-install/platform".into())).as_deref(), Ok("/run/psboot-install/platform"));
        for none in [None, Some(String::new())] {
            assert!(named(none).unwrap_err().starts_with("METHOD_PLATFORM is not set"));
        }
    }

    #[test]
    fn platform_envs() {
        let pair = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(parse_env(""), Ok(vec![]));
        assert_eq!(parse_env("A_1=1\nB=x y=z\nC=\n"), Ok(vec![pair("A_1", "1"), pair("B", "x y=z"), pair("C", "")]));
        for bad in ["A", "=1", "A B=1", "A=1\n\n"] {
            assert!(parse_env(bad).unwrap_err().ends_with("is not KEY=value"), "{bad}");
        }
    }

    #[test]
    fn probes() {
        let ext4 = "DEVNAME=/dev/p\nLABEL=ps5root\nUUID=2a527c94-8e2c-4bb8-b908-4523641de005\nVERSION=1.0\nTYPE=ext4\n";
        assert_eq!(parse_probe("/dev/p", ext4), Ok(("ext4".into(), "2a527c94-8e2c-4bb8-b908-4523641de005".into())));
        // The output has btrfs's device UUID first and the partition's tags; probe takes the file system's UUID.
        let btrfs = "DEVNAME=/dev/p\nUUID_SUB=11111111-2222-3333-4444-555555555555\nLABEL=r\n\
                     UUID=0f0e0d0c-0b0a-0908-0706-050403020100\nTYPE=btrfs\nPART_ENTRY_UUID=aaaaaaaa-0000-0000-0000-0\n";
        assert_eq!(parse_probe("/dev/p", btrfs), Ok(("btrfs".into(), "0f0e0d0c-0b0a-0908-0706-050403020100".into())));
        assert_eq!(parse_probe("/dev/p", "DEVNAME=/dev/p\n"), Err("/dev/p: no file system".into()));
        for bad in ["TYPE=xfs\n", "TYPE=xfs\nUUID=\n", "TYPE=xfs\nUUID=a b\n", "TYPE=xfs\nUUID_SUB=ab\n"] {
            assert_eq!(parse_probe("/dev/p", bad), Err("/dev/p: its xfs has no UUID".into()));
        }
    }
}
