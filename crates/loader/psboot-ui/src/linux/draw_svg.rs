//! An SVG drawn by a child process with its limits.
use crate::disk_svg::{PNG_MAX, drawn};
use std::time::Duration;

/// Draws `b` in a child that may have `memory` bytes more data than this process, killed after `time`.
pub(crate) fn draw(b: &[u8], time: Duration, memory: u64) -> Option<Vec<u8>> {
    let limit = mapped()?.saturating_add(memory);
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return None;
    }
    let (r, w) = (fds[0], fds[1]);
    // SAFETY: the child is this thread alone; it draws, writes to the pipe and leaves by _exit, never returning
    // here and running no exit handler (psboot's give the console back).
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe { libc::close(r) };
        // Nothing of the child's on psboot's console: not the message of a panic or of memory it was refused, nor
        // psboot's panic hook, which would take the screen.
        std::panic::set_hook(Box::new(|_| {}));
        let null = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY) };
        if null >= 0 {
            unsafe { libc::dup2(null, 1) };
            unsafe { libc::dup2(null, 2) };
        }
        let rl = libc::rlimit { rlim_cur: limit, rlim_max: limit };
        let ok = unsafe { libc::setrlimit(libc::RLIMIT_DATA, &rl) } == 0 && drawn(b).is_some_and(|p| write_all(w, &p));
        unsafe { libc::_exit(if ok { 0 } else { 1 }) }
    }
    unsafe { libc::close(w) };
    if pid < 0 {
        unsafe { libc::close(r) };
        return None;
    }
    let out = read_until(r, time);
    unsafe { libc::close(r) };
    let mut st = 0;
    if out.is_none() {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    unsafe { libc::waitpid(pid, &mut st, 0) };
    out.filter(|p| libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0 && p.starts_with(b"\x89PNG"))
}

/// The bytes of this process's data (/proc/self/statm's): what RLIMIT_DATA counts, private writable memory. Not
/// its whole address space: a thread's malloc arena reserves 64 MiB that it fills without mapping more.
fn mapped() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(5)?.parse().ok()?;
    Some(pages * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64)
}

fn write_all(fd: i32, mut b: &[u8]) -> bool {
    while !b.is_empty() {
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        if n <= 0 {
            return false;
        }
        b = &b[n as usize..];
    }
    true
}

/// What the pipe brings until its end, [`PNG_MAX`] at most; none when it is not over by `time`.
fn read_until(fd: i32, time: Duration) -> Option<Vec<u8>> {
    let end = std::time::Instant::now() + time;
    let (mut out, mut buf) = (vec![], [0u8; 1 << 16]);
    loop {
        let left = end.saturating_duration_since(std::time::Instant::now());
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        match unsafe { libc::poll(&mut p, 1, left.as_millis().max(1) as i32) } {
            0 => return None,
            n if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => continue,
            n if n < 0 => return None,
            _ => {}
        }
        match unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } {
            0 => return Some(out),
            n if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
            n if n < 0 => return None,
            n => {
                out.extend_from_slice(&buf[..n as usize]);
                if out.len() > PNG_MAX {
                    return None;
                }
            }
        }
        if std::time::Instant::now() >= end {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk_svg::MEMORY;
    use crate::disk_svg::tests::BLUE;

    #[test]
    fn an_svg_that_takes_too_long_is_none() {
        // Turbulence over a filter region 2000 times the picture: over a second to draw in release.
        let slow = br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><filter id="f" x="-1000" y="-1000" width="2000" height="2000"><feTurbulence baseFrequency="0.9" numOctaves="1000000000"/></filter><rect width="64" height="64" filter="url(#f)"/></svg>"#;
        let t = std::time::Instant::now();
        assert!(draw(slow, Duration::from_millis(200), MEMORY).is_none());
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_svg_that_needs_too_much_memory_is_none() {
        let rects: String =
            (0..20_000).map(|i| format!(r#"<rect x="{}" y="{}" width="1" height="1"/>"#, i % 100, i / 200)).collect();
        let big = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">{rects}</svg>"#);
        assert!(draw(big.as_bytes(), Duration::from_secs(60), 1 << 20).is_none());
        assert!(draw(big.as_bytes(), Duration::from_secs(60), MEMORY).is_some());
        assert!(draw(BLUE, Duration::from_secs(2), MEMORY).is_some());
    }
}
