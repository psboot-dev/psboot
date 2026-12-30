//! One blob's download.
use crate::log;
use crate::registry::{Blob, Failed, STALL, get};
use psboot_images::oci::Sha256;
use std::io::{self, Read};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Failures in a row after which a download gives up; a failure after [`PROGRESS`] bytes or more starts the count
/// again, so a server that sends a little at a time and stalls does not keep it going.
const RETRIES: u32 = 5;
const PROGRESS: u64 = 1 << 20;
/// Between a request that failed and the next.
const PAUSE: Duration = Duration::from_secs(5);

/// Waits before a failed request is made again, unless the download is cancelled.
pub(crate) fn pause() {
    let end = Instant::now() + PAUSE;
    while Instant::now() < end && !cancelled() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Resumes with Range; gets a new token when the old one expires.
pub struct BlobReader<'a> {
    pub(crate) blob: &'a Blob,
    body: Option<Box<dyn Read + Send>>,
    sha: Sha256,
    fails: u32,
    /// Where the last failure was.
    failed_at: u64,
    /// Why.
    last: String,
    started: Instant,
    reported: Instant,
    shown: Instant,
    /// The total to show progress against, 0 for none; None: not shown.
    pub show: Option<u64>,
    /// Bytes of that total done before this blob.
    pub before: u64,
    pub pos: u64,
    /// Why the last read failed: the zstd decoder hides it.
    pub(crate) failed: Option<String>,
}

impl<'a> BlobReader<'a> {
    pub fn new(blob: &'a Blob) -> Self {
        let now = Instant::now();
        Self {
            blob,
            body: None,
            sha: Sha256::new(),
            fails: 0,
            failed_at: 0,
            last: String::new(),
            started: now,
            reported: now,
            shown: now,
            show: Some(blob.size),
            before: 0,
            pos: 0,
            failed: None,
        }
    }

    pub fn verify(&self) -> Result<(), String> {
        if self.pos != self.blob.size {
            return Err(format!("download stopped at {} of {} bytes", self.pos, self.blob.size));
        }
        let got = self.sha.clone().finish();
        if got != self.blob.digest {
            return Err(format!("digest {got}, expected {}", self.blob.digest));
        }
        Ok(())
    }

    fn rate(&self) -> f64 {
        self.pos as f64 / 1048576.0 / self.started.elapsed().as_secs_f64().max(0.001)
    }

    fn open(&mut self) -> Result<Box<dyn Read + Send>, Failed> {
        let range = format!("bytes={}-", self.pos);
        let headers: &[(&str, &str)] = if self.pos > 0 { &[("Range", &range)] } else { &[] };
        let r = get(&self.blob.repo, &self.blob.url, headers)?;
        if self.pos > 0 {
            if r.status() != 206 {
                return Err(format!("HTTP {} to a Range request", r.status()).into());
            }
            let range = r.headers().get("content-range").and_then(|v| v.to_str().ok()).unwrap_or_default();
            if !resumes(range, self.pos, self.blob.size) {
                return Err(format!("Content-Range {range:?} to a request for bytes from {}", self.pos).into());
            }
        }
        Ok(Box::new(r.into_body().into_reader()))
    }

    fn stop(&mut self, why: String) -> io::Error {
        self.failed = Some(why.clone());
        io::Error::other(why)
    }

    fn fail(&mut self, why: String) {
        self.last = why;
        if self.pos >= self.failed_at + PROGRESS {
            self.fails = 0;
        }
        self.failed_at = self.pos;
        self.fails += 1;
    }

    fn report(&mut self) {
        if let Some(total) = self.show.filter(|_| self.shown.elapsed() >= Duration::from_millis(250)) {
            self.shown = Instant::now();
            crate::progress(self.before + self.pos, total, self.rate());
        }
        if self.reported.elapsed() >= Duration::from_secs(30) {
            self.reported = Instant::now();
            crate::tick();
            log(&format!("{} of {} MiB, {:.1} MiB/s", self.pos >> 20, self.blob.size >> 20, self.rate()));
        }
    }
}

pub(crate) fn cancelled() -> bool {
    crate::CANCEL.load(Ordering::Relaxed)
}

/// Whether a Content-Range (`bytes 5-9/10`, its length maybe `*`) is of a blob of `size` bytes from byte `pos` on.
fn resumes(range: &str, pos: u64, size: u64) -> bool {
    let Some((span, total)) = range.trim().strip_prefix("bytes ").and_then(|r| r.split_once('/')) else {
        return false;
    };
    let from = span.split_once('-').and_then(|(from, _)| from.trim().parse().ok());
    from == Some(pos) && (total.trim() == "*" || total.trim().parse() == Ok(size))
}

