//! The firmware's keyboard, as a terminal's keys, and its mice, touchpads and touch screens.
use super::{handles, protocol, services, table};
use crate::Instant;
use crate::bind::Hot;
use crate::evdev::*;
use crate::input::{Strokes, term_hot};
use crate::line::{self, Key};
use crate::pad;
use crate::pointer::{Act, Axis, Cursor, Kind, Track};
use std::ptr::null_mut;
use std::sync::Mutex;
use std::time::Duration;
use uefi_raw::protocol::console::{
    AbsolutePointerProtocol, AbsolutePointerState, InputKey, SimplePointerProtocol, SimplePointerState,
};
use uefi_raw::table::boot::{EventType, TimerDelay, Tpl};
use uefi_raw::{Event as Signal, Handle, Status};

/// The key that brought the menu, by its scan code and character, and when it last came: held, it repeats.
static BEFORE: Mutex<Option<([u16; 2], Instant)>> = Mutex::new(None);

/// The strokes since, and when the last came.
static STROKES: Mutex<(Strokes, Option<Instant>)> = Mutex::new((Strokes::NONE, None));

/// The longest a keyboard takes to repeat a key.
const REPEAT: Duration = Duration::from_millis(700);

/// The key `scan`, `c` was typed before the menu, which it brings: none of its keys while it repeats. What it asks for.
pub fn typed_before(scan: u16, c: u16) -> Option<Hot> {
    *BEFORE.lock().unwrap() = Some(([scan, c], Instant::now()));
    let mut k = InputKey::default();
    (k.scan_code, k.unicode_char) = (scan, c);
    key(k).and_then(term_hot)
}

/// Whether `k` is that key again.
fn repeats(k: &InputKey) -> bool {
    let mut before = BEFORE.lock().unwrap();
    let same = before.is_some_and(|(was, at)| was == [k.scan_code, k.unicode_char] && at.elapsed() < REPEAT);
    *before = before.filter(|_| same).map(|(was, _)| (was, Instant::now()));
    same
}

/// Does `f` while no pointer goes away: the firmware looks for that, and frees its protocol, from a timer.
fn staying<T>(f: impl FnOnce() -> T) -> T {
    let was = unsafe { (services().raise_tpl)(Tpl::CALLBACK) };
    let done = f();
    unsafe { (services().restore_tpl)(was) };
    done
}

/// There is no serial console of the menu's own: the firmware's keyboard is its serial console's too.
pub(crate) enum Term {}

impl Term {
    pub(crate) fn open() -> Option<Term> {
        None
    }
}

enum Protocol {
    Mouse(*mut SimplePointerProtocol),
    Tablet(*mut AbsolutePointerProtocol),
}

struct Pointer {
    handle: Handle,
    protocol: Protocol,
    kind: Kind,
    track: Track,
    /// Its button is down.
    down: bool,
    /// What is left of a mouse's moves that were less than a step ([`steps`]).
    rest: [i64; 2],
}

pub(crate) struct Inputs {
    pointers: Vec<Pointer>,
    /// When pointers were looked for last.
    looked: Option<Instant>,
    /// And whether each repeats.
    keys: Vec<(Key, bool)>,
    /// The key that brought the menu came again.
    held: bool,
    timer: Signal,
}

/// A mouse's counts per mm that [`Cursor`] takes for steps of one, as most mice have.
const PER_MM: i64 = 8;

/// The steps in a move of `v` counts, `res` to a mm (0: not said), and what is `left` of it.
fn steps(v: i32, res: u64, left: &mut i64) -> i32 {
    let res = i64::try_from(res).unwrap_or(0).clamp(0, 1 << 24);
    if res <= PER_MM {
        return v;
    }
    let all = i64::from(v) * PER_MM + *left;
    *left = all % res;
    (all / res) as i32
}

/// The key of a stroke at the firmware's console.
fn key(k: InputKey) -> Option<Key> {
    Some(match k.scan_code {
        0 => return typed(k.unicode_char),
        0x01 => Key::Up,
        0x02 => Key::Down,
        0x03 => Key::Right,
        0x04 => Key::Left,
        0x05 => Key::Home,
        0x06 => Key::End,
        0x08 => Key::Delete,
        0x09 => Key::PageUp,
        0x0a => Key::PageDown,
        // F1.
        0x0b => Key::Char('h'),
        // F2, F10.
        0x0c => Key::Shell,
        0x14 => Key::Boot,
        0x17 => Key::Esc,
        _ => return None,
    })
}

