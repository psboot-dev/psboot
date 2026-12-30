//! psboot.remote=1: an SSH server on the network (dropbear, the remote set's) with the shell the command line's
//! `sh` gives, for the keys in authorized_keys in psboot's directory and no password; none where there is no such
//! shell (Secure Boot, loader.conf's `editor no`). Its host key is made in memory as it starts: the menu shows its
//! fingerprint.
use crate::menu::{LINKS, SETTINGS};
use crate::{Picked, Place, Plugin, keep, log, network, policy, scratch, ui};
use psboot_rt::KEYS;
use std::collections::BTreeSet;
use std::ffi::CString;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

const DROPBEAR: &str = "/usr/sbin/dropbear";
/// dropbearkey as a distribution has it; else dropbear is dropbearkey too.
const KEYGEN: &str = "/usr/bin/dropbearkey";
const KEYS_MAX: u64 = 64 << 10;
const PORT: u16 = 22;
/// How many times the sessions are looked for as they end: one may start a process as another ends.
const END_ROUNDS: usize = 3;
/// How long what is killed may take to be gone, and how often that is looked at.
const END_WAIT: Duration = Duration::from_secs(1);
const END_STEP: Duration = Duration::from_millis(10);
/// The control group of the server and all it starts, in [`scratch::REMOTE_GROUPS`].
const GROUP: &str = "psboot-remote";
const PASSWD: &str = "/etc/passwd";
/// The shell's user where the initramfs has none.
const ROOT: &str = "root:x:0:0:root:/:/bin/sh\n";
const NO_EDITOR: &str = "loader.conf's editor no: no remote shell";

struct State {
    /// psboot.remote=1 as last seen.
    on: bool,
    server: Option<Child>,
    /// The host key's SHA256 fingerprint, and the keys that may log in.
    fingerprint: String,
    keys: usize,
    /// Why there is no server.
    not: Option<String>,
    /// Whether dropbear and the keys file were there at the last start: one that comes later starts it again.
    had: (bool, bool),
}

pub struct Remote(Mutex<State>);

pub static REMOTE: Remote = Remote(Mutex::new(State {
    on: false,
    server: None,
    fingerprint: String::new(),
    keys: 0,
    not: None,
    had: (false, false),
}));

/// The last line dropbear logged.
static SAID: Mutex<String> = Mutex::new(String::new());

fn wanted() -> bool {
    psboot_core::switch("remote") == Some(true)
}

/// The keys in an authorized_keys.
fn keys(text: &str) -> usize {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).count()
}

/// The fingerprint in what dropbearkey says of a key.
fn fingerprint(said: &str) -> Option<&str> {
    said.lines().find_map(|l| l.strip_prefix("Fingerprint: ")).map(str::trim)
}

/// A line of dropbear's log without its `[<pid>] <month> <day> <time> `.
fn message(line: &str) -> &str {
    let line = line.trim();
    let mut rest = line;
    for _ in 0..4 {
        let Some((_, r)) = rest.split_once(' ') else { return line };
        rest = r.trim_start();
    }
    if line.starts_with('[') { rest } else { line }
}

fn address() -> Option<String> {
    psboot_net::lease().map(|(_, l)| l.ip.to_string())
}

/// Whether dropbear and the keys file are there.
fn present() -> (bool, bool) {
    (Path::new(DROPBEAR).exists(), Path::new(KEYS).exists())
}

#[derive(Debug, PartialEq)]
enum Step {
    Begin,
    End,
    /// The policy no longer allows a shell.
    Forbid,
}

/// What [`Remote::follow`] does: psboot.remote=1 `was` and is `wanted`; a server is `running`; what it lacked
/// `came`; the policy `allows` a shell.
fn step(was: bool, wanted: bool, running: bool, came: bool, allows: bool) -> Option<Step> {
    match (was, wanted) {
        (false, true) => Some(Step::Begin),
        (true, false) => Some(Step::End),
        (true, true) if running && !allows => Some(Step::Forbid),
        (true, true) if !running && came => Some(Step::Begin),
        _ => None,
    }
}

