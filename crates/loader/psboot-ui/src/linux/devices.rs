//! The menu's input: event devices and the serial console's keys.
use super::{CONSOLE, POWER, device, serial};
use crate::evdev::{self, *};
use crate::pointer::{self, Act, Cursor};
use crate::{bind, keymap, line, pad};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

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
    let mut b = [0u8; device::EVENT_SIZE * 32];
    let mut pressed = |mut f: &File| {
        let mut codes = vec![];
        while let Ok(n @ 1..) = f.read(&mut b) {
            let keys = device::events(&b[..n]).filter(|&(t, c, v)| t == EV_KEY && v != 0 && holds(c));
            codes.extend(keys.map(|e| e.1));
        }
        of(codes)
    };
    let down = |f: &File| {
        let keys = device::down(f);
        of((0..=KEY_MAX as u16).filter(|&c| holds(c) && evdev::has(&keys, c)).collect())
    };
    // What came first: asking which keys are down takes the keys out of the device's queue.
    if let Some(h) = devs.iter().find_map(|f| pressed(f).or_else(|| down(f))) {
        return Some(h);
    }
    let mut fds: Vec<_> = devs
        .iter()
        .chain(term.as_ref().map(|t| &t.file))
        .map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 })
        .collect();
    let rest = Duration::from_millis(100).saturating_sub(from.at.elapsed());
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, rest.as_millis() as _) };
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
        let keys = device::down(f);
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

/// The first menu goes on from psboot-stub's: its first picture may come after the keyboard.
static AHEAD: Mutex<Option<Ahead>> = Mutex::new(None);

struct Ahead {
    stop: Arc<AtomicBool>,
    keys: JoinHandle<Vec<Event>>,
}

/// How long a keyboard's first keys may be of one held since before it was there: the Enter that left the stub's menu.
const FIRST: Duration = Duration::from_millis(300);

/// Keeps what keyboards that come from now on type for the first menu ([`Inputs::resumed`]), if a menu is the first
/// screen: only the keys that move in it, as nobody has seen yet what Enter would pick.
pub fn ahead() {
    let stop = Arc::new(AtomicBool::new(false));
    let over = stop.clone();
    let keys = thread::spawn(move || {
        let mut devs: Vec<(PathBuf, File, Instant)> = vec![];
        let mut keys = vec![];
        loop {
            let last = over.load(Ordering::Relaxed);
            for p in nodes().filter(|p| !devs.iter().any(|d| d.0 == *p)).collect::<Vec<_>>() {
                if let Some(f) = open(&p) {
                    devs.push((p, f, Instant::now()));
                }
            }
            for (_, f, since) in &mut devs {
                let new = since.elapsed() < FIRST;
                let mut b = [0u8; device::EVENT_SIZE * 64];
                while let Ok(n @ 1..) = f.read(&mut b) {
                    keys.extend(device::events(&b[..n]).filter(|e| !new && moves(e)));
                }
            }
            if last {
                return keys;
            }
            thread::park_timeout(Duration::from_millis(20));
        }
    });
    *AHEAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ahead { stop, keys });
}

/// A key pressed that moves in a menu.
fn moves(&(kind, code, value): &Event) -> bool {
    use crate::input::Key::{Down, First, Last, Left, Right, Up};
    let key = crate::input::key(kind, code, value, false);
    value == 1 && matches!(key, Some(Up | Down | Left | Right | First | Last))
}

/// What [`ahead`] kept, which ends.
fn typed_ahead() -> Vec<Event> {
    let Some(a) = AHEAD.lock().unwrap_or_else(|e| e.into_inner()).take() else { return vec![] };
    a.stop.store(true, Ordering::Relaxed);
    a.keys.thread().unpark();
    a.keys.join().unwrap_or_default()
}

fn nodes() -> impl Iterator<Item = PathBuf> {
    let devs = fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|e| e.path());
    devs.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event")))
}

fn open(p: &Path) -> Option<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(p).ok()
}

fn inputs() -> Vec<File> {
    nodes().filter_map(|p| open(&p)).collect()
}