/// A character's, Ctrl and a letter being 1 to 26.
fn typed(c: u16) -> Option<Key> {
    let c = char::from_u32(c.into()).filter(|&c| c != '\0' && c != '\u{ff}')?;
    match c {
        '\u{1b}' => Some(Key::Esc),
        c => line::Decoder::default().feed(c.encode_utf8(&mut [0; 4]).as_bytes()).into_iter().next(),
    }
}

impl Inputs {
    pub(crate) fn new(term: Option<Term>) -> Inputs {
        let mut inputs = Inputs::resumed(term);
        // Typed before the screen that asks: none of its answers.
        inputs.strokes();
        inputs.keys.clear();
        inputs
    }

    pub(crate) fn every() -> Inputs {
        Inputs::new(None)
    }

    pub(crate) fn resumed(_: Option<Term>) -> Inputs {
        let mut timer = null_mut();
        let _ = unsafe { (services().create_event)(EventType::TIMER, Tpl::APPLICATION, None, null_mut(), &mut timer) };
        Inputs { pointers: vec![], looked: None, keys: vec![], held: false, timer }
    }

    pub(crate) fn carry(&self) {}

    /// Whether the key held since before the menu did ([`typed_before`]).
    pub(crate) fn held(&mut self) -> bool {
        std::mem::take(&mut self.held)
    }

    pub(crate) fn pad(&self) -> Option<&pad::Profile> {
        None
    }

    /// Looks for pointers it does not have yet, once a second; false: no pad is among them.
    pub(crate) fn scan(&mut self) -> bool {
        if self.looked.is_some_and(|l| l.elapsed() < Duration::from_secs(1)) {
            return false;
        }
        self.looked = Some(Instant::now());
        for (handle, protocol, kind) in staying(there) {
            if !self.pointers.iter().any(|p| p.is(handle, &protocol)) {
                self.pointers.push(Pointer {
                    handle,
                    protocol,
                    kind,
                    track: Track::default(),
                    down: false,
                    rest: [0; 2],
                });
            }
        }
        false
    }

    /// The keys typed since the last call, and whether each is a held one's again.
    pub(crate) fn term(&mut self) -> Vec<(Key, bool)> {
        std::mem::take(&mut self.keys)
    }

    fn strokes(&mut self) {
        let input = table().stdin;
        let mut k = InputKey::default();
        while !input.is_null() && unsafe { ((*input).read_key_stroke)(input, &mut k) } == Status::SUCCESS {
            if repeats(&k) {
                self.held = true;
                continue;
            }
            let (strokes, last) = &mut *STROKES.lock().unwrap();
            let since = last.replace(Instant::now()).map_or(Duration::MAX, |l| l.elapsed());
            let again = strokes.again([k.scan_code, k.unicode_char], since);
            self.keys.extend(key(k).map(|k| (k, again)));
        }
    }

    /// Waits for input, `wait` at most; the keys come from [`Inputs::term`].
    pub(crate) fn events(&mut self, wait: Duration, cur: &mut Cursor) -> (Vec<Event>, Vec<Act>) {
        let input = table().stdin;
        let mut on: Vec<Signal> = staying(|| {
            self.pointers.retain(Pointer::there);
            self.pointers.iter().map(Pointer::signal).collect()
        });
        if !input.is_null() {
            on.push(unsafe { (*input).wait_for_key });
        }
        on.push(self.timer);
        on.retain(|e| !e.is_null());
        // In the firmware's 100 ns.
        let set = unsafe { (services().set_timer)(self.timer, TimerDelay::RELATIVE, (wait.as_nanos() / 100) as u64) };
        let mut which = 0;
        // Without a timer, or where waiting is refused, the look alone, a little apart.
        if set != Status::SUCCESS
            || unsafe { (services().wait_for_event)(on.len(), on.as_ptr(), &mut which) } != Status::SUCCESS
        {
            let _ = unsafe { (services().stall)(10_000) };
        }
        self.strokes();
        let acts = staying(|| {
            self.pointers.retain(Pointer::there);
            self.pointers.iter_mut().flat_map(|p| p.acts(cur)).collect()
        });
        (vec![], acts)
    }
}