/// The server, its host key's fingerprint and how many keys may log in; or why not.
fn serve() -> Result<(Child, String, usize), String> {
    let p = policy();
    if p.locked {
        return Err("Secure Boot: no remote shell".into());
    }
    if !p.console {
        return Err(NO_EDITOR.into());
    }
    if !Path::new(DROPBEAR).exists() {
        return Err("no dropbear: the remote plugin is not there".into());
    }
    let text = psboot_rt::read_text(KEYS, KEYS_MAX).unwrap_or_default();
    let n = keys(&text);
    if n == 0 {
        return Err("no keys in psboot/authorized_keys".into());
    }
    let dir = Path::new(scratch::REMOTE);
    let at = |e: io::Error| e.to_string();
    let _ = fs::remove_dir_all(dir);
    dir.parent().map(fs::create_dir_all);
    fs::DirBuilder::new().mode(0o700).create(dir).map_err(at)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join("authorized_keys"))
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(at)?;
    let passwd = fs::read_to_string(PASSWD).unwrap_or_default();
    if !passwd.lines().any(|l| l.starts_with("root:")) {
        let new = fs::OpenOptions::new().append(true).create(true).mode(0o644).open(PASSWD);
        new.and_then(|mut f| f.write_all(ROOT.as_bytes())).map_err(|e| format!("{PASSWD}: {e}"))?;
    }
    if !Path::new("/dev/pts/ptmx").exists() {
        let _ = fs::create_dir_all("/dev/pts");
        let r = unsafe {
            libc::mount(c"devpts".as_ptr(), c"/dev/pts".as_ptr(), c"devpts".as_ptr(), 0, c"".as_ptr().cast())
        };
        if r != 0 {
            log!("remote: /dev/pts: {}", io::Error::last_os_error());
        }
    }
    let key = dir.join("host_key");
    let mut keygen = Command::new(if Path::new(KEYGEN).exists() { KEYGEN } else { DROPBEAR });
    let made = keygen.arg0("dropbearkey").args(["-t", "ed25519", "-f"]).arg(&key).output();
    let made = made.map_err(|e| format!("dropbearkey: {e}"))?;
    let said = String::from_utf8_lossy(&made.stdout);
    let fp =
        fingerprint(&said).ok_or_else(|| format!("dropbearkey: {}", String::from_utf8_lossy(&made.stderr).trim()))?;
    SAID.lock().unwrap().clear();
    // Public keys only, no forwarding; its log in psboot's.
    let mut c = Command::new(DROPBEAR)
        .arg0("dropbear")
        .args(["-F", "-E", "-s", "-j", "-k", "-p", &PORT.to_string(), "-r"])
        .arg(&key)
        .arg("-D")
        .arg(dir)
        .arg("-P")
        .arg(dir.join("pid"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("dropbear: {e}"))?;
    let said = c.stderr.take().unwrap();
    thread::spawn(move || {
        for l in BufReader::new(said).lines().map_while(Result::ok) {
            log!("remote: {}", l.trim());
            *SAID.lock().unwrap() = message(&l).into();
        }
    });
    if let Err(e) = group(Path::new(scratch::REMOTE_GROUPS), c.id()) {
        log!("remote: no control group: {e}");
    }
    Ok((c, fp.to_string(), n))
}

