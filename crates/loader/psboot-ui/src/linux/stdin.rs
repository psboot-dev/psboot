//! The serial console's line editing, from stdin.
use super::devices::Raw;
use super::{CONSOLE, size};
use crate::line::{self, Decoder, History, Key, Line};
use crate::out::safe;
use crate::typing::command_key;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Write};

/// The serial console's keys, from stdin.
#[derive(Default)]
pub(crate) struct Stdin {
    bytes: Decoder,
    keys: VecDeque<Key>,
}

impl Stdin {
    /// The next key; None when there is no more to read.
    fn key(&mut self) -> Option<Key> {
        loop {
            if let Some(k) = self.keys.pop_front() {
                return Some(k);
            }
            let mut fd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
            let wait = if self.bytes.waits() { line::REST.as_millis() as _ } else { -1 };
            match unsafe { libc::poll(&mut fd, 1, wait) } {
                0 => self.keys.extend(self.bytes.flush()),
                n if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted => return None,
                n if n < 0 => {}
                _ => {
                    let mut b = [0u8; 64];
                    // Not through std's stdin: what it kept of a read, poll would not see.
                    let n = unsafe { libc::read(0, b.as_mut_ptr().cast(), b.len()) };
                    if n <= 0 {
                        return None;
                    }
                    self.keys.extend(self.bytes.feed(&b[..n as usize]));
                }
            }
        }
    }

    /// A line typed on the serial console after `prompt`, starting as `text`, edited in place; not `shown`
    /// for a passphrase. None for Esc, when stdin ends, and when it is no terminal.
    pub(crate) fn line(
        &mut self,
        prompt: &str,
        text: &str,
        shown: bool,
        history: &mut History,
        complete: &dyn Fn(&str) -> Vec<String>,
    ) -> Option<String> {
        let _raw = Raw::on(0)?;
        let prompt = &safe(prompt);
        let cols = File::open(CONSOLE).map_or(80, |c| size(&c).1);
        let wide: usize = prompt.chars().map(line::cols).sum();
        let room = cols.saturating_sub(wide);
        let mut line = Line::new(text);
        let mut out = io::stdout();
        loop {
            let (typed, at) =
                if shown { line::window(&safe(&line.text()), line.at(), room) } else { Default::default() };
            // The line again, and the cursor back to the caret.
            let _ = write!(out, "\r{prompt}{typed}\x1b[K\r\x1b[{}C", wide + at);
            let _ = out.flush();
            let done = match self.key() {
                Some(Key::Enter) => Some(line.text()),
                Some(Key::Esc) | None => None,
                // They copy the line, and a passphrase has no history or completion.
                Some(Key::Up | Key::Down | Key::Tab) if !shown => continue,
                Some(k) => {
                    if let Some(found) = command_key(&mut line, k, history, complete) {
                        let _ = writeln!(out, "\n{}", safe(&found));
                    }
                    continue;
                }
            };
            let _ = writeln!(out);
            return done;
        }
    }

    /// Whether it is a terminal, not a pipe or a file.
    pub(crate) fn is_tty() -> bool {
        unsafe { libc::isatty(0) == 1 }
    }

    /// A line from stdin that is no terminal, as it comes; None when stdin ends.
    pub(crate) fn piped(prompt: &str) -> Option<String> {
        print!("{}", safe(prompt));
        let _ = io::stdout().flush();
        let mut line = String::new();
        let read = io::stdin().read_line(&mut line);
        println!();
        // Cut in place: a passphrase is not copied.
        line.truncate(line.trim_end_matches(['\n', '\r']).len());
        read.is_ok_and(|n| n > 0).then_some(line)
    }
}
