//! What input events and a terminal's keys are in the menu.
use crate::evdev::*;
use crate::tree::keys::KeyName;
use crate::{bind, keymap, line};
#[cfg(any(test, target_os = "uefi"))]
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Key {
    Up,
    Down,
    Left,
    Right,
    First,
    Last,
    Boot,
    Shell,
    Back,
    Edit,
    More,
    Other,
}

/// What an input event is in the menu: [`bind::MENU`]'s, else Other for any other key pressed; a mouse's button and
/// a touch are the pointer's. With Ctrl or Alt down (`chord`) a letter is none of the menu's.
pub(crate) fn key(kind: u16, code: u16, value: i32, chord: bool) -> Option<Key> {
    let pressed = kind == EV_KEY && matches!(value, 1 | 2) && !BTN_MOUSE.contains(&code) && !BTN_DIGI.contains(&code);
    let k = if chord { bind::MENU.keyed(kind, code, value) } else { bind::MENU.event(kind, code, value) };
    k.or(pressed.then_some(Key::Other))
}

/// What a key of a terminal on the serial console is in the menu.
pub(crate) fn term_key(k: line::Key) -> Key {
    bind::MENU.term(k).unwrap_or(Key::Other)
}

/// What a key the menu's binds leave does there ([`bind::hot`]): by the character it types, once when pressed, F1
/// as `h`; nothing with Ctrl or Alt down (`chord`).
pub(crate) fn hot(kind: u16, code: u16, value: i32, shift: bool, chord: bool) -> Option<bind::Hot> {
    if (kind, value) != (EV_KEY, 1) || chord {
        return None;
    }
    bind::hot(if code == KEY_F1 { 'h' } else { keymap::typed(code, shift, false, false)? })
}

/// The same of a key typed on a terminal.
pub(crate) fn term_hot(k: line::Key) -> Option<bind::Hot> {
    match k {
        line::Key::Char(c) => bind::hot(c),
        _ => None,
    }
}

/// A key pressed as a BURG theme names it, for one psboot leaves unbound.
pub(crate) fn burg_key(kind: u16, code: u16, value: i32, shift: bool, ctrl: bool) -> Option<KeyName> {
    if (kind, value) != (EV_KEY, 1) {
        return None;
    }
    Some(match code {
        KEY_F1..=KEY_F10 => KeyName::F((code - KEY_F1 + 1) as u8),
        KEY_TAB => KeyName::Tab,
        KEY_DELETE => KeyName::Delete,
        KEY_BACKSPACE => KeyName::Backspace,
        KEY_SPACE => KeyName::Space,
        _ => match keymap::typed(code, shift && !ctrl, false, false)? {
            c if ctrl => KeyName::Ctrl(Some(c.to_ascii_lowercase()).filter(char::is_ascii_lowercase)?),
            c if c.is_ascii_graphic() => KeyName::Char(c),
            _ => return None,
        },
    })
}

/// The same of a key typed on a terminal.
pub(crate) fn burg_term_key(k: line::Key) -> Option<KeyName> {
    Some(match k {
        line::Key::Char(c) if c.is_ascii_graphic() => KeyName::Char(c),
        line::Key::Tab => KeyName::Tab,
        line::Key::Backspace => KeyName::Backspace,
        line::Key::Delete => KeyName::Delete,
        _ => return None,
    })
}

/// The strokes of a keyboard that says neither when a key is let go nor when it repeats, as the firmware's.
#[cfg(any(test, target_os = "uefi"))]
pub(crate) struct Strokes {
    last: [u16; 2],
    repeats: bool,
    /// The last was typed before the menu, or is that one held since.
    pub(crate) before: bool,
}

#[cfg(any(test, target_os = "uefi"))]
impl Strokes {
    pub(crate) const NONE: Strokes = Strokes::after([0; 2], false);

    pub(crate) const fn after(last: [u16; 2], before: bool) -> Strokes {
        Strokes { last, repeats: false, before }
    }