/// Puts `server` in [`GROUP`], the control groups mounted on `top`: what it starts is in it too, whatever its parent
/// and session.
fn group(top: &Path, server: u32) -> io::Result<()> {
    fs::create_dir_all(top)?;
    let at = CString::new(top.as_os_str().as_bytes())?;
    if !top.join("cgroup.procs").exists()
        && unsafe { libc::mount(c"cgroup2".as_ptr(), at.as_ptr(), c"cgroup2".as_ptr(), 0, std::ptr::null()) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let own = top.join(GROUP);
    fs::create_dir_all(&own)?;
    fs::write(own.join("cgroup.procs"), server.to_string()).inspect_err(|_| {
        let _ = fs::remove_dir(&own);
    })
}

/// Kills all that is in [`GROUP`]: whether none of it is left. Not where there is no such group, or the kernel has no
/// cgroup.kill (before 5.14).
fn end_group(top: &Path) -> bool {
    let own = top.join(GROUP);
    let kill = fs::OpenOptions::new().write(true).open(own.join("cgroup.kill"));
    if kill.and_then(|mut f| f.write_all(b"1")).is_err() {
        return false;
    }
    let left = || fs::read_to_string(own.join("cgroup.events")).is_ok_and(|e| e.contains("populated 1"));
    let end = Instant::now() + END_WAIT;
    while left() && Instant::now() < end {
        sleep(END_STEP);
    }
    let gone = !left();
    let _ = fs::remove_dir(own);
    if let Ok(at) = CString::new(top.as_os_str().as_bytes()) {
        unsafe { libc::umount2(at.as_ptr(), libc::MNT_DETACH) };
    }
    let _ = fs::remove_dir(top);
    gone
}

/// A process's parent and session in its /proc/<pid>/stat; none for one that has ended.
fn stat(text: &str) -> Option<(u32, u32)> {
    let f: Vec<&str> = text[text.rfind(')')? + 1..].split_whitespace().collect();
    match f[..] {
        [state, ..] if state == "Z" || state == "X" => None,
        [_, parent, _, session, ..] => Some((parent.parse().ok()?, session.parse().ok()?)),
        _ => None,
    }
}

/// Each process: its pid, parent and session.
fn processes() -> Vec<(u32, u32, u32)> {
    let Ok(dir) = fs::read_dir("/proc") else { return vec![] };
    let pids = dir.filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok());
    pids.filter_map(|p| {
        let (parent, session) = stat(&fs::read_to_string(format!("/proc/{p}/stat")).ok()?)?;
        Some((p, parent, session))
    })
    .collect()
}

/// Of `all` (pid, parent, session), what `server` started, and what is in a session one of those made, where one
/// that left its parent still is; added to `sessions`. Neither `server` nor what is in psboot's session `own`.
fn started_by(all: &[(u32, u32, u32)], server: u32, own: u32, sessions: &mut BTreeSet<u32>) -> Vec<u32> {
    let mut tree = BTreeSet::from([server]);
    while let Some(&(p, ..)) = all.iter().find(|(p, parent, _)| tree.contains(parent) && !tree.contains(p)) {
        tree.insert(p);
    }
    tree.remove(&server);
    sessions.extend(all.iter().filter(|(p, ..)| tree.contains(p)).map(|&(.., s)| s));
    sessions.retain(|&s| s != own && s != 0);
    all.iter()
        .filter(|(p, _, s)| *p != server && (tree.contains(p) || sessions.contains(s)))
        .map(|&(p, ..)| p)
        .collect()
}

/// Kills what the stopped `server` started, where [`end_group`] could not. dropbear puts each connection in a
/// session of its own, and the shell under it in another, so neither its process group nor its session holds them.
fn end_sessions(server: u32) {
    let own = unsafe { libc::getsid(0) } as u32;
    let mut sessions = BTreeSet::new();
    let mut left = started_by(&processes(), server, own, &mut sessions);
    for _ in 0..END_ROUNDS {
        for &p in &left {
            unsafe { libc::kill(p as i32, libc::SIGKILL) };
        }
        if left.is_empty() {
            return;
        }
        sleep(END_STEP);
        left = started_by(&processes(), server, own, &mut sessions);
    }
    if !left.is_empty() {
        log!("remote: still there: {left:?}");
    }
}

impl State {
    /// A server that ended by itself is none, for the last reason it gave.
    fn reap(&mut self) {
        let Some(Ok(Some(status))) = self.server.as_mut().map(Child::try_wait) else { return };
        self.server = None;
        let said = SAID.lock().unwrap().clone();
        let why = if said.is_empty() { status.to_string() } else { said };
        log!("remote: dropbear ended: {why}");
        self.not = Some(format!("dropbear ended: {why}"));
    }
}

impl Remote {
    fn begin(&self) {
        network::NET.bring_up();
        let mut s = self.0.lock().unwrap();
        s.had = present();
        match serve() {
            Ok((c, fp, n)) => {
                log!("remote: SSH on port {PORT}, host key {fp}");
                (s.server, s.fingerprint, s.keys, s.not) = (Some(c), fp, n, None);
            }
            Err(e) => {
                log!("remote: {e}");
                s.not = Some(e);
            }
        }
    }

