//! The install a loader's stage-1 runs with the settings it hands over: on the drive the settings' `target=` names,
//! as the platform has it. Exit [`EXIT_NO_NETWORK`]: no network, stage-1 reboots.
use crate::config::config;
use crate::net::{ADDR, address, network_renewed, write_private};
use crate::platform::{names, platform};
use crate::root::Root;
use crate::target::{self, Target};
use crate::{Res, log, me, store};
use psboot_images::installer::{CANCEL, LOG, stopped};
use psboot_images::settings::{self, get, on};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio, exit};
use std::thread::sleep;
use std::time::Duration;

/// The progress page's.
const PORT: u16 = 8085;
/// Lines of the installer's and the kernel's log on the progress page.
const PAGE_LOG_LINES: usize = 80;
const PAGE_KERNEL_LINES: usize = 30;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);
/// syslog(2)'s actions.
const SYSLOG_ACTION_READ_ALL: libc::c_int = 3;
const SYSLOG_ACTION_SIZE_BUFFER: libc::c_int = 10;
/// For serve-log, its own process: the token every request needs, and the step the install is in when that
/// step writes to the disk.
const TOKEN: &str = "/run/psboot-install.token";
const STEP: &str = "/run/psboot-install.step";
/// The page's query after a Restart inside a step that writes to the disk, and the second press's.
const RESTART_ASKED: &str = "restart=ask";
const RESTART_NOW: &str = "now=1";
/// Where the image comes from, for the page.
const FROM: &str = "/run/psboot-install.from";
const TOKEN_LEN: usize = 8;
const TOKEN_CHARS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const REQUEST_HEAD_MAX: u64 = 8192;
const FORBIDDEN: &str = "403 Forbidden";
const NO_TOKEN: &str = "<!doctype html><p>Open the address the TV shows, with its token after ?token=.";
/// After a wrong token: guessing one takes long.
const BAD_TOKEN_DELAY: Duration = Duration::from_secs(1);

/// What `auto` exits with when there is no network: a loader's stage-1 reboots.
pub const EXIT_NO_NETWORK: i32 = 2;

pub fn offline(msg: &str) -> ! {
    log(msg);
    exit(EXIT_NO_NETWORK)
}

