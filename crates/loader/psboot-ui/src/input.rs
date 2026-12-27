//! Input for the menu: event devices and the serial console's keys.
use crate::evdev::{self, *};
use crate::pointer::{self, Act, Cursor};
use crate::tree::keys::KeyName;
use crate::{CONSOLE, POWER, bind, keymap, line, pad, serial};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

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

/// The keys of a device that were down when a screen opened it. One of them held on repeats, which is no key of this
/// screen: only when it is let go, or pressed again, is it one. Shift, Ctrl and Alt are held for the key after them.
struct Held(Vec<u8>);

impl Held {
    fn of(mut down: Vec<u8>) -> Held {
        for c in [KEY_LEFTSHIFT, KEY_RIGHTSHIFT, KEY_LEFTCTRL, KEY_RIGHTCTRL, KEY_LEFTALT, KEY_RIGHTALT] {
            down[usize::from(c) / 8] &= !(1 << (c % 8));
        }
        Held(down)
    }

    /// Whether an event is such a repeat. Anything else of the key ends that.
    fn stale(&mut self, (kind, code, value): Event) -> bool {
        if kind != EV_KEY || !evdev::has(&self.0, code) {
            return false;
        }
        if value != 2 {
            self.0[usize::from(code) / 8] &= !(1 << (code % 8));
        }
        value == 2
    }

    /// These that are still among `down`.
    fn still(&self, down: &[u8]) -> Held {
        Held(self.0.iter().zip(down).map(|(h, d)| h & d).collect())
    }
}

struct Dev {
    path: PathBuf,
    file: File,
    held: Held,
    kind: pointer::Kind,
    track: pointer::Track,
    /// Its profile, with the buttons it has, when it is a game pad.
    pad: Option<pad::Profile>,
    stick: Option<pad::Stick>,
    repeat: pad::Repeat,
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

/// The same of a key typed on a terminal.
pub(crate) fn term_hot(k: line::Key) -> Option<bind::Hot> {
    match k {
        line::Key::Char(c) => bind::hot(c),
        _ => None,
    }
}

/// A terminal read a key at a time, without echo, until dropped.
pub(crate) struct Raw {
    fd: libc::c_int,
    was: libc::termios,
}

impl Raw {
    /// None when `fd` is no terminal.
    pub(crate) fn on(fd: libc::c_int) -> Option<Raw> {
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut t) } != 0 {
            return None;
        }
        let mut raw = t;
        // Ctrl-c, Ctrl-s and Ctrl-v are keys like the others.
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
        raw.c_iflag &= !(libc::ICRNL | libc::IXON);
        (raw.c_cc[libc::VMIN], raw.c_cc[libc::VTIME]) = (1, 0);
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) };
        Some(Raw { fd, was: t })
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.was) };
    }
}

/// The serial console's keys.
pub(crate) struct Term {
    /// First: dropped before the file is closed.
    _raw: Raw,
    file: File,
    keys: line::Decoder,
}

impl Term {
    pub(crate) fn open() -> Option<Term> {
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(CONSOLE).ok()?;
        Some(Term { _raw: Raw::on(file.as_raw_fd())?, file, keys: Default::default() })
    }

    /// The keys typed since the last read, without waiting.
    fn read(&mut self) -> Vec<line::Key> {
        let mut b = [0u8; 64];
        match self.file.read(&mut b) {
            Ok(n @ 1..) => self.keys.feed(&b[..n]),
            _ => self.keys.lapse(Instant::now()),
        }
    }
}

/// A key that counts as held for a hidden menu: a keyboard's, but not the power button that started the
/// machine, or a pad's button.
fn holds(code: u16) -> bool {
    (code < BTN_MISC && code != KEY_POWER) || BTN_PAD.contains(&code)
}