    /// The server and every session it started end: none reaches what boots on this kernel. Its host key goes.
    fn end(&self) {
        let mut s = self.0.lock().unwrap();
        let server = s.server.take();
        // The sessions of a server that ended by itself are in the group too.
        let gone = end_group(Path::new(scratch::REMOTE_GROUPS));
        if let Some(mut c) = server {
            if !gone {
                // Stopped, it lets no one else in, and its sessions are still its children.
                unsafe { libc::kill(c.id() as i32, libc::SIGSTOP) };
                end_sessions(c.id());
            }
            unsafe { libc::kill(c.id() as i32, libc::SIGKILL) };
            let _ = c.wait();
            log!("remote: stopped");
        }
        let _ = fs::remove_dir_all(scratch::REMOTE);
        s.not = None;
    }

    /// Starts it each time psboot.remote=1 is set (on the command line, or by `set`), and again when dropbear or the
    /// keys file comes after a start that failed; stops it when that goes, or when the policy no longer allows it.
    fn follow(&self) {
        let w = wanted();
        let step = {
            let mut s = self.0.lock().unwrap();
            let was = std::mem::replace(&mut s.on, w);
            let (now, had) = (present(), s.had);
            s.reap();
            let came = (now.0 && !had.0) || (now.1 && !had.1);
            step(was, w, s.server.is_some(), came, policy().console)
        };
        match step {
            Some(Step::Begin) => self.begin(),
            Some(Step::End) => self.end(),
            Some(Step::Forbid) => {
                self.end();
                log!("remote: {NO_EDITOR}");
                self.0.lock().unwrap().not = Some(NO_EDITOR.into());
            }
            None => {}
        }
    }
}