/// The buttons of a pad that are down, by their places: its keys `down`, its d-pad and its stick.
fn buttons_down(f: &File, down: &[u8], p: &pad::Profile, stick: Option<&pad::Stick>) -> Vec<u16> {
    let keys = (0..=KEY_MAX as u16).filter(|&c| evdev::has(down, c)).filter_map(|c| p.key(c));
    let hats = [ABS_HAT0X, ABS_HAT0Y].into_iter().filter_map(|c| bind::pressed(EV_ABS, c, device::abs_info(f, c)[0]));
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
    /// For the first look at its events: [`typed_ahead`]'s.
    ahead: Vec<Event>,
    /// A key held since before the screen repeated ([`Inputs::held`]).
    stale: bool,
}

impl Inputs {
    /// A screen's: a key that is down as it opens is none of its keys until it is let go.
    pub(crate) fn new(term: Option<Term>) -> Inputs {
        Inputs { carried: vec![], ahead: vec![], ..Inputs::resumed(term) }
    }

    /// A screen's, with the serial console's keys too when that is the console: whoever is at it answers what
    /// the screen asks, as in the menu.
    pub(crate) fn every() -> Inputs {
        Inputs::new(serial().then(Term::open).flatten())
    }

    /// The menu's, which may go on from one that ended for news: a key pressed in that one and held on repeats here.
    /// Or from psboot-stub's ([`ahead`]).
    pub(crate) fn resumed(term: Option<Term>) -> Inputs {
        keymap::load();
        let carried = std::mem::take(&mut *CARRIED.lock().unwrap_or_else(|e| e.into_inner()));
        Inputs { devs: vec![], term, profiles: pad::profiles(), carried, ahead: typed_ahead(), stale: false }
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
        for p in nodes() {
            if self.devs.iter().any(|d| d.path == p) {
                continue;
            }
            if let Some(f) = open(&p) {
                device::grab(&f);
                let down = device::down(&f);
                let ([_, vendor, product, _], keys) = (device::id(&f), device::bits(&f, EV_KEY));
                let pad = pad::find(&self.profiles, vendor, product, &keys).map(|i| self.profiles[i].having(&keys));
                let kind = device::kind(&f);
                let stick = pad.as_ref().and_then(|_| device::stick(&f));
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

    /// Keys typed on the serial console, which does not say whether one repeats.
    pub(crate) fn term(&mut self) -> Vec<(line::Key, bool)> {
        self.term.as_mut().map(Term::read).unwrap_or_default().into_iter().map(|k| (k, false)).collect()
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
        let (mut out, mut acts, stale) = (std::mem::take(&mut self.ahead), vec![], &mut self.stale);
        self.devs.retain_mut(|d| {
            let mut b = [0u8; device::EVENT_SIZE * 64];
            // All it has: a touchpad sends more in a frame of the menu than one read takes.
            loop {
                let n = match d.file.read(&mut b) {
                    Ok(n) => n,
                    Err(e) => {
                        return matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted);
                    }
                };
                for ev in device::events(&b[..n]) {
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

/// The character the keys `codes` held type: the first that is no Shift, with Shift if that is held too; none with
/// Ctrl or Alt.
fn typed_held(codes: &[u16]) -> Option<char> {
    if codes.iter().any(|c| matches!(*c, KEY_LEFTCTRL | KEY_RIGHTCTRL | KEY_LEFTALT | KEY_RIGHTALT)) {
        return None;
    }
    let shift = |c: &u16| matches!(*c, KEY_LEFTSHIFT | KEY_RIGHTSHIFT);
    keymap::typed(*codes.iter().find(|c| !shift(c))?, codes.iter().any(shift), false, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Key, key};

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

    /// Before the first menu is seen only what moves in it counts, and none of a key's repeats.
    #[test]
    fn keys_typed_ahead_only_move() {
        let of = |code, v| moves(&(EV_KEY, code, v));
        assert_eq!([KEY_UP, KEY_DOWN].map(|c| of(c, 1)), [true; 2]);
        assert_eq!([of(KEY_DOWN, 2), of(KEY_DOWN, 0), of(KEY_ENTER, 1), of(46, 1)], [false; 4]);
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
