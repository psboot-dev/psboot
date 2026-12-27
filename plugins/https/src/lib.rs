//! A psboot plugin: https:// URLs for network boot, the server checked against webpki's roots and the PEM
//! certificates in /etc/psboot/certs (from a plugin; under Secure Boot only from a signed one).
#![cfg_attr(not(test), no_std)]
extern crate alloc;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::net::{Ipv4Addr, SocketAddrV4};
use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;
use psboot_clock::NotYetValid;
use psboot_net::http1::{self, Error};
use psboot_net::url::{self, Bad};
use psboot_plugin::{self as host, GetError, Status};
use rustix::fd::OwnedFd;
use rustix::fs::{self, Mode, OFlags};
use rustix::net::{self, AddressFamily, RecvFlags, SendFlags, SocketType, sockopt};
use rustls::client::UnbufferedClientConnection;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::unbuffered::{AppDataRecord, ConnectionState, EncodeError, EncryptError, UnbufferedStatus};

const RECORD: usize = 18 << 10;
const CERTS: &str = "/etc/psboot/certs";
const TIMEOUT: Duration = Duration::from_secs(30);

struct Https;

psboot_plugin::plugin!(Https);

impl host::Plugin for Https {
    fn get(&self, url: &str, to: &str, max: u64, headers: &[String]) -> Option<Result<u64, GetError>> {
        url.starts_with("https://").then(|| download(url, to, max, headers))
    }
}

fn err(e: impl core::fmt::Display) -> String {
    e.to_string()
}

fn download(url: &str, to: &str, max: u64, headers: &[String]) -> Result<u64, GetError> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::CLOEXEC;
    let out = fs::open(to, flags, Mode::from_raw_mode(0o600)).map_err(err)?;
    let r = fetch(url, &out, max, headers);
    if r.is_err() {
        let _ = fs::unlink(to);
    }
    r
}

/// `https://host[:port]/path?query` as host, port and request target.
fn parse(url: &str) -> Result<(String, u16, String), String> {
    // They would end the request line.
    if url.bytes().any(|c| c <= b' ' || c == 0x7f) {
        return Err("a URL with spaces or control characters".into());
    }
    let (host, port, rest) = url::split(url, "https", 443).map_err(|b| match b {
        Bad::Scheme => "not https://",
        Bad::Port => "a bad port",
        Bad::Host => "a bad host",
    })?;
    let target = rest.split('#').next().unwrap_or_default();
    Ok((host, port, if target.starts_with('/') { target.into() } else { format!("/{target}") }))
}

/// https:// until `end`, on the monotonic clock.
struct Tls {
    end: Duration,
}

impl http1::Scheme for Tls {
    type Error = String;
    type Conn = Conn;
    const NAME: &str = "https";
    const PORT: u16 = 443;

    fn parse(&self, url: &str) -> Result<(String, u16, String), String> {
        parse(url)
    }

    fn connect(&mut self, host: &str, port: u16) -> Result<Conn, String> {
        Conn::open(host, port, self.end)
    }
}

/// The body of `url` into `out`, `max` bytes at most, asked with `headers` (only of the same host and port);
/// follows redirects, to https only.
fn fetch(url: &str, out: &OwnedFd, max: u64, headers: &[String]) -> Result<u64, GetError> {
    // The whole download's limit: a server that sends a byte now and then does not hold the boot menu forever.
    let mut tls = Tls { end: now() + psboot_net::FILE_WAIT };
    http1::get(&mut tls, url, headers, max, &mut |b| write_all(out, b)).map_err(|e| match e {
        Error::Scheme(e) => e.into(),
        Error::Status { code, authenticate } => GetError::Status(Status { code, authenticate }),
        Error::TooManyHeaders(_) => "too many headers".into(),
        Error::TooManyRedirects(_) => "too many redirects".into(),
        Error::Chunk(_) => "a bad chunk".into(),
        e => e.to_string().into(),
    })
}