/// systemd-boot's look for a key as it starts, which shows a hidden menu: a key or a pad's button that is down,
/// or one pressed since `from`, 100 ms at least; on a serial console, a byte that came. With what the character
/// the key types does in the menu ([`bind::hot`]), where it types one: an entry's own key boots that entry.
pub fn held(from: Listening) -> Option<Option<bind::Hot>> {
    keymap::load();
    let term = serial().then(Term::open).flatten();
    // Those that came since are asked too.
    let mut devs = from.devs;
    devs.extend(inputs());
    let of = |codes: Vec<u16>| (!codes.is_empty()).then(|| typed_held(&codes).and_then(bind::hot));
    let down = |f: &File| {
        let keys = evdev::down(f);
        of((0..=KEY_MAX as u16).filter(|&c| holds(c) && evdev::has(&keys, c)).collect())
    };
    if let Some(h) = devs.iter().find_map(down) {
        return Some(h);
    }
    let mut fds: Vec<_> = devs
        .iter()
        .chain(term.as_ref().map(|t| &t.file))
        .map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 })
        .collect();
    let rest = Duration::from_millis(100).saturating_sub(from.at.elapsed());
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, rest.as_millis() as _) };
    let mut b = [0u8; evdev::EVENT_SIZE * 32];
    let pressed = |mut f: &File| {
        let n = f.read(&mut b).unwrap_or(0);
        of(evdev::events(&b[..n]).filter(|&(t, c, v)| t == EV_KEY && v != 0 && holds(c)).map(|e| e.1).collect())
    };
    if let Some(h) = devs.iter().find_map(pressed) {
        return Some(h);
    }
    let mut t = term?;
    let n = t.file.read(&mut b).ok().filter(|&n| n > 0)?;
    let mut keys = t.keys.feed(&b[..n]);
    // The rest of an arrow's bytes, which the menu would take for keys of their own.
    while t.keys.waits() {
        let mut fd = libc::pollfd { fd: t.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        unsafe { libc::poll(&mut fd, 1, line::REST.as_millis() as _) };
        keys.extend(t.read());
    }
    Some(match keys.first() {
        Some(&line::Key::Char(c)) => bind::hot(c),
        _ => None,
    })
}

/// Whether [`held`] finds a key.
pub fn key_held() -> bool {
    held(listen()).is_some()
}

/// Whether a key or a pad's button is down now, without waiting: a keyboard that came after [`held`] looked.
pub fn key_down() -> bool {
    inputs().iter().any(|f| {
        let keys = evdev::down(f);
        (0..=KEY_MAX as u16).any(|c| holds(c) && evdev::has(&keys, c))
    })
}

/// The keyboards and pads there are, their keys kept for [`held`] from then on: the 100 ms pass beside other work.
pub struct Listening {
    at: Instant,
    devs: Vec<File>,
}

pub fn listen() -> Listening {
    Listening { at: Instant::now(), devs: inputs() }
}

fn inputs() -> Vec<File> {
    let devs = fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|e| e.path());
    devs.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event")))
        .filter_map(|p| OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(p).ok())
        .collect()
}

/// The character the keys `codes` held type: the first that is no Shift, with Shift if that is held too; none with
/// Ctrl or Alt.
fn typed_held(codes: &[u16]) -> Option<char> {
    if codes.iter().any(|c| matches!(*c, KEY_LEFTCTRL | KEY_RIGHTCTRL | KEY_LEFTALT | KEY_RIGHTALT)) {
        return None;
    }
    let shift = |c: &u16| matches!(*c, KEY_LEFTSHIFT | KEY_RIGHTSHIFT);
    keymap::typed(*codes.iter().find(|c| !shift(c))?, codes.iter().any(shift), false, false)
}

/// The buttons of a pad that are down, by their places: its keys `down`, its d-pad and its stick.
fn buttons_down(f: &File, down: &[u8], p: &pad::Profile, stick: Option<&pad::Stick>) -> Vec<u16> {
    let keys = (0..=KEY_MAX as u16).filter(|&c| evdev::has(down, c)).filter_map(|c| p.key(c));
    let hats = [ABS_HAT0X, ABS_HAT0Y].into_iter().filter_map(|c| bind::pressed(EV_ABS, c, evdev::abs_info(f, c)[0]));
    keys.chain(hats).chain(stick.into_iter().flat_map(|s| s.holds())).collect()
}

/// What a menu that ended for news had of a device ([`Inputs::carry`]), for the menu that goes on: the keys held
/// since before it, and the button that repeats.
struct Carried {
    path: PathBuf,
    held: Vec<u8>,
    repeat: pad::Repeat,
}

static CARRIED: Mutex<Vec<Carried>> = Mutex::new(vec![]);