    /// Whether `key`, `since` the last one, is that one held: it comes again after half a second or so, then faster than
    /// anyone types it. What is typed in between is another press, but after a key from before the menu. One that came
    /// while nobody read has no time: `since` is 0 then.
    pub(crate) fn again(&mut self, key: [u16; 2], since: Duration) -> bool {
        let ms = since.as_millis();
        let timed = match self.repeats {
            _ if self.before => ms < 700,
            true => ms < 200,
            false => ms < 100 || (400..700).contains(&ms),
        };
        self.repeats = std::mem::replace(&mut self.last, key) == key && timed;
        self.before &= self.repeats;
        self.repeats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_held_on_the_firmware() {
        let (d, e) = ([0, 100], [0, 101]);
        let of = |strokes: &[([u16; 2], u64)]| {
            let mut s = Strokes::NONE;
            strokes.iter().map(|&(k, ms)| s.again(k, Duration::from_millis(ms))).collect::<Vec<_>>()
        };
        // Held, a picture drawn meanwhile; let go and pressed again; another key.
        assert_eq!(of(&[(d, 9000), (d, 0), (d, 92), (d, 180), (d, 0)]), [false, true, true, true, true]);
        assert_eq!(of(&[(d, 9000), (d, 500), (d, 20), (d, 900), (e, 20)]), [false, true, true, false, false]);
        // Pressed quickly, or once in a while.
        assert_eq!(of(&[(d, 9000), (d, 150), (d, 200), (d, 350), (d, 800)]), [false; 5]);
        assert_eq!(of(&[(d, 9000), (d, 500), (d, 300), (d, 300)]), [false, true, false, false]);
        // Held since before the menu, until it is let go.
        let mut s = Strokes::after(d, true);
        let mut again = |ms| (s.again(d, Duration::from_millis(ms)), s.before);
        assert_eq!(
            [0, 300, 650, 800, 300].map(&mut again),
            [(true, true), (true, true), (true, true), (false, false), (false, false)]
        );
    }

    #[test]
    fn burg_keys() {
        // F9, Tab, n (49), N, Ctrl-n, a release, an arrow.
        assert_eq!(burg_key(1, 67, 1, false, false), Some(KeyName::F(9)));
        assert_eq!(burg_key(1, 15, 1, false, false), Some(KeyName::Tab));
        assert_eq!(burg_key(1, 49, 1, false, false), Some(KeyName::Char('n')));
        assert_eq!(burg_key(1, 49, 1, true, false), Some(KeyName::Char('N')));
        assert_eq!(burg_key(1, 49, 1, true, true), Some(KeyName::Ctrl('n')));
        assert_eq!((burg_key(1, 49, 0, false, false), burg_key(1, 49, 2, false, false)), (None, None));
        assert_eq!(burg_key(1, 103, 1, false, false), None);
        assert_eq!(burg_term_key(line::Key::Char('q')), Some(KeyName::Char('q')));
    }

    #[test]
    fn keys() {
        assert_eq!(key(1, 108, 1, false), Some(Key::Down));
        assert_eq!(key(1, 108, 2, false), Some(Key::Down));
        assert_eq!(key(1, 108, 0, false), None);
        assert_eq!(key(3, 0x11, -1, false), Some(Key::Up));
        assert_eq!(key(3, 0x11, 0, false), None);
        assert_eq!(key(3, 0x01, 200, false), None);
        assert_eq!(key(1, 0x130, 1, false), Some(Key::Boot));
        assert_eq!((key(1, 0x133, 1, false), key(1, 18, 1, false)), (Some(Key::Edit), Some(Key::Edit)));
        assert_eq!((key(1, 1, 1, false), key(1, 0x131, 1, false)), (Some(Key::Back), Some(Key::Back)));
        assert_eq!(key(3, 0x10, 1, false), Some(Key::Right));
        assert_eq!((key(1, 46, 1, false), key(1, 0x134, 1, false)), (Some(Key::Shell), Some(Key::Shell)));
        assert_eq!(
            (key(1, 0x110, 1, false), key(1, BTN_TOOL_FINGER, 1, false), key(1, BTN_TOUCH, 1, false)),
            (None, None, None)
        );
        let mut d = line::Decoder::default();
        let term = |b: &[u8], d: &mut line::Decoder| d.feed(b).into_iter().map(term_key).collect::<Vec<_>>();
        assert_eq!(
            term(b"\x1b[B\x1bOA\x1b[C\rcex\x10\x1b[5~\x1b", &mut d),
            [Key::Down, Key::Up, Key::Right, Key::Boot, Key::Shell, Key::Edit, Key::Other, Key::Up, Key::First]
        );
        assert_eq!(d.flush().into_iter().map(term_key).collect::<Vec<_>>(), [Key::Back]);
        // Typed keys: with Shift another, once for a press, F1 for help, none with Ctrl or Alt; the menu's binds
        // come first.
        use bind::Hot;
        assert_eq!(
            (key(1, 32, 1, false), hot(1, 32, 1, false, false), hot(1, 32, 1, true, false)),
            (Some(Key::Other), Some(Hot::Preferred), Some(Hot::Default))
        );
        assert_eq!(
            (hot(1, 32, 2, false, false), hot(1, 32, 0, false, false), hot(1, KEY_F1, 1, false, false)),
            (None, None, Some(Hot::Help))
        );
        assert_eq!(
            (hot(1, 3, 1, false, false), hot(1, 48, 1, false, false), hot(1, 48, 1, true, false)),
            (Some(Hot::Entry(1)), None, Some(Hot::Restart))
        );
        assert_eq!(hot(1, 32, 1, false, true), None);
        assert_eq!((term_hot(line::Key::Char('T')), term_hot(line::Key::Up)), (Some(Hot::Shorter), None));
    }
}