/// The time a server said, seconds since 1970, and the monotonic clock's seconds then; 0: none asked yet.
static SAID: AtomicU64 = AtomicU64::new(0);
static SAID_AT: AtomicU64 = AtomicU64::new(0);
/// The servers that answered with no time after the build's: they are not asked again.
static SILENT: host::Lock<Vec<String>> = host::Lock::new(vec![]);

fn built() -> u64 {
    env!("BUILT").parse().unwrap_or(0)
}

/// The machine's clock; before [`built`] on one that keeps none.
fn clock() -> u64 {
    rustix::time::clock_gettime(rustix::time::ClockId::Realtime).tv_sec.max(0) as u64
}

/// The time certificates are checked at: the clock's, but not before the plugin was built, nor before what a server
/// said ([`ask_time`]) and the time gone since.
fn time(clock: u64, built: u64, said: u64, since: u64) -> u64 {
    let said = if said == 0 { 0 } else { said.saturating_add(since) };
    clock.max(built).max(said)
}

#[derive(Debug)]
struct Clock;

impl rustls::time_provider::TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        let since = now().as_secs().saturating_sub(SAID_AT.load(Ordering::Relaxed));
        let t = time(clock(), built(), SAID.load(Ordering::Relaxed), since);
        Some(UnixTime::since_unix_epoch(Duration::from_secs(t)))
    }
}

/// On a machine whose clock is not set, the time `host` says, unless a server said it already: a certificate issued
/// after the plugin was built is not valid yet at the build's time. The server is asked on a connection of its own,
/// which takes such a certificate and checks everything else as ever (psboot_clock, as psboot's installer does it);
/// the file comes on one checked as usual, at the time learned. A server that does not say leaves the build's time.
fn ask_time(host: &str, port: u16, end: Duration) -> Result<(), String> {
    let authority = if port == 443 { host.to_string() } else { format!("{host}:{port}") };
    if clock() >= built() || SAID.load(Ordering::Relaxed) != 0 || silent(&authority) {
        return Ok(());
    }
    // A host that cannot be reached fails the download here.
    let mut c = Conn::connect(host, port, end, true)?;
    let head = c.head(&authority);
    host::log(&format!("https: the clock is not set{}", learn(&authority, head, clock(), built())));
    Ok(())
}

fn silent(authority: &str) -> bool {
    SILENT.with(|s| s.iter().any(|a| a == authority))
}

/// Keeps what `head`, `authority`'s answer, says of the time, and says it for the log. A connection that failed says
/// nothing of the server: it is asked again.
fn learn(authority: &str, head: Result<Vec<u8>, String>, clock: u64, built: u64) -> String {
    let date = match head.map(|h| psboot_clock::answer_date(&h)) {
        Err(e) => return format!(", and {authority}'s time: {e}"),
        Ok(Err(e)) => {
            SILENT.with(|s| s.push(authority.into()));
            return format!(", and {authority}'s time: {e}");
        }
        Ok(Ok(date)) => date,
    };
    match psboot_clock::http_date(&date).and_then(|s| psboot_clock::decide(clock, built, Some(s))) {
        Some(t) if t > built => {
            SAID_AT.store(now().as_secs(), Ordering::Relaxed);
            SAID.store(t, Ordering::Relaxed);
            format!(": certificates are checked as of {date}, as {authority} says")
        }
        _ => {
            SILENT.with(|s| s.push(authority.into()));
            format!(", and {authority}'s time, {date:?}, is none after this plugin's build")
        }
    }
}

/// The two configurations of [`config`], made at their first use.
static CONFIGS: host::Lock<[Option<Arc<rustls::ClientConfig>>; 2]> = host::Lock::new([None, None]);

/// The roots and the checks of a connection: with `not_yet_valid`, the one that asks a server its time.
fn config(not_yet_valid: bool) -> Result<Arc<rustls::ClientConfig>, String> {
    if let Some(c) = CONFIGS.with(|c| c[not_yet_valid as usize].clone()) {
        return Ok(c);
    }
    let c = make_config(not_yet_valid)?;
    CONFIGS.with(|cs| cs[not_yet_valid as usize] = Some(c.clone()));
    Ok(c)
}