/// Event devices, the serial console's keys for the menu, and the pads' profiles.
pub(crate) struct Inputs {
    devs: Vec<Dev>,
    term: Option<Term>,
    profiles: Vec<pad::Profile>,
    /// For the first scan: what a menu before this one had.
    carried: Vec<Carried>,
    /// A key held since before the screen repeated ([`Inputs::held`]).
    stale: bool,
}

impl Inputs {
    /// A screen's: a key that is down as it opens is none of its keys until it is let go.
    pub(crate) fn new(term: Option<Term>) -> Inputs {
        Inputs { carried: vec![], ..Inputs::resumed(term) }
    }

    /// A screen's, with the serial console's keys too when that is the console: whoever is at it answers what
    /// the screen asks, as in the menu.
    pub(crate) fn every() -> Inputs {
        Inputs::new(serial().then(Term::open).flatten())
    }

    /// The menu's, which may go on from one that ended for news: a key pressed in that one and held on repeats here.
    pub(crate) fn resumed(term: Option<Term>) -> Inputs {
        keymap::load();
        let carried = std::mem::take(&mut *CARRIED.lock().unwrap_or_else(|e| e.into_inner()));
        Inputs { devs: vec![], term, profiles: pad::profiles(), carried, stale: false }
    }

    /// The menu ends for news: the next one's [`Inputs::resumed`] go on from these.
    pub(crate) fn carry(&self) {
        let of = |d: &Dev| Carried { path: d.path.clone(), held: d.held.0.clone(), repeat: d.repeat };
        *CARRIED.lock().unwrap_or_else(|e| e.into_inner()) = self.devs.iter().map(of).collect();
    }

    /// Whether a key held since before the screen repeated since this was last asked: no key, but someone is there.
    pub(crate) fn held(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    /// The profile of the pad that came last.
    pub(crate) fn pad(&self) -> Option<&pad::Profile> {
        self.devs.iter().rev().find_map(|d| d.pad.as_ref())
    }

    /// Opens event devices it does not have yet; true when a pad was one of them. A keyboard or touchpad that
    /// comes late (a Mac's, after its firmware) does not stop the countdown.
    pub(crate) fn scan(&mut self) -> bool {
        let (mut pads, carried) = (false, std::mem::take(&mut self.carried));
        for e in fs::read_dir("/dev/input").into_iter().flatten().flatten() {
            let p = e.path();
            if !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event"))
                || self.devs.iter().any(|d| d.path == p)
            {
                continue;
            }
            if let Ok(f) = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&p) {
                evdev::grab(&f);
                let down = evdev::down(&f);
                let pad = pad::find(&self.profiles, &f).map(|i| self.profiles[i].having(&evdev::bits(&f, EV_KEY)));
                let kind = pointer::kind(&f);
                let stick = pad.as_ref().and_then(|_| pad::Stick::of(&f));
                pads |= pad.is_some();
                let (held, repeat) = match carried.iter().find(|c| c.path == p) {
                    Some(c) => {
                        let buttons = pad.as_ref().map(|p| buttons_down(&f, &down, p, stick.as_ref()));
                        (Held(c.held.clone()).still(&down), c.repeat.still(&buttons.unwrap_or_default()))
                    }
                    None => (Held::of(down), Default::default()),
                };
                self.devs.push(Dev { path: p, kind, file: f, held, track: Default::default(), pad, stick, repeat });
            }
        }
        pads
    }

    /// Keys typed on the serial console.
    pub(crate) fn term(&mut self) -> Vec<line::Key> {
        self.term.as_mut().map(Term::read).unwrap_or_default()
    }