pub fn run(root: &str) -> Res {
    if let Ok(f) = crate::net::fresh(LOG, 0o644) {
        let _ = crate::LOG_FILE.set(f);
    }
    for f in [CANCEL, STEP, FROM] {
        let _ = fs::remove_file(f);
    }
    let path = &config().settings;
    let conf = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let conf = conf.as_str();
    let dry = on(conf, settings::DRYRUN);
    let mut dest = platform().target(conf)?;
    let label = get(conf, settings::LABEL).unwrap_or(dest.name());
    let (fs, backend) = (get(conf, settings::FILESYSTEM).unwrap_or(""), get(conf, settings::BACKEND).unwrap_or(""));
    let mut r = Root::parse(fs, label, backend, get(conf, settings::RUNTIME).map(String::from))?;
    if dry {
        log("dryrun: image stores and the network only; nothing is written");
    } else if root != format!("LABEL={label}") && root != format!("PARTLABEL={}", dest.name()) {
        return Err(format!("psboot.root is {root}, not LABEL={label}; not installing"));
    }
    let image = get(conf, settings::IMAGE).ok_or("no image= in the installer settings")?;
    // Before the stores: a bundle's signature is checked by the clock. The file's time was read when the loader started
    // Linux: newer than time= from when its page wrote the settings.
    let time = fs::read_to_string(Path::new("/").join(names().time)).ok();
    if let Some(t) = handed_time(time.as_deref(), get(conf, settings::TIME), now()) {
        crate::clock::set_to(t);
    }
    load_modules();
    // Nothing is written before the image and the runtime are known to be there: the drive found now, made ready in
    // finish. A dry run looks at no drive.
    if !dry {
        dest.find(image, &r)?;
    }
    r.look_in_stores(image, &dest.parts())?;
    if dry && let Some(l) = &r.stored.kernel {
        log(&format!("dryrun: the kernel bundle is in {l}"));
    }
    let page = platform().progress_page();
    if page {
        let _ = fs::write(FROM, r.stored.image_from(image));
    }
    let handed = platform().handed_wifi();
    let (ssid, psk) = match get(conf, settings::WIFI_SSID) {
        Some(s) => (Some(s), get(conf, settings::WIFI_PSK)),
        None => handed.as_ref().map_or((None, None), |(s, p)| (Some(s.as_str()), p.as_deref())),
    };
    let missing = r.stored.missing(image);
    crate::step("Connecting to the network");
    let Some((up, wifi)) = network_renewed(ssid, psk) else {
        let check =
            format!("check the Wi-Fi{} or plug in the ethernet cable", ssid.map_or(String::new(), |s| format!(" {s}")));
        if missing.is_empty() {
            if let Some((what, e)) = r.stored.bundle_offline() {
                offline(&format!("no network: {check}. {what}: {e}"));
            }
            let page = if page { format!(" ({check} for the progress page)") } else { String::new() };
            log(&format!("no network{page}: none needed, the image and the runtime are in image stores"));
            return match dry {
                true => dry_run(image, &r, "the image and the runtime are in image stores"),
                false => finish(dest.as_mut(), image, &r),
            };
        }
        offline(&format!(
            "no network: {check}. {} not in an image store: {}",
            missing.join(" and "),
            names().words.store_how()
        ));
    };
    let addr = address(&up).or_else(|| fs::read_to_string(ADDR).ok());
    log(&match &addr {
        Some(a) => format!("network on {up}: {a}"),
        None => format!("network on {up}"),
    });
    // What no store has, or only a bad copy of, comes from a registry, over https: the image's, else the runtime's.
    let first = if r.stored.image.is_none() { image } else { &r.runtime };
    if !missing.is_empty() || r.stored.bad_kernel.is_some() {
        crate::clock::set_if_unset(first);
    }
    // Its own process: the log stays there when the install fails.
    if page
        && Command::new(me())
            .arg("serve-log")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    {
        let url = format!("http://{}:{PORT}/", addr.as_deref().unwrap_or("?"));
        log(&format!("progress page: {url}"));
        // On the TV only: the log is on the page.
        match new_token() {
            Ok(t) => println!("{}: progress page: {url}?token={t}", names().words.command),
            Err(e) => log(&format!("{TOKEN}: {e}; no progress page")),
        }
    }
    if dry {
        let via = wifi.filter(|w| *w == up).and(ssid).map_or(String::new(), |s| format!("the Wi-Fi {s} and "));
        let works = match missing.is_empty() {
            true => "image stores".to_string(),
            false => format!("{via}{}", store::registry_of(first)),
        };
        return dry_run(image, &r, &format!("{works} work"));
    }
    finish(dest.as_mut(), image, &r)
}

/// The end of a dry run, once what no store has is looked up: `found` says where the install comes from.
fn dry_run(image: &str, r: &Root, found: &str) -> Res {
    if let Some((what, e)) = r.look_up_the_rest(image).first() {
        offline(&format!("dryrun: could not look {what} up: {e}"));
    }
    log(&format!("dryrun: {found}; remove dryrun=, then {}", platform().retry()));
    Ok(())
}

/// The install, once what no store has is looked up: the drive made ready, then the root.
fn finish(dest: &mut dyn Target, image: &str, r: &Root) -> Res {
    if let Some((what, e)) = r.look_up_the_rest(image).first() {
        let bad = [&r.stored.bad_image, &r.stored.bad_runtime, &r.stored.bad_kernel];
        let bad_copy = bad.into_iter().flatten().any(|b| e.ends_with(b.as_str()));
        let place = if bad_copy { "" } else { ", in no image store" };
        return Err(format!("{what}{place}: {e}"));
    }
    installed(dest, r, |dest, prepared| target::install_with(dest, image, true, r, Some(prepared)))
}

/// `install`, which says when it has made the drive ready; when it fails after that, what it made is taken back. One
/// that was cancelled says so, and what is on the drive ([`stopped`]).
fn installed(dest: &mut dyn Target, r: &Root, install: impl FnOnce(&mut dyn Target, &mut bool) -> Res) -> Res {
    let mut prepared = false;
    let Err(e) = install(dest, &mut prepared) else { return Ok(()) };
    let asked = cancelled(&e);
    if !prepared {
        return Err(if asked { stopped("Nothing of the new system was written") } else { e });
    }
    let retry = platform().retry();
    Err(match dest.undo(r) {
        Ok(None) if asked => stopped(&format!("The drive may hold a part of the new system; {retry}")),
        Ok(Some(left)) | Err(left) if asked => stopped(&left),
        Ok(None) => format!("{e}; install failed, {retry}"),
        Ok(Some(undone)) => format!("{e}; install failed; {undone}; {retry}"),
        Err(u) => format!("{e}; install failed; {u}"),
    })
}