fn make_config(not_yet_valid: bool) -> Result<Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    for pem in certs() {
        for c in CertificateDer::pem_slice_iter(&pem).flatten() {
            if let Err(e) = roots.add(c) {
                host::log(&format!("https: a certificate in {CERTS}: {e}"));
            }
        }
    }
    // No post-quantum key exchange; rustls' other provider, aws-lc-rs, needs std.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let c = rustls::ClientConfig::builder_with_details(provider.clone(), Arc::new(Clock))
        .with_safe_default_protocol_versions()
        .map_err(err)?;
    let c = match not_yet_valid {
        false => c.with_root_certificates(roots),
        true => c.dangerous().with_custom_certificate_verifier(Arc::new(NotYetValid::new(roots, provider)?)),
    };
    Ok(Arc::new(c.with_no_client_auth()))
}

/// The .pem files in CERTS; one bigger than 1 MiB is left out.
fn certs() -> Vec<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let Ok(dir) = fs::open(CERTS, flags, Mode::empty()) else { return vec![] };
    let Ok(mut d) = fs::Dir::read_from(&dir) else { return vec![] };
    let mut found = vec![];
    while let Some(Ok(e)) = d.read() {
        let Ok(name) = e.file_name().to_str() else { continue };
        if name.ends_with(".pem")
            && let Ok(b) = host::read_file(&format!("{CERTS}/{name}"), 1 << 20)
        {
            found.push(b);
        }
    }
    found
}

/// A TLS connection, and what it brought that is not read yet.
struct Conn {
    tls: UnbufferedClientConnection,
    fd: OwnedFd,
    /// When the download must be done, on the monotonic clock.
    end: Duration,
    tls_in: Vec<u8>,
    used: usize,
    tls_out: Vec<u8>,
    plain: Vec<u8>,
    at: usize,
    eof: bool,
    /// Closed without TLS close_notify: what came may have been cut.
    cut: bool,
}

impl Conn {
    fn open(host: &str, port: u16, end: Duration) -> Result<Conn, String> {
        ask_time(host, port, end)?;
        Conn::connect(host, port, end, false)
    }

    fn connect(host: &str, port: u16, end: Duration, not_yet_valid: bool) -> Result<Conn, String> {
        let ip: Ipv4Addr = match host.parse() {
            Ok(ip) => ip,
            Err(_) => host::resolve(host)?.parse().map_err(err)?,
        };
        let fd = net::socket(AddressFamily::INET, SocketType::STREAM, None).map_err(err)?;
        wait(&fd, end)?;
        net::connect(&fd, &SocketAddrV4::new(ip, port)).map_err(|e| format!("{host}: {e}"))?;
        let name = ServerName::try_from(host.to_string()).map_err(err)?;
        let tls = UnbufferedClientConnection::new(config(not_yet_valid)?, name).map_err(err)?;
        Ok(Conn {
            tls,
            fd,
            end,
            tls_in: vec![0; RECORD],
            used: 0,
            tls_out: vec![],
            plain: vec![],
            at: 0,
            eof: false,
            cut: false,
        })
    }

    /// The head of the server's answer to a HEAD for /, for its Date.
    fn head(&mut self, authority: &str) -> Result<Vec<u8>, String> {
        use http1::Conn as _;
        let ask = format!("HEAD / HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: psboot\r\nConnection: close\r\n\r\n");
        self.send(ask.as_bytes())?;
        let mut head = vec![];
        while !psboot_clock::head_ended(&head) && head.len() <= psboot_clock::HEAD_MAX {
            let more = self.fill()?.to_vec();
            if more.is_empty() {
                break;
            }
            self.consume(more.len());
            head.extend_from_slice(&more);
        }
        if head.is_empty() { Err("the server closed the connection".into()) } else { Ok(head) }
    }