impl Drop for Inputs {
    fn drop(&mut self) {
        if !self.timer.is_null() {
            let _ = unsafe { (services().close_event)(self.timer) };
        }
    }
}

/// The pointers the firmware has.
fn there() -> Vec<(Handle, Protocol, Kind)> {
    let mut all = vec![];
    for handle in handles(&AbsolutePointerProtocol::GUID) {
        let Some(p) = protocol::<AbsolutePointerProtocol>(handle, &AbsolutePointerProtocol::GUID) else { continue };
        let Some(m) = (unsafe { (*p).mode.as_ref() }) else { continue };
        let axis = |min: u64, max: u64| Axis { at: 0, min: at(min), max: at(max), res: 0 };
        let xy = [axis(m.absolute_min_x, m.absolute_max_x), axis(m.absolute_min_y, m.absolute_max_y)];
        if xy.iter().all(|a| a.max > a.min) {
            all.push((handle, Protocol::Tablet(p), Kind::Touch(xy)));
        }
    }
    for handle in handles(&SimplePointerProtocol::GUID) {
        if let Some(p) = protocol::<SimplePointerProtocol>(handle, &SimplePointerProtocol::GUID)
            && !unsafe { (*p).mode }.is_null()
        {
            all.push((handle, Protocol::Mouse(p), Kind::Mouse));
        }
    }
    all
}

/// An absolute pointer's place, in what an event holds.
fn at(v: u64) -> i32 {
    v.min(i32::MAX as u64) as i32
}

impl Pointer {
    fn is(&self, handle: Handle, protocol: &Protocol) -> bool {
        self.handle == handle
            && match (&self.protocol, protocol) {
                (Protocol::Mouse(a), Protocol::Mouse(b)) => a == b,
                (Protocol::Tablet(a), Protocol::Tablet(b)) => a == b,
                _ => false,
            }
    }

    /// Whether the firmware still has it: only then its protocol may be used, [`staying`].
    fn there(&self) -> bool {
        match self.protocol {
            Protocol::Mouse(p) => protocol(self.handle, &SimplePointerProtocol::GUID) == Some(p),
            Protocol::Tablet(p) => protocol(self.handle, &AbsolutePointerProtocol::GUID) == Some(p),
        }
    }

    fn signal(&self) -> Signal {
        match self.protocol {
            Protocol::Mouse(p) => unsafe { (*p).wait_for_input },
            Protocol::Tablet(p) => unsafe { (*p).wait_for_input },
        }
    }

    /// What it did since the last look, as an event device says it.
    fn acts(&mut self, cur: &mut Cursor) -> Vec<Act> {
        let (moves, down) = match self.protocol {
            Protocol::Mouse(p) => {
                let mut s = SimplePointerState::default();
                if unsafe { ((*p).get_state)(p, &mut s) } != Status::SUCCESS {
                    return vec![];
                }
                let m = unsafe { *(*p).mode };
                let x = steps(s.relative_movement_x, m.resolution_x, &mut self.rest[0]);
                let y = steps(s.relative_movement_y, m.resolution_y, &mut self.rest[1]);
                let moves = [(EV_REL, REL_X, x), (EV_REL, REL_Y, y)];
                (moves.into_iter().filter(|m| m.2 != 0).collect::<Vec<_>>(), s.left_button.into())
            }
            Protocol::Tablet(p) => {
                let mut s = AbsolutePointerState::default();
                if unsafe { ((*p).get_state)(p, &mut s) } != Status::SUCCESS {
                    return vec![];
                }
                (vec![(EV_ABS, ABS_X, at(s.current_x)), (EV_ABS, ABS_Y, at(s.current_y))], s.active_buttons & 1 != 0)
            }
        };
        let click = (std::mem::replace(&mut self.down, down) != down).then_some((EV_KEY, BTN_LEFT, i32::from(down)));
        let events = moves.into_iter().chain(click).chain([(EV_SYN, SYN_REPORT, 0)]);
        events.filter_map(|e| cur.event(self.kind, &mut self.track, e)).collect()
    }
}
