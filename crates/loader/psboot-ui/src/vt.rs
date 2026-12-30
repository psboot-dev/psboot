//! The cells of a text console, for the escapes the menu's text has ([`crate::out`]): one that writes as slowly as a
//! firmware's gets only those that changed.
use crate::line::cols;

/// Its own, light grey on black, and the reverse, as a firmware's console has colours: blue, green, red and bright.
pub(crate) const PLAIN: u8 = 0x07;
const LIT: u8 = 0x70;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Cell {
    /// '\0': the second half of a wide character.
    c: char,
    look: u8,
}

const EMPTY: Cell = Cell { c: ' ', look: PLAIN };

/// Characters of one look for a row and a column.
#[derive(PartialEq, Debug)]
pub(crate) struct Run {
    pub(crate) at: (usize, usize),
    pub(crate) look: u8,
    pub(crate) text: String,
}

pub(crate) struct Screen {
    size: (usize, usize),
    now: Vec<Cell>,
    /// What the console shows.
    shown: Vec<Cell>,
    at: (usize, usize),
    look: u8,
    /// Whether the text cursor shows.
    pub(crate) cursor: bool,
}

/// The firmware's order of the colours, from a terminal's.
fn colour(c: u8) -> u8 {
    (c & 1) << 2 | c & 2 | (c & 4) >> 2
}

impl Screen {
    /// An empty one of `size`, rows and columns.
    pub(crate) fn new(size: (usize, usize)) -> Screen {
        let n = size.0 * size.1;
        Screen { size, now: vec![EMPTY; n], shown: vec![EMPTY; n], at: (0, 0), look: PLAIN, cursor: true }
    }

    pub(crate) fn size(&self) -> (usize, usize) {
        self.size
    }

    /// Takes `s`, and gives what is to be written of it.
    pub(crate) fn write(&mut self, s: &str) -> Vec<Run> {
        let mut rest = s;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            if c == '\x1b' && rest.starts_with('[') {
                let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest.len() - 1);
                self.escape(&rest[1..end], &rest[end..end + 1]);
                rest = &rest[end + 1..];
                continue;
            }
            match c {
                '\n' => self.at = (self.at.0 + 1, 0),
                '\r' => self.at.1 = 0,
                c if c.is_control() => {}
                c => self.put(c),
            }
        }
        self.changed()
    }

    fn put(&mut self, c: char) {
        let ((row, col), (rows, width), n) = (self.at, self.size, cols(c));
        if row < rows && col + n <= width {
            let i = row * width + col;
            // No half of a wide one stays.
            if self.now[i].c == '\0' && col != 0 {
                self.now[i - 1] = EMPTY;
            }
            if col + n < width && self.now[i + n].c == '\0' {
                self.now[i + n] = EMPTY;
            }
            self.now[i] = Cell { c, look: self.look };
            self.now[i + 1..i + n].fill(Cell { c: '\0', look: self.look });
        }
        self.at.1 += n;
    }

    fn escape(&mut self, given: &str, what: &str) {
        let width = self.size.1;
        let here = (self.at.0 * width + self.at.1.min(width)).min(self.now.len());
        match (what, given) {
            ("H", _) => self.at = (0, 0),
            ("K", _) => {
                let end = ((self.at.0 + 1) * width).min(self.now.len());
                self.now[here.min(end)..end].fill(EMPTY);
            }
            ("J", "2") => self.now.fill(EMPTY),
            ("J", _) => self.now[here..].fill(EMPTY),
            ("h", "?25") => self.cursor = true,
            ("l", "?25") => self.cursor = false,
            ("m", _) => given.split(';').for_each(|n| match n.parse().unwrap_or(0) {
                0 => self.look = PLAIN,
                7 => self.look = LIT,
                n @ 30..=37 => self.look = self.look & 0x70 | colour(n - 30),
                n @ 90..=97 => self.look = self.look & 0x70 | 8 | colour(n - 90),
                // No bright one behind text there.
                n @ (40..=47 | 100..=107) => self.look = self.look & 0x0f | colour(n % 10) << 4,
                _ => {}
            }),
            _ => {}
        }
    }

    /// The runs that the console does not show yet. Never the last cell, which would scroll it.
    fn changed(&mut self) -> Vec<Run> {
        let (mut runs, width): (Vec<Run>, _) = (vec![], self.size.1);
        let mut next = None;
        for i in 0..self.now.len().saturating_sub(1) {
            let cell = self.now[i];
            if std::mem::replace(&mut self.shown[i], cell) == cell || cell.c == '\0' {
                continue;
            }
            match runs.last_mut().filter(|r| next == Some(i) && i % width != 0 && r.look == cell.look) {
                Some(r) => r.text.push(cell.c),
                None => runs.push(Run { at: (i / width, i % width), look: cell.look, text: cell.c.into() }),
            }
            next = Some(i + cols(cell.c));
        }
        runs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(s: &mut Screen, text: &str) -> Vec<((usize, usize), u8, String)> {
        s.write(text).into_iter().map(|r| (r.at, r.look, r.text)).collect()
    }

    #[test]
    fn only_what_changed() {
        let mut s = Screen::new((3, 6));
        assert_eq!(runs(&mut s, "\x1b[2J"), []);
        let page = |b: &str| format!("\x1b[H\x1b[?25lab\x1b[K\n\x1b[7m{b}\x1b[0m\x1b[K\n가x\x1b[K\x1b[J");
        assert_eq!(
            runs(&mut s, &page("cd")),
            [((0, 0), 7, "ab".to_string()), ((1, 0), 0x70, "cd".into()), ((2, 0), 7, "가x".into())]
        );
        assert_eq!((s.cursor, s.size()), (false, (3, 6)));
        assert_eq!(runs(&mut s, &page("cd")), []);
        assert_eq!(runs(&mut s, &page("ce")), [((1, 1), 0x70, "e".to_string())]);
        // A wide character goes with both its halves. What is too long is cut, and a row too many has no place.
        assert_eq!(runs(&mut s, "\x1b[Hab\n\ny"), [((2, 0), 7, "y ".to_string())]);
        assert_eq!(runs(&mut s, "\x1b[Habcdefgh\n\n\n\nz"), [((0, 2), 7, "cdef".to_string())]);
    }

    #[test]
    fn colours() {
        let mut s = Screen::new((1, 4));
        // Bright white on blue, red on yellow, which is brown behind text.
        assert_eq!(
            runs(&mut s, "\x1b[97;44ma\x1b[31;103mb\x1b[0mc"),
            [((0, 0), 0x1f, "a".to_string()), ((0, 1), 0x64, "b".into()), ((0, 2), 7, "c".into())]
        );
    }
}