    /// Runs TLS until `data` is sent, or with none until it brings something to read or ends.
    fn drive(&mut self, mut data: Option<&[u8]>) -> Result<(), String> {
        loop {
            wait(&self.fd, self.end)?;
            let UnbufferedStatus { mut discard, state } = self.tls.process_tls_records(&mut self.tls_in[..self.used]);
            let (mut more, mut done) = (false, false);
            match state.map_err(|e| format!("TLS: {e}"))? {
                ConnectionState::ReadTraffic(mut r) => {
                    while let Some(rec) = r.next_record() {
                        let AppDataRecord { discard: d, payload } = rec.map_err(|e| format!("TLS: {e}"))?;
                        discard += d;
                        self.plain.extend_from_slice(payload);
                    }
                }
                ConnectionState::EncodeTlsData(mut e) => {
                    let start = self.tls_out.len();
                    self.tls_out.resize(start + RECORD, 0);
                    let n = match e.encode(&mut self.tls_out[start..]) {
                        Err(EncodeError::InsufficientSize(s)) => {
                            self.tls_out.resize(start + s.required_size, 0);
                            e.encode(&mut self.tls_out[start..])
                        }
                        n => n,
                    };
                    self.tls_out.truncate(start + n.map_err(|e| format!("TLS: {e}"))?);
                }
                ConnectionState::TransmitTlsData(t) => {
                    send_all(&self.fd, &self.tls_out)?;
                    self.tls_out.clear();
                    t.done();
                }
                ConnectionState::BlockedHandshake => more = true,
                ConnectionState::WriteTraffic(mut w) => {
                    if let Some(d) = data.take() {
                        let mut b = vec![0; d.len() + 1024];
                        let n = match w.encrypt(d, &mut b) {
                            Err(EncryptError::InsufficientSize(s)) => {
                                b.resize(s.required_size, 0);
                                w.encrypt(d, &mut b)
                            }
                            n => n,
                        };
                        send_all(&self.fd, &b[..n.map_err(|e| format!("TLS: {e}"))?])?;
                    } else if self.at == self.plain.len() && !self.eof {
                        more = true;
                    } else {
                        done = true;
                    }
                }
                ConnectionState::PeerClosed | ConnectionState::Closed => {
                    self.eof = true;
                    if data.is_some() {
                        return Err("the server closed the connection".into());
                    }
                    done = true;
                }
                _ => return Err("TLS: early data".into()),
            }
            if discard > 0 {
                self.tls_in.copy_within(discard..self.used, 0);
                self.used -= discard;
            }
            if done {
                return Ok(());
            }
            if more {
                if self.tls_in.len() < self.used + RECORD {
                    self.tls_in.resize(self.used + RECORD, 0);
                }
                let (n, _) = net::recv(&self.fd, &mut self.tls_in[self.used..], RecvFlags::empty()).map_err(err)?;
                if n == 0 {
                    self.eof = true;
                    self.cut = true;
                    return if data.is_some() { Err("the server closed the connection".into()) } else { Ok(()) };
                }
                self.used += n;
            }
        }
    }
}

impl http1::Conn for Conn {
    type Error = String;

    fn send(&mut self, data: &[u8]) -> Result<(), String> {
        self.drive(Some(data))
    }

    fn fill(&mut self) -> Result<&[u8], String> {
        if self.at == self.plain.len() {
            self.at = 0;
            self.plain.clear();
            if !self.eof {
                self.drive(None)?;
            }
        }
        Ok(&self.plain[self.at..])
    }

    fn consume(&mut self, n: usize) {
        self.at += n;
    }

    /// Its end is where the server closed: without close_notify, maybe not where it meant to.
    fn whole(&self) -> Result<(), String> {
        if self.cut { Err("the answer ends without TLS close_notify, maybe cut".into()) } else { Ok(()) }
    }
}

/// The socket's timeouts: TIMEOUT, or less where `end` is sooner.
fn wait(fd: &OwnedFd, end: Duration) -> Result<(), String> {
    let left = end.saturating_sub(now());
    if left.is_zero() {
        return Err("timed out".into());
    }
    for t in [sockopt::Timeout::Recv, sockopt::Timeout::Send] {
        sockopt::set_socket_timeout(fd, t, Some(left.min(TIMEOUT))).map_err(err)?;
    }
    Ok(())
}

fn now() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

fn send_all(fd: &OwnedFd, mut b: &[u8]) -> Result<(), String> {
    while !b.is_empty() {
        b = &b[net::send(fd, b, SendFlags::NOSIGNAL).map_err(err)?..];
    }
    Ok(())
}

