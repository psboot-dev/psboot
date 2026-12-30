//! The firmware's text console, for the menu in text.
use super::{pictured, table};
use crate::vt::{PLAIN, Screen};
use std::io;
use uefi_raw::protocol::console::SimpleTextOutputProtocol;
use uefi_raw::{Boolean, Status};

fn out() -> Option<*mut SimpleTextOutputProtocol> {
    let out = table().stdout;
    (!out.is_null() && !unsafe { (*out).mode }.is_null()).then_some(out)
}

pub(super) fn there() -> bool {
    out().is_some()
}

/// The console's rows and columns in the mode it is in.
fn mode_size() -> (usize, usize) {
    let (mut cols, mut rows) = (0, 0);
    let known = out().is_some_and(|out| unsafe {
        ((*out).query_mode)(out, (*(*out).mode).mode.max(0) as usize, &mut cols, &mut rows) == Status::SUCCESS
    });
    if known && cols != 0 && rows != 0 { (rows, cols) } else { (25, 80) }
}

/// A terminal on the console, which it has from the first write on.
pub(crate) struct Tty {
    /// Not where the menu is a picture.
    on: bool,
    screen: Option<Screen>,
}

impl Tty {
    pub(super) fn new() -> Tty {
        Tty { on: !pictured(), screen: None }
    }
}

pub(crate) fn size(_: &Tty) -> (usize, usize) {
    mode_size()
}

/// `text` as the console takes it: a `?` for each character that it does not have.
unsafe fn known(out: *mut SimpleTextOutputProtocol, text: &str) -> Vec<u16> {
    let has = |c: char| {
        let mut one = [0; 3];
        c.encode_utf16(&mut one[..2]);
        c.is_ascii() || unsafe { ((*out).test_string)(out, one.as_ptr().cast()) } == Status::SUCCESS
    };
    let text: String = text.chars().map(|c| if has(c) { c } else { '?' }).collect();
    text.encode_utf16().chain([0]).collect()
}

impl io::Write for Tty {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let Some(out) = out().filter(|_| self.on) else { return Ok(b.len()) };
        let look = |look: u8| _ = unsafe { ((*out).set_attribute)(out, look.into()) };
        let size = mode_size();
        let screen = match self.screen.take().filter(|s| s.size() == size) {
            Some(s) => self.screen.insert(s),
            None => {
                look(PLAIN);
                let _ = unsafe { ((*out).clear_screen)(out) };
                self.screen.insert(Screen::new(size))
            }
        };
        let runs = screen.write(&String::from_utf8_lossy(b));
        unsafe {
            let _ = ((*out).enable_cursor)(out, Boolean::FALSE);
            for r in runs {
                look(r.look);
                let _ = ((*out).set_cursor_position)(out, r.at.1, r.at.0);
                let _ = ((*out).output_string)(out, known(out, &r.text).as_ptr().cast());
            }
            if screen.cursor {
                look(PLAIN);
                let _ = ((*out).set_cursor_position)(out, 0, 0);
                let _ = ((*out).enable_cursor)(out, Boolean::TRUE);
            }
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