/// A new token for the progress page, readable by root only.
fn new_token() -> Res<String> {
    let mut random = File::open("/dev/urandom").map_err(|e| e.to_string())?;
    let mut bytes = std::iter::from_fn(|| {
        let mut b = [0u8];
        random.read_exact(&mut b).ok().map(|_| b[0])
    });
    let t = token_from(&mut bytes).ok_or("/dev/urandom ran out")?;
    let _ = fs::create_dir_all("/run");
    write_private(TOKEN, &t).map_err(|e| e.to_string())?;
    Ok(t)
}

/// TOKEN_LEN of TOKEN_CHARS, each as likely: bytes past the last whole multiple of their count are drawn again.
fn token_from(random: &mut impl Iterator<Item = u8>) -> Option<String> {
    let n = TOKEN_CHARS.len();
    let fair = 256 - 256 % n;
    let mut fair_bytes = random.filter(|&b| (b as usize) < fair);
    (0..TOKEN_LEN).map(|_| fair_bytes.next().map(|b| TOKEN_CHARS[b as usize % n] as char)).collect()
}

/// The error of what stopped because it was asked to, whatever it was doing (`<what>: cancelled`).
const CANCELLED: &str = "cancelled";

pub(crate) fn cancelled(e: &str) -> bool {
    e.strip_suffix(CANCELLED).is_some_and(|what| what.is_empty() || what.ends_with(": "))
}

/// A safe point between steps: stops the install when the page or the menu asked to.
pub fn cancel_point() -> Res {
    match Path::new(CANCEL).exists() {
        true => Err(CANCELLED.into()),
        false => Ok(()),
    }
}

/// A step that writes to the disk, which the page's cancel waits for. Ends when dropped.
pub struct Step;