impl Plugin for Remote {
    fn name(&self) -> &'static str {
        "remote"
    }

    fn options(&self) -> &'static [&'static str] {
        &["remote"]
    }

    fn start(&self) {
        self.follow();
    }

    fn items(&self, place: Place) -> Vec<ui::Item> {
        self.follow();
        let s = self.0.lock().unwrap();
        let place_now = if s.on { Place::Corner } else { SETTINGS };
        if place != place_now || (!s.on && !(present().0 && policy().console)) {
            return vec![];
        }
        let look = ui::Look::system("terminal", "Remote shell", ui::accent::SYSTEM);
        if !s.on {
            return vec![ui::Item {
                title: "Remote shell".into(),
                root: "Log in to psboot's command line by ssh".into(),
                value: "Off".into(),
                section: LINKS.into(),
                look,
                ..Default::default()
            }];
        }
        let root = match (&s.not, address()) {
            (Some(why), _) => why.clone(),
            (None, Some(ip)) => format!("ssh root@{ip}"),
            (None, None) => "No address yet".into(),
        };
        vec![ui::Item {
            title: "Remote shell".into(),
            root,
            look,
            tool: true,
            off: s.server.is_none() || address().is_none(),
            ..Default::default()
        }]
    }

    fn picked(&self, place: Place, _n: usize) -> Picked {
        if place == SETTINGS {
            keep::option("Remote shell", "psboot.remote", Some("1"));
            self.follow();
        }
        let note = {
            let s = self.0.lock().unwrap();
            match (&s.not, address()) {
                (Some(why), _) => why.clone(),
                (None, ip) => {
                    let ip = ip.unwrap_or_else(|| "<address>".into());
                    let none = if s.keys == 0 { "\nNo key in psboot/authorized_keys: nobody can log in" } else { "" };
                    format!("ssh root@{ip}{none}\nHost key {}", s.fingerprint)
                }
            }
        };
        let notes = || note.lines().map(String::from).collect();
        let off = [ui::Item { title: "Turn off".into(), ..Default::default() }];
        let menu = ui::Menu { title: "Remote shell", entries: &off, notes: &notes, back: true, ..Default::default() };
        if let ui::Choice::Boot(_) = ui::choose(menu) {
            keep::option("Remote shell", "psboot.remote", None);
            self.follow();
        }
        Picked::Nothing
    }

    fn stop(&self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn said() {
        let out = "Public key portion is:\nssh-ed25519 AAAAC3Nza root@vm\nFingerprint: SHA256:Qub8eAba7Jx\n";
        assert_eq!(fingerprint(out), Some("SHA256:Qub8eAba7Jx"));
        assert_eq!(fingerprint("Generating 256 bit ed25519 key\n"), None);
        assert_eq!(keys("# mine\n\nssh-ed25519 AAAA a@b\n  ssh-rsa AAAA c@d\n"), 2);
        assert_eq!(keys("# none\n\n"), 0);
    }

    #[test]
    fn a_server_follows_the_option_the_plugin_and_the_policy() {
        assert_eq!(step(false, true, false, false, true), Some(Step::Begin));
        assert_eq!(step(true, false, true, false, true), Some(Step::End));
        // A start that failed is tried again only once dropbear or the keys file came.
        assert_eq!(step(true, true, false, false, true), None);
        assert_eq!(step(true, true, false, true, true), Some(Step::Begin));
        assert_eq!(step(true, true, true, true, true), None);
        // loader.conf's editor no, read after the server started.
        assert_eq!(step(true, true, true, false, false), Some(Step::Forbid));
        assert_eq!(step(false, false, false, true, false), None);
    }

    #[test]
    fn a_server_that_ended_is_none() {
        assert_eq!(message("[41] Dec  4 12:00:01 Early exit: No listening ports"), "Early exit: No listening ports");
        assert_eq!(message("not a line of its log at all"), "not a line of its log at all");
        let child = |sh: &str| Command::new("sh").args(["-c", sh]).stdin(Stdio::piped()).spawn().unwrap();
        let mut s = State {
            on: true,
            server: Some(child("read x")),
            fingerprint: String::new(),
            keys: 1,
            not: None,
            had: (true, true),
        };
        s.reap();
        assert!(s.server.is_some() && s.not.is_none(), "it runs");
        // Its input ends, and so does it.
        s.server.as_mut().unwrap().wait().unwrap();
        s.reap();
        assert!(s.server.is_none() && s.not.unwrap().starts_with("dropbear ended: "));
    }

    #[test]
    #[ignore = "needs root and cgroup2"]
    fn the_group_holds_what_left_its_parent_and_session() {
        let top = std::env::temp_dir().join(format!("psboot-groups-{}", std::process::id()));
        assert!(!end_group(&top), "none yet");
        let mut c = Command::new("sh")
            .args(["-c", "read x; setsid sleep 300 >/dev/null & read x"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        group(&top, c.id()).unwrap();
        c.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
        let procs = || fs::read_to_string(top.join(GROUP).join("cgroup.procs")).unwrap_or_default();
        let end = Instant::now() + END_WAIT;
        while procs().lines().count() < 2 && Instant::now() < end {
            sleep(END_STEP);
        }
        assert_eq!(procs().lines().count(), 2);
        // The shell ends; what it left has init for its parent.
        drop(c.stdin.take());
        c.wait().unwrap();
        let left: u32 = procs().trim().parse().unwrap();
        assert!(end_group(&top) && !top.exists());
        assert!(processes().iter().all(|p| p.0 != left), "it is gone");
    }

    #[test]
    fn the_sessions_end_with_the_server() {
        assert_eq!(stat("41 (sh) S 40 41 41 34816 41 4194560"), Some((40, 41)));
        assert_eq!(stat("41 (a) b) (c) R 40 41 7 0"), Some((40, 7)));
        assert_eq!(stat("41 (sh) Z 40 41 41 0"), None);
        assert_eq!(stat("41 (sh"), None);
        // psboot 10 in session 1, its server 20; a connection 21 in its own session, its shell 22 in another; a
        // process 23 that left the shell, now init's; 30 is psboot's other child.
        let all = [(1, 0, 1), (10, 1, 1), (20, 10, 1), (21, 20, 21), (22, 21, 22), (23, 1, 22), (30, 10, 1)];
        let mut sessions = BTreeSet::new();
        assert_eq!(started_by(&all, 20, 1, &mut sessions), [21, 22, 23]);
        // The connection and the shell ended; what the shell left is found by its session.
        assert_eq!(started_by(&[(1, 0, 1), (20, 10, 1), (23, 1, 22)], 20, 1, &mut sessions), [23]);
        // A dropbear that keeps its connections in its own session, which is psboot's.
        let all = [(10, 1, 1), (20, 10, 1), (21, 20, 1), (22, 21, 22), (30, 10, 1)];
        assert_eq!(started_by(&all, 20, 1, &mut BTreeSet::new()), [21, 22]);
    }
}