fn write_all(fd: &OwnedFd, mut b: &[u8]) -> Result<(), String> {
    while !b.is_empty() {
        b = &b[rustix::io::write(fd, b).map_err(err)?..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_net::http1::Head;

    #[test]
    fn urls() {
        assert_eq!(parse("https://boot.lan:8443/a/b").unwrap(), ("boot.lan".into(), 8443, "/a/b".into()));
        assert_eq!(parse("https://boot.lan").unwrap(), ("boot.lan".into(), 443, "/".into()));
        assert!(parse("https://a/b\r\nX: y").is_err());
        assert_eq!(parse("https://boot.lan?q#f").unwrap(), ("boot.lan".into(), 443, "/?q".into()));
        assert_eq!(parse("https://h/a?b=c/d#f").unwrap().2, "/a?b=c/d");
        assert!(parse("https://u@h/").is_err() && parse("https:///x").is_err());
        let to = |base, location: &str| {
            let mut h = Head::new("HTTP/1.1 302 Found").unwrap();
            h.header(&format!("Location: {location}")).unwrap();
            h.redirect(base).unwrap()
        };
        assert_eq!(to("https://a/b/c.txt", "d"), "https://a/b/d");
        assert_eq!(to("https://a/b/c.txt", "/d"), "https://a/d");
        assert_eq!(to("https://a/b", "http://x/"), "http://x/");
        assert_eq!(to("https://a/b/c", "/login?next=https://a/b/c"), "https://a/login?next=https://a/b/c");
        assert_eq!(to("https://a/b/c", "//cdn.a/x"), "https://cdn.a/x");
    }

    #[test]
    fn the_time_certificates_are_checked_at() {
        // A clock that is set; one that is not, before a server said the time and 5 seconds after.
        assert_eq!(time(2000, 1000, 0, 5), 2000);
        assert_eq!(time(76, 1000, 0, 5), 1000);
        assert_eq!(time(76, 1000, 3000, 5), 3005);
        assert_eq!(time(4000, 1000, 3000, 5), 4000);
        assert!(built() > 1_700_000_000 && clock() >= built());
    }

    #[test]
    fn a_server_that_says_no_time() {
        let answer = |date: &str| Ok(format!("HTTP/1.1 200 OK\r\n{date}\r\n").into_bytes());
        // A failure is not kept; an answer without a time, or with an old one, is, for that server alone.
        learn("a", Err("timed out".into()), 76, 1000);
        assert!(!silent("a"));
        learn("a", answer(""), 76, 1000);
        learn("b", answer("Date: Thu, 01 Jan 1970 00:05:00 GMT\r\n"), 76, 1000);
        assert!(silent("a") && silent("b") && !silent("c"));
        assert_eq!(SAID.load(Ordering::Relaxed), 0);
        learn("c", answer("Date: Thu, 01 Jan 1970 01:00:00 GMT\r\n"), 76, 1000);
        assert_eq!(SAID.load(Ordering::Relaxed), 3600);
    }

    #[test]
    fn headers_and_deadline() {
        let to = std::env::temp_dir().join(format!("psboot-https-{}", std::process::id()));
        let r = download("https://127.0.0.1:1/", to.to_str().unwrap(), 1, &["A: b\r\nC: d".into()]);
        assert!(matches!(r, Err(GetError::Other(e)) if e == "a header that is not one"));
        let fd = net::socket(AddressFamily::INET, SocketType::STREAM, None).unwrap();
        assert!(wait(&fd, now() + TIMEOUT).is_ok());
        assert_eq!(wait(&fd, now()), Err("timed out".into()));
    }

    /// PSBOOT_TEST_URL=https://127.0.0.1:.../file, its CA in /etc/psboot/certs.
    #[test]
    #[ignore]
    fn server() {
        let url = std::env::var("PSBOOT_TEST_URL").unwrap();
        let to = "/tmp/psboot-https-test";
        let r = download(&url, to, 1 << 30, &[]);
        assert!(r.is_ok(), "{r:?}");
    }
}