impl Step {
    pub fn start(what: &str) -> Res<Step> {
        cancel_point()?;
        let _ = fs::write(STEP, what);
        Ok(Step)
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        let _ = fs::remove_file(STEP);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The time to set a clock that reads `now` to: the loader's `file`, else the `setting`, the first that is later.
fn handed_time(file: Option<&str>, setting: Option<&str>, now: u64) -> Option<u64> {
    [file, setting].into_iter().flatten().filter_map(|t| t.trim().parse().ok()).find(|t| now < *t)
}

fn load_modules() {
    for m in crate::kmod::load("installer.list") {
        log(&format!("could not load {m}"));
    }
}

/// The kernel's log, as dmesg shows it.
fn kernel_log() -> String {
    let size = unsafe { libc::klogctl(SYSLOG_ACTION_SIZE_BUFFER, std::ptr::null_mut(), 0) }.max(0) as usize;
    let mut b = vec![0u8; size];
    let n = unsafe { libc::klogctl(SYSLOG_ACTION_READ_ALL, b.as_mut_ptr().cast(), size as _) }.max(0) as usize;
    let log = String::from_utf8_lossy(&b[..n]);
    // Each line starts with its level, as <6>.
    let lines = log.lines().map(|l| l.strip_prefix('<').and_then(|l| l.split_once('>')).map_or(l, |(_, l)| l));
    lines.collect::<Vec<_>>().join("\n")
}

/// The last n lines, for HTML.
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n").replace('&', "&amp;").replace('<', "&lt;")
}

/// The token, when the request's query has the right one.
fn token(query: &str) -> Option<String> {
    let t = fs::read_to_string(TOKEN).ok()?.trim().to_string();
    if t.is_empty() {
        return None;
    }
    query.split('&').any(|kv| kv.strip_prefix("token=") == Some(t.as_str())).then_some(t)
}

/// A Host that is an address or localhost: a page under another name (DNS rebinding) gets nothing.
fn host_ok(host: Option<&str>) -> bool {
    let Some(host) = host.map(str::trim) else { return false };
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or("", |(a, _)| a),
        None => host.rsplit_once(':').map_or(host, |(h, _)| h),
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok()
}

fn page(path: &str, query: &str, token: &str) -> (&'static str, Vec<u8>) {
    let text = |f: &str| String::from_utf8_lossy(&fs::read(f).unwrap_or_default()).replace('\r', "\n");
    match path {
        "/log.txt" => ("text/plain", text(LOG).into_bytes()),
        "/kernel.txt" => ("text/plain", kernel_log().into_bytes()),
        _ => {
            let (last, kernel) = (tail(&text(LOG), PAGE_LOG_LINES), tail(&kernel_log(), PAGE_KERNEL_LINES));
            let from =
                fs::read_to_string(FROM).map_or(String::new(), |f| format!("<p>Installing {}.</p>", tail(&f, 1)));
            let running = !installers().is_empty();
            let cancel = match (running, Path::new(CANCEL).exists()) {
                (true, false) => format!("<button formaction=\"cancel?token={token}\">Cancel the install</button> "),
                _ => String::new(),
            };
            let cancel_asked = Path::new(CANCEL).exists();
            let (asking, restart) =
                restart_button(token, names().restart_into, writing().as_deref(), asked(query), cancel_asked);
            let buttons = format!("<form method=\"post\">{cancel}{restart}</form>");
            let cancelling = match (running && Path::new(CANCEL).exists(), fs::read_to_string(STEP)) {
                (false, _) => String::new(),
                (true, Ok(step)) => format!("<p>Cancelling: the install stops after {}.</p>", tail(&step, 1)),
                (true, Err(_)) => "<p>Cancelling: the install stops before its next step.</p>".to_string(),
            };
            let title = names().title;
            let html = format!(
                "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"10\">\
                 <title>{title}</title>{from}<pre>{last}</pre>{cancelling}{asking}{buttons}\
                 <h3>Kernel</h3><pre>{kernel}</pre>\
                 <p><a href=\"log.txt?token={token}\">whole log</a> · \
                 <a href=\"kernel.txt?token={token}\">kernel log</a></p>"
            );
            ("text/html", html.into_bytes())
        }
    }
}

/// What the page did: in the log, and on the screen.
fn note(msg: &str) {
    let line = format!("{}: {msg}\n", names().words.command);
    for f in [LOG, "/dev/console"] {
        if let Ok(mut f) = fs::OpenOptions::new().append(true).open(f) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// The running installs: this program's `auto`.
fn installers() -> Vec<i32> {
    let me = me();
    let name = me.file_name();
    let ours = |p: i32| {
        let c = fs::read(format!("/proc/{p}/cmdline")).unwrap_or_default();
        let mut a = c.split(|&b| b == 0);
        let exe = a.next().map(|e| Path::new(OsStr::from_bytes(e)).file_name());
        exe.flatten() == name && a.next() == Some(b"auto")
    };
    let pids = fs::read_dir("/proc").into_iter().flatten().flatten();
    pids.filter_map(|e| e.file_name().to_str()?.parse().ok()).filter(|&p| ours(p)).collect()
}

/// The install stops at its next safe point (see [`cancel_point`]): a step that writes to the disk finishes.
fn cancel() {
    if installers().is_empty() || File::create(CANCEL).is_err() {
        return;
    }
    match fs::read_to_string(STEP) {
        Ok(step) => note(&format!("cancelled from the progress page; stopping after {step}")),
        Err(_) => note("cancelled from the progress page; stopping before the next step"),
    }
}

/// The step that writes to the disk, while an install runs one.
fn writing() -> Option<String> {
    if installers().is_empty() {
        return None;
    }
    fs::read_to_string(STEP).ok()
}

/// Whether the page's Restart restarts at once: always outside a step that writes to the disk; inside one, only
/// when pressed again on the page that asked.
fn restart_now(query: &str, writing: bool) -> bool {
    !writing || query.split('&').any(|kv| kv == RESTART_NOW)
}

/// Whether the page is the one after a Restart that asked first.
fn asked(query: &str) -> bool {
    query.split('&').any(|kv| kv == RESTART_ASKED)
}

/// The page's question, when it asks one, and its Restart button.
fn restart_button(token: &str, into: &str, writing: Option<&str>, asked: bool, cancel_asked: bool) -> (String, String) {
    let Some(step) = writing.filter(|_| asked) else {
        return (String::new(), format!("<button formaction=\"reboot?token={token}\">Restart into {into}</button>"));
    };
    let step = tail(step, 1);
    let then = if cancel_asked { "Press" } else { "Cancel the install to stop after it, or press" };
    (
        format!("<p>The install is {step}: a restart now leaves that half done. {then} Restart again.</p>"),
        format!("<button formaction=\"reboot?token={token}&amp;{RESTART_NOW}\">Restart into {into} now</button>"),
    )
}

/// A firmware reboot: the platform's own system starts.
fn reboot() {
    note(&format!("restarting into {} from the progress page", names().restart_into));
    unsafe {
        libc::sync();
        libc::reboot(libc::LINUX_REBOOT_CMD_RESTART);
    }
}

/// The request line and the Host header; None for a request that does not end its head within the limit.
fn request_head(mut r: impl BufRead) -> Option<(String, Option<String>)> {
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut host = None;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 {
            return None;
        }
        let h = h.trim_end();
        if h.is_empty() {
            return Some((line.trim_end().to_string(), host));
        }
        if let Some((k, v)) = h.split_once(':')
            && k.eq_ignore_ascii_case("host")
        {
            host = Some(v.trim().to_string());
        }
    }
}

fn reply(s: &mut TcpStream, status: &str, kind: &str, body: &[u8]) {
    let head =
        format!("HTTP/1.0 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes()).and_then(|_| s.write_all(body));
}

pub fn serve_log() -> Res {
    let l = TcpListener::bind(("0.0.0.0", PORT)).map_err(|e| format!("port {PORT}: {e}"))?;
    for mut s in l.incoming().flatten() {
        let _ = s.set_read_timeout(Some(CLIENT_TIMEOUT));
        let _ = s.set_write_timeout(Some(CLIENT_TIMEOUT));
        let Some((line, host)) = request_head(BufReader::new((&s).take(REQUEST_HEAD_MAX))) else {
            continue;
        };
        if !host_ok(host.as_deref()) {
            reply(&mut s, FORBIDDEN, "text/plain", b"");
            continue;
        }
        let mut w = line.split(' ');
        let (method, target) = (w.next().unwrap_or(""), w.next().unwrap_or("/"));
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let token = token(query);
        if token.is_none() && (method == "POST" || query.contains("token=")) {
            sleep(BAD_TOKEN_DELAY);
        }
        let Some(t) = token else {
            reply(&mut s, FORBIDDEN, "text/html", if method == "POST" { b"" } else { NO_TOKEN.as_bytes() });
            continue;
        };
        if method == "POST" {
            let step = writing();
            let ask = path == "/reboot" && !restart_now(query, step.is_some());
            let back = if ask { format!("/?token={t}&{RESTART_ASKED}") } else { format!("/?token={t}") };
            let head = format!("HTTP/1.0 303 See Other\r\nLocation: {back}\r\nContent-Length: 0\r\n\r\n");
            let _ = s.write_all(head.as_bytes());
            let _ = s.flush();
            match (path, step) {
                ("/cancel", _) => cancel(),
                ("/reboot", Some(step)) if ask => note(&format!("restart pressed during {step}; the page asks first")),
                ("/reboot", _) => reboot(),
                _ => {}
            }
            continue;
        }
        let (kind, body) = page(path, query, &t);
        reply(&mut s, "200 OK", kind, &body);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Dev;
    use crate::runtime::Runtime;

    /// A target whose prepare fails when it has an error, whose root is never there, and whose undo says `undo`.
    struct StandIn {
        prepare: Option<&'static str>,
        undo: Res<Option<String>>,
        undone: usize,
    }

    impl Target for StandIn {
        fn name(&self) -> &'static str {
            "x"
        }
        fn find(&mut self, _: &str, _: &Root) -> Res {
            Ok(())
        }
        fn prepare(&mut self, _: &str, _: &Root) -> Res {
            self.prepare.map_or(Ok(()), |e| Err(e.into()))
        }
        fn undo(&mut self, _: &Root) -> Res<Option<String>> {
            self.undone += 1;
            self.undo.clone()
        }
        fn open_root(&self, _: &Root) -> Res<(String, Dev, Option<String>)> {
            Err("no /dev/x9: was the drive unplugged?".into())
        }
        fn boot_files(&mut self, _: &Path, _: &Root) -> Res {
            Ok(())
        }
        fn parts(&self) -> Vec<String> {
            vec![]
        }
    }

    /// In `w`, the root of a runtime whose `method backends` says what its file `needs` has.
    fn runtime_root(w: &psboot_test::standin::Work) -> std::path::PathBuf {
        let method = "#!/bin/sh\necho \"$METHOD_CONTRACT $*\" >>/asked\ncat /needs && [ -s /needs ]\n";
        psboot_test::standin::runtime(w, "rt", method, &["cat"], &[], None);
        w.p("rt")
    }

    #[test]
    #[ignore = "needs root"]
    fn an_image_the_backend_cannot_take_leaves_the_drive_alone() {
        use crate::backends::tests::{IMG, NEEDS, stored};
        use psboot_images::settings::Backend::{self, Composefs, Ostree};
        crate::free::tests::generic();
        let w = psboot_test::standin::Work::new("psboot-install-backends-auto");
        let layout = stored(&w.p("image"), &[(IMG, b"070701 not an archive")]);
        let rt = runtime_root(&w);
        let run = |needs: &str, backend: Backend, is_stored: bool| {
            fs::write(rt.join("needs"), needs).unwrap();
            let mut r = Root::new(&psboot_images::settings::EXT4, "x", backend, None).unwrap();
            r.stored.image = is_stored.then(|| layout.clone());
            // As far as prepare, which is where the drive is first written.
            let mut t = StandIn { prepare: Some("prepared"), undo: Ok(None), undone: 0 };
            let runtime = Runtime { root: &rt };
            target::install_by(&runtime, &mut t, "img", true, &r, Some(&mut false)).map(drop).unwrap_err()
        };
        assert_eq!(
            run(NEEDS, Composefs, true),
            "img cannot be installed on composefs: it has no systemd-boot \
             (usr/lib/systemd/boot/efi/systemd-boot*.efi); install it on ostree"
        );
        assert_eq!(
            run("ostree\n", Composefs, false),
            "the installer runtime installs no image on composefs, only on ostree"
        );
        let failed = run("", Ostree, false);
        assert!(failed.contains("method backends failed (exit status: 1)"), "{failed}");
        // Nothing needed, a registry's image, which is not looked in, and an initramfs that cannot be read.
        assert_eq!(run(NEEDS, Ostree, true), "prepared");
        assert_eq!(run(NEEDS, Composefs, false), "prepared");
        assert_eq!(run("composefs initramfs:a a\n", Composefs, true), "prepared");
        assert_eq!(fs::read_to_string(rt.join("asked")).unwrap(), "4 backends\n".repeat(6));
    }

    /// After prepare: undone, its error and the undo's said; not after a failed prepare.
    #[test]
    #[ignore = "needs root"]
    fn a_failed_install_is_undone() {
        crate::free::tests::generic();
        let w = psboot_test::standin::Work::new("psboot-install-undone");
        let rt = runtime_root(&w);
        fs::write(rt.join("needs"), "ostree\n").unwrap();
        let r = Root::new(&psboot_images::settings::EXT4, "x", settings::Backend::Ostree, Some("rt".into())).unwrap();
        let run = |prepare, undo| {
            let mut t = StandIn { prepare, undo, undone: 0 };
            let runtime = Runtime { root: &rt };
            let install = |t: &mut dyn Target, prepared: &mut bool| {
                target::install_by(&runtime, t, "img", true, &r, Some(prepared)).map(drop)
            };
            (installed(&mut t, &r, install), t.undone)
        };
        let failed = "no /dev/x9: was the drive unplugged?; install failed";
        assert_eq!(run(Some("full"), Ok(None)), (Err("full".into()), 0));
        assert_eq!(run(None, Ok(None)), (Err(format!("{failed}, install again to retry")), 1));
        assert_eq!(
            run(None, Ok(Some("p removed again".into()))),
            (Err(format!("{failed}; p removed again; install again to retry")), 1)
        );
        assert_eq!(
            run(None, Err("p not removed: busy; remove it with x".into())),
            (Err(format!("{failed}; p not removed: busy; remove it with x")), 1)
        );
    }

    /// What psboot's menu reads of an install that was cancelled, before and after prepare.
    #[test]
    fn a_cancelled_install_says_so_and_what_is_left() {
        use psboot_images::installer::{Said, said};
        crate::free::tests::generic();
        let r = Root::new(&psboot_images::settings::EXT4, "x", settings::Backend::Ostree, Some("rt".into())).unwrap();
        let run = |ready: bool, undo, e: &str| {
            let mut t = StandIn { prepare: None, undo, undone: 0 };
            let install = |_: &mut dyn Target, prepared: &mut bool| {
                *prepared = ready;
                Err(e.to_string())
            };
            format!("psboot-install: {}", installed(&mut t, &r, install).unwrap_err())
        };
        let left = |l: &str| match said(l) {
            Said::Stopped(left) => left.to_string(),
            other => panic!("{l}: {other:?}"),
        };
        assert_eq!(left(&run(false, Ok(None), "cancelled")), "Nothing of the new system was written");
        assert_eq!(left(&run(true, Ok(Some("p removed again".into())), "img: cancelled")), "p removed again");
        assert_eq!(left(&run(true, Err("p not removed: busy".into()), "cancelled")), "p not removed: busy");
        assert_eq!(
            left(&run(true, Ok(None), "cancelled")),
            "The drive may hold a part of the new system; install again to retry"
        );
        for failed in ["no space left", "the job was cancelled"] {
            assert_eq!(said(&run(true, Ok(None), failed)), Said::Log, "{failed}");
        }
    }

    #[test]
    fn the_time_handed_over() {
        assert_eq!(handed_time(Some("200\n"), Some("100"), 76), Some(200));
        assert_eq!(handed_time(Some("x"), Some("100"), 76), Some(100));
        assert_eq!(handed_time(None, Some("100"), 100), None);
    }

    #[test]
    fn every_token_character_is_as_likely() {
        let mut counts = [0usize; 256];
        let mut all = (0..=255u8).cycle().take(256 * TOKEN_LEN);
        while let Some(t) = token_from(&mut all) {
            t.bytes().for_each(|c| counts[c as usize] += 1);
        }
        let used: Vec<usize> = counts.into_iter().filter(|&n| n > 0).collect();
        assert_eq!(used.len(), TOKEN_CHARS.len());
        assert!(used.iter().all(|&n| n == used[0]), "{used:?}");
        // Bytes from 248 on are drawn again; none left: no token.
        let mut high = [248u8, 255, 0, 30, 31].into_iter().chain(std::iter::repeat_n(1, TOKEN_LEN - 3));
        assert_eq!(token_from(&mut high).as_deref(), Some("a9abbbbb"));
        assert_eq!(token_from(&mut [1u8; TOKEN_LEN - 1].into_iter()), None);
    }

    #[test]
    fn only_addresses_as_host() {
        for h in
            ["192.168.0.10:8085", "192.168.0.10", "127.0.0.1:8085", "[fe80::1]:8085", "localhost:8085", "LOCALHOST"]
        {
            assert!(host_ok(Some(h)), "{h}");
        }
        for h in ["evil.example:8085", "evil.example", "192.168.0.10.nip.io", "[fe80::1", "", ":8085"] {
            assert!(!host_ok(Some(h)), "{h}");
        }
        assert!(!host_ok(None));
    }

    #[test]
    fn restart_inside_a_writing_step_asks_first() {
        assert!(restart_now("token=t", false));
        assert!(!restart_now("token=t", true));
        assert!(!restart_now(&format!("token=t&{RESTART_ASKED}"), true));
        assert!(restart_now(&format!("token=t&{RESTART_NOW}"), true));
        assert!(asked(&format!("token=t&{RESTART_ASKED}")) && !asked("token=t"));

        let plain = restart_button("t", "the TV", None, true, false);
        assert_eq!(
            plain,
            (String::new(), r#"<button formaction="reboot?token=t">Restart into the TV</button>"#.into())
        );
        assert_eq!(restart_button("t", "the TV", Some("writing the image"), false, false), plain);
        let (ask, button) = restart_button("t", "the TV", Some("writing the image"), true, false);
        assert!(ask.contains("is writing the image") && ask.contains("Cancel the install"), "{ask}");
        assert!(button.contains(&format!("reboot?token=t&amp;{RESTART_NOW}")), "{button}");
        let (ask, _) = restart_button("t", "the TV", Some("writing the image"), true, true);
        assert!(!ask.contains("Cancel"), "{ask}");
    }

    #[test]
    fn request_head() {
        let head = |r: &[u8]| super::request_head(r);
        let (line, host) = head(b"GET /?token=x HTTP/1.1\r\nhOsT:  10.0.0.2:8085 \r\nAccept: */*\r\n\r\n").unwrap();
        assert_eq!((line.as_str(), host.as_deref()), ("GET /?token=x HTTP/1.1", Some("10.0.0.2:8085")));
        assert_eq!(head(b"GET / HTTP/1.0\r\n\r\n").unwrap().1, None);
        assert!(head(b"GET / HTTP/1.0\r\nHost: 10.0.0.2\r\n").is_none());
    }
}