impl Read for BlobReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos >= self.blob.size || buf.is_empty() {
                return Ok(0);
            }
            if cancelled() {
                return Err(self.stop("cancelled".into()));
            } else if self.fails >= RETRIES {
                return Err(self.stop(format!("the download failed {RETRIES} times in a row: {}", self.last)));
            }
            if self.body.is_none() {
                match self.open() {
                    Ok(b) => self.body = Some(b),
                    Err(e) if e.for_good() => return Err(self.stop(e.why)),
                    Err(e) => {
                        log(&format!("{}; retrying", e.why));
                        self.fail(e.why);
                        pause();
                        continue;
                    }
                }
            }
            let n = buf.len().min((self.blob.size - self.pos) as usize);
            match self.body.as_mut().unwrap().read(&mut buf[..n]) {
                r @ (Ok(0) | Err(_)) => {
                    self.body = None;
                    let timeout = |e: &io::Error| {
                        matches!(e.get_ref().and_then(|e| e.downcast_ref()), Some(ureq::Error::Timeout(_)))
                    };
                    let why = match r {
                        Ok(_) => "the connection ended".into(),
                        Err(e) if timeout(&e) => format!("nothing came for {} seconds", STALL.as_secs()),
                        Err(e) => format!("the connection ended: {e}"),
                    };
                    log(&format!("{why} at {} MiB; resuming", self.pos >> 20));
                    self.fail(why);
                }
                Ok(n) => {
                    self.pos += n as u64;
                    self.sha.update(&buf[..n]);
                    self.report();
                    return Ok(n);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// A registry that serves `body` as every blob: `first` bytes of it to the first request, after which it sends
    /// nothing more and keeps the connection; to a request with Range, `resumed` and what `range` makes of the
    /// range's start as its Content-Range.
    fn stalling(body: &'static [u8], first: usize, range: fn(usize) -> String) -> crate::Blob {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut kept = vec![];
            for mut s in server.incoming().flatten() {
                let mut from = None;
                for l in BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok) {
                    if l.is_empty() {
                        break;
                    }
                    if let Some(r) = l.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = r.trim_end_matches('-').parse::<usize>().ok();
                    }
                }
                let n = body.len();
                let _ = match from {
                    None => write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n"),
                    Some(f) => write!(
                        s,
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: {}\r\n\r\n",
                        n - f,
                        range(f)
                    ),
                };
                let _ = s.write_all(&body[from.unwrap_or(0)..from.map_or(first, |_| n)]);
                kept.push(s);
            }
        });
        crate::registry::STAND_IN.with(|s| *s.borrow_mut() = Some(endpoint));
        crate::blob("reg.test/o/x", &psboot_images::oci::digest(body), body.len() as u64).unwrap()
    }

    /// A download that stalls is not waited for for ever: it is resumed where it stopped.
    #[test]
    fn a_stalled_download_is_resumed() {
        let b = stalling(b"0123456789", 4, |from| format!("bytes {from}-9/10"));
        let mut r = BlobReader::new(&b);
        let (mut got, start) = (vec![], Instant::now());
        r.read_to_end(&mut got).unwrap();
        r.verify().unwrap();
        assert_eq!(got, b"0123456789");
        assert!(start.elapsed() >= STALL && start.elapsed() < STALL * 10, "{:?}", start.elapsed());
    }

    /// A server that sends a byte to each request and closes is given up on after RETRIES rounds.
    #[test]
    fn a_trickle_is_given_up() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let body = b"0123456789";
        std::thread::spawn(move || {
            for mut s in server.incoming().flatten() {
                let mut from = 0;
                for l in BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok) {
                    if l.is_empty() {
                        break;
                    }
                    if let Some(r) = l.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = r.trim_end_matches('-').parse::<usize>().unwrap();
                    }
                }
                let n = body.len();
                let _ = match from {
                    0 => write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n"),
                    f => write!(
                        s,
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {f}-9/{n}\r\n\r\n",
                        n - f
                    ),
                };
                let _ = s.write_all(&body[from..from + 1]);
            }
        });
        crate::registry::STAND_IN.with(|s| *s.borrow_mut() = Some(endpoint));
        let b = crate::blob("reg.test/o/x", &psboot_images::oci::digest(body), body.len() as u64).unwrap();
        let mut r = BlobReader::new(&b);
        assert!(r.read_to_end(&mut vec![]).is_err());
        assert_eq!(
            r.failed,
            Some(format!("the download failed {RETRIES} times in a row: the connection ended: Peer disconnected"))
        );
        assert_eq!(r.pos, RETRIES as u64);
    }

    /// A blob the registry does not have is asked for once, and the error says why.
    #[test]
    fn a_refused_blob_is_not_retried() {
        crate::standin::serve(crate::standin::Files::new());
        let b = crate::blob("reg.test/o/x", &psboot_images::oci::digest(b"gone"), 4).unwrap();
        let mut r = BlobReader::new(&b);
        let start = Instant::now();
        assert!(r.read_to_end(&mut vec![]).is_err());
        let why = r.failed.unwrap();
        assert!(why.ends_with(": HTTP 404"), "{why}");
        assert!(start.elapsed() < PAUSE);
    }

    /// Resumed, a range that is not the one asked for is not taken for the rest of the blob.
    #[test]
    fn another_range_is_refused() {
        assert!(resumes("bytes 5-9/10", 5, 10) && resumes(" bytes 5-9/* ", 5, 10));
        for bad in ["bytes 0-9/10", "bytes 5-9/11", "bytes 4-9/10", "5-9/10", "bytes */10", ""] {
            assert!(!resumes(bad, 5, 10), "{bad}");
        }
        let b = stalling(b"0123456789", 4, |_| "bytes 0-5/10".into());
        let mut r = BlobReader::new(&b);
        r.pos = 5;
        let e = r.open().err().unwrap();
        assert_eq!(e.why, "Content-Range \"bytes 0-5/10\" to a request for bytes from 5");
    }
}