    /// Type, code, value, a pad's keys as its profile has them and held ones repeated; and what they did to the cursor.
    pub(crate) fn events(&mut self, wait: Duration, cur: &mut Cursor) -> (Vec<(u16, u16, i32)>, Vec<Act>) {
        let mut fds: Vec<_> = self
            .devs
            .iter()
            .map(|d| &d.file)
            .chain(self.term.as_ref().map(|t| &t.file))
            .map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 })
            .collect();
        let now = Instant::now();
        let wait = self.devs.iter().filter_map(|d| d.repeat.wait(now)).fold(wait, Duration::min);
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, wait.as_millis() as _) };
        let now = Instant::now();
        let (mut out, mut acts, stale) = (vec![], vec![], &mut self.stale);
        self.devs.retain_mut(|d| {
            let mut b = [0u8; evdev::EVENT_SIZE * 64];
            // All it has: a touchpad sends more in a frame of the menu than one read takes.
            loop {
                let n = match d.file.read(&mut b) {
                    Ok(n) => n,
                    Err(e) => {
                        return matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted);
                    }
                };
                for ev in evdev::events(&b[..n]) {
                    if d.held.stale(ev) {
                        *stale = true;
                        continue;
                    }
                    // The kernel dropped some: a touch goes on from where it is now.
                    if ev.0 == EV_SYN && ev.1 == SYN_DROPPED {
                        d.track = Default::default();
                    }
                    if let (Some(f), (EV_KEY, KEY_POWER, 1)) = (POWER.get(), ev) {
                        f();
                    }
                    acts.extend(cur.event(d.kind, &mut d.track, ev));
                    let ev = match (&d.pad, ev) {
                        (Some(p), (EV_KEY, code, v)) => p.key(code).map(|c| (EV_KEY, c, v)),
                        (Some(_), (EV_ABS, code @ (ABS_X | ABS_Y), v)) => {
                            d.stick.as_mut().and_then(|s| s.event(code, v))
                        }
                        (None, (kind, code, _)) if pad::stray(kind, code) => None,
                        _ => Some(ev),
                    };
                    if let Some(ev) = ev.filter(|_| d.pad.is_some()) {
                        d.repeat.saw(ev, now);
                    }
                    out.extend(ev);
                }
                if n < b.len() {
                    return true;
                }
            }
        });
        out.extend(self.devs.iter_mut().filter_map(|d| d.repeat.due(now)));
        (out, acts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Enter and Shift are down as a screen opens: Enter is no key until it is let go or pressed again, Shift is.
    #[test]
    fn a_key_held_before_the_screen() {
        let bit = |b: &mut Vec<u8>, c: u16| b[usize::from(c) / 8] |= 1 << (c % 8);
        let mut down = vec![0u8; KEY_MAX / 8 + 1];
        [KEY_ENTER, KEY_LEFTSHIFT].into_iter().for_each(|c| bit(&mut down, c));
        let stale = |h: &mut Held, code, values: &[i32]| -> Vec<bool> {
            values.iter().map(|&v| h.stale((EV_KEY, code, v))).collect()
        };
        let mut h = Held::of(down.clone());
        assert_eq!(stale(&mut h, KEY_ENTER, &[2, 2, 0, 1, 2, 0]), [true, true, false, false, false, false]);
        assert_eq!(stale(&mut h, KEY_LEFTSHIFT, &[2, 0]), [false, false]);
        assert_eq!(stale(&mut h, KEY_DOWN, &[1, 2, 0]), [false, false, false]);
        // Pressed again, its release not seen.
        let mut h = Held::of(down.clone());
        assert_eq!(stale(&mut h, KEY_ENTER, &[2, 1, 2]), [true, false, false]);
        assert!(!h.stale((EV_ABS, KEY_ENTER, 2)));
        // A menu that goes on from another: held there and still down is held here, pressed there is not.
        let was = Held::of(down);
        let mut now = vec![0u8; KEY_MAX / 8 + 1];
        bit(&mut now, KEY_DOWN);
        let mut h = was.still(&now);
        assert_eq!((h.stale((EV_KEY, KEY_DOWN, 2)), h.stale((EV_KEY, KEY_ENTER, 2))), (false, false));
        bit(&mut now, KEY_ENTER);
        assert!(was.still(&now).stale((EV_KEY, KEY_ENTER, 2)));
    }

    #[test]
    fn held_keys_type() {
        // l, Shift and l, Shift alone; 2, Esc, a pad's button.
        assert_eq!(
            (typed_held(&[38]), typed_held(&[KEY_RIGHTSHIFT, 38]), typed_held(&[KEY_LEFTSHIFT])),
            (Some('l'), Some('L'), None)
        );
        assert_eq!((key(1, 46, 1, true), key(1, 108, 1, true)), (Some(Key::Other), Some(Key::Down)));
        assert_eq!((typed_held(&[KEY_LEFTCTRL, 32]), typed_held(&[32, KEY_RIGHTALT])), (None, None));
        assert_eq!((typed_held(&[3]), typed_held(&[1]), typed_held(&[0x130])), (Some('2'), None, None));
    }
}
