//! Game pad profiles: which pads each fits and what their buttons are called (and coded, where a driver differs).
//! A pad no file fits goes by where Linux's gamepad spec puts its buttons, with an Xbox pad's names.
use crate::bind::pressed;
use crate::evdev::{self, *};
use psboot_rt::SHARE;
use std::fs::{self, File};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The buttons by their place on the pad.
pub(crate) const SOUTH: u16 = BTN_SOUTH;
pub(crate) const EAST: u16 = BTN_EAST;
pub(crate) const NORTH: u16 = BTN_NORTH;
pub(crate) const WEST: u16 = BTN_WEST;
pub(crate) const L1: u16 = BTN_TL;
pub(crate) const R1: u16 = BTN_TR;
pub(crate) const L2: u16 = BTN_TL2;
pub(crate) const R2: u16 = BTN_TR2;
pub(crate) const SELECT: u16 = BTN_SELECT;
pub(crate) const START: u16 = BTN_START;

const PLACES: [(&str, u16); 10] = [
    ("south", SOUTH),
    ("east", EAST),
    ("north", NORTH),
    ("west", WEST),
    ("l1", L1),
    ("r1", R1),
    ("l2", L2),
    ("r2", R2),
    ("select", SELECT),
    ("start", START),
];

/// A pad's buttons and stick switches, and its d-pad when that is buttons.
fn of_a_pad(code: u16) -> bool {
    BTN_PAD.contains(&code) || BTN_DPAD.contains(&code)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Profile {
    /// Vendor and product; None is any.
    ids: Vec<(Option<u16>, Option<u16>)>,
    /// The pad's code, the place's, and the button's name.
    buttons: Vec<(u16, u16, String)>,
}

static ADDED: Mutex<Vec<Profile>> = Mutex::new(vec![]);

/// Any pad, last: its buttons by place.
const ANY: &str = "id *\nsouth A\neast B\nnorth Y\nwest X\nl1 LB\nr1 RB\nl2 LT\nr2 RT\nselect Back\nstart Start\n";

fn number(s: &str) -> Option<u16> {
    u16::from_str_radix(s.strip_prefix("0x").unwrap_or(s), 16).ok()
}

/// Lines of `id <vendor>:<product>` (hex; `*` for any product, `id *` for any pad) and
/// `<place> <name> [<code>]`; `#` starts a comment.
pub(crate) fn parse(text: &str) -> Option<Profile> {
    let mut p = Profile::default();
    for l in text.lines() {
        let words: Vec<&str> = l.split('#').next().unwrap_or_default().split_whitespace().collect();
        match words[..] {
            [] => {}
            ["id", "*"] => p.ids.push((None, None)),
            ["id", id] => {
                let (v, d) = id.split_once(':')?;
                p.ids.push((Some(number(v)?), if d == "*" { None } else { Some(number(d)?) }));
            }
            [place, name] | [place, name, _] => {
                let at = PLACES.iter().find(|b| b.0 == place)?.1;
                let code = words.get(2).map_or(Some(at), |c| number(c))?;
                p.buttons.push((code, at, name.to_string()));
            }
            _ => return None,
        }
    }
    (!p.ids.is_empty() && !p.buttons.is_empty()).then_some(p)
}

/// A profile from a machine's plugin, where the files have none that fits a pad as well; false for text
/// that is not one.
pub fn add(text: &str) -> bool {
    let p = parse(text);
    ADDED.lock().unwrap().extend(p.clone());
    p.is_some()
}

/// Whether `text` is a pad profile.
pub fn parses(text: &str) -> bool {
    parse(text).is_some()
}

/// Every profile there is now: the files, by name, the added ones, then the one for any pad.
pub(crate) fn profiles() -> Vec<Profile> {
    let dir = Path::new("/").join(SHARE).join("pads");
    let mut files: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.sort();
    let read = files.iter().filter_map(|f| psboot_rt::read_text(f, 16 << 10).ok()).filter_map(|t| parse(&t));
    read.chain(ADDED.lock().unwrap().iter().cloned()).chain(parse(ANY)).collect()
}

impl Profile {
    /// How closely it names a pad: its product, its vendor, or any.
    fn fits(&self, vendor: u16, product: u16) -> Option<u8> {
        let fit = |&(v, p): &(Option<u16>, Option<u16>)| match (v, p) {
            (Some(v), Some(p)) => (v == vendor && p == product).then_some(2),
            (Some(v), None) => (v == vendor).then_some(1),
            _ => Some(0),
        };
        self.ids.iter().filter_map(fit).max()
    }

    /// What a key of the pad is for the menu: the code of its place; None for one it does not name.
    pub(crate) fn key(&self, code: u16) -> Option<u16> {
        match self.buttons.iter().find(|b| b.0 == code) {
            Some(b) => Some(b.1),
            None => (!of_a_pad(code) || BTN_DPAD.contains(&code)).then_some(code),
        }
    }

    /// What the pad calls the button at a place, the d-pad's `dpad`; nothing for one it does not name.
    pub(crate) fn button(&self, place: u16) -> &str {
        if BTN_DPAD.contains(&place) {
            return "dpad";
        }
        self.buttons.iter().find(|b| b.1 == place).map_or("", |b| b.2.as_str())
    }

    /// The same for a pad with the buttons of `keys` (its EV_KEY bits) alone: a hint names none it has not.
    pub(crate) fn having(&self, keys: &[u8]) -> Profile {
        let buttons = self.buttons.iter().filter(|b| has(keys, b.0)).cloned().collect();
        Profile { ids: self.ids.clone(), buttons }
    }
}

/// The profile, of `all`, for an event device: the closest one that names a button it has.
pub(crate) fn find(all: &[Profile], f: &File) -> Option<usize> {
    let [_, vendor, product, _] = evdev::id(f);
    let keys = evdev::bits(f, EV_KEY);
    let fit = |p: &Profile| p.fits(vendor, product).filter(|_| p.buttons.iter().any(|b| has(&keys, b.0)));
    let best =
        all.iter().enumerate().filter_map(|(i, p)| Some((fit(p)?, i))).max_by_key(|&(fit, i)| (fit, all.len() - i));
    best.map(|(_, i)| i)
}

/// Whether a device with no profile (a joystick, no game pad) sent this: nothing of a pad's goes on then.
pub(crate) fn stray(kind: u16, code: u16) -> bool {
    (kind == EV_KEY && of_a_pad(code)) || (kind == EV_ABS && matches!(code, ABS_HAT0X | ABS_HAT0Y))
}

/// A pad's left stick as its d-pad: tilted over half way is a press, back under a quarter lets go.
pub(crate) struct Stick {
    /// Each axis' middle and half its range.
    axes: [(i64, i64); 2],
    at: [i32; 2],
}

impl Stick {
    pub(crate) fn of(f: &File) -> Option<Stick> {
        let abs = evdev::bits(f, EV_ABS);
        let axis = |code| {
            let [at, min, max, ..] = evdev::abs_info(f, code);
            let (min, max) = (i64::from(min), i64::from(max));
            (has(&abs, code) && max - min >= 2).then_some((((min + max) / 2, (max - min) / 2), at))
        };
        let ((x, at_x), (y, at_y)) = (axis(ABS_X)?, axis(ABS_Y)?);
        Some(Stick::at([x, y], [at_x, at_y]))
    }

    /// One that is at `now` as it is opened: tilted already, it is let go before it presses.
    fn at(axes: [(i64, i64); 2], now: [i32; 2]) -> Stick {
        let mut s = Stick { axes, at: [0; 2] };
        s.event(ABS_X, now[0]);
        s.event(ABS_Y, now[1]);
        s
    }

    /// The d-pad's buttons it holds.
    pub(crate) fn holds(&self) -> impl Iterator<Item = u16> {
        [(ABS_HAT0X, self.at[0]), (ABS_HAT0Y, self.at[1])].into_iter().filter_map(|(c, v)| pressed(EV_ABS, c, v))
    }

    /// The d-pad's event for a move of the stick, when it presses or lets go.
    pub(crate) fn event(&mut self, code: u16, v: i32) -> Option<Event> {
        let i = usize::from(code);
        let ((mid, half), was) = (*self.axes.get(i)?, self.at[i]);
        let off = i64::from(v) - mid;
        let now = match off.abs() * 4 / half {
            0 => 0,
            1 => was,
            _ => off.signum() as i32,
        };
        (now != was).then(|| {
            self.at[i] = now;
            (EV_ABS, ABS_HAT0X + code, now)
        })
    }
}

/// A pad's button held, repeated as the kernel repeats a keyboard's keys: the one pressed last, if it is one that
/// moves or deletes, and when it is next.
#[derive(Clone, Copy, Default)]
pub(crate) struct Repeat(Option<(u16, Instant)>);

impl Repeat {
    const AFTER: Duration = Duration::from_millis(400);
    const EACH: Duration = Duration::from_millis(70);

    pub(crate) fn saw(&mut self, ev: Event, now: Instant) {
        if let Some(c) = pressed(ev.0, ev.1, ev.2) {
            let repeats = BTN_DPAD.contains(&c) || [L1, R1, WEST].contains(&c);
            self.0 = repeats.then_some((c, now + Self::AFTER));
        } else if self.0.is_some_and(|(c, _)| match ev {
            (EV_KEY, code, 0) => code == c,
            (EV_ABS, ABS_HAT0X, 0) => matches!(c, BTN_DPAD_LEFT | BTN_DPAD_RIGHT),
            (EV_ABS, ABS_HAT0Y, 0) => matches!(c, BTN_DPAD_UP | BTN_DPAD_DOWN),
            (EV_SYN, SYN_DROPPED, _) => true,
            _ => false,
        }) {
            self.0 = None;
        }
    }

    /// It, for a menu that goes on from another, while its button is among those `down`.
    pub(crate) fn still(self, down: &[u16]) -> Repeat {
        Repeat(self.0.filter(|(c, _)| down.contains(c)))
    }

    /// How long until it is next.
    pub(crate) fn wait(&self, now: Instant) -> Option<Duration> {
        self.0.map(|(_, at)| at.saturating_duration_since(now))
    }

    /// Its event, as a keyboard's key that repeats, when it is time.
    pub(crate) fn due(&mut self, now: Instant) -> Option<Event> {
        let (code, at) = self.0.as_mut().filter(|r| r.1 <= now)?;
        *at = now + Self::EACH;
        Some((EV_KEY, *code, 2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XBOX: &str = "# Xbox\nid 045e:*\nid *\nsouth A\neast B\nwest X 0x133\nnorth Y 0x134\nl1 LB\nstart Menu\n";

    #[test]
    fn profile() {
        let x = parse(XBOX).unwrap();
        assert_eq!((x.key(0x133), x.key(0x134), x.key(SOUTH)), (Some(WEST), Some(NORTH), Some(SOUTH)));
        // A button it does not name, the d-pad's, a keyboard's key.
        assert_eq!((x.key(R2), x.key(0x220), x.key(28)), (None, Some(0x220), Some(28)));
        assert_eq!((x.button(WEST), x.button(START), x.button(R2), x.button(BTN_DPAD_UP)), ("X", "Menu", "", "dpad"));
        assert_eq!((x.fits(0x045e, 1), x.fits(0x054c, 1)), (Some(1), Some(0)));
        let one = parse("id 054c:0ce6\nsouth cross\n").unwrap();
        assert_eq!((one.fits(0x054c, 0x0ce6), one.fits(0x054c, 0x05c4)), (Some(2), None));
        for bad in [
            "south A\n",
            "id 045e:*\n",
            "id 045e\nsouth A\n",
            "id *\nup A\n",
            "id *\nsouth A 0xzz\n",
            "id *\na b c d\n",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert!(stray(1, SOUTH) && stray(3, 0x11) && !stray(1, 28) && !stray(3, 0));
        // A pad no file fits.
        let any = parse(ANY).unwrap();
        assert_eq!(
            (any.fits(0x2dc8, 1), any.key(R2), any.button(SELECT), any.button(R2)),
            (Some(0), Some(R2), "Back", "RT")
        );
        // One with its triggers as axes alone: no button of theirs for a hint to name.
        let mut keys = vec![0u8; KEY_MAX / 8 + 1];
        [SOUTH, EAST, START].into_iter().for_each(|c| keys[usize::from(c) / 8] |= 1 << (c % 8));
        let few = any.having(&keys);
        assert_eq!((few.button(R2), few.button(START), few.key(R2), few.key(SOUTH)), ("", "Start", None, Some(SOUTH)));
        assert_eq!(crate::bind::name(Some(&few), &[R2, START]), "Start");
    }

    #[test]
    fn repeats_until_let_go() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut r = Repeat::default();
        r.saw((EV_ABS, ABS_HAT0X, -1), t);
        assert_eq!((r.wait(ms(100)), r.due(ms(399))), (Some(Duration::from_millis(300)), None));
        assert_eq!(r.due(ms(400)), Some((EV_KEY, BTN_DPAD_LEFT, 2)));
        // Once a turn, however late; a sensor and the other axis let go change nothing.
        r.saw((EV_ABS, ABS_HAT0Y, 0), ms(401));
        r.saw((EV_ABS, 5, 0), ms(401));
        assert_eq!((r.due(ms(469)), r.due(ms(900)).is_some(), r.due(ms(901))), (None, true, None));
        // The other way without a middle, then let go.
        r.saw((EV_ABS, ABS_HAT0X, 1), ms(1000));
        assert_eq!((r.due(ms(1399)), r.due(ms(1400))), (None, Some((EV_KEY, BTN_DPAD_RIGHT, 2))));
        r.saw((EV_ABS, ABS_HAT0X, 0), ms(1401));
        assert_eq!((r.wait(ms(1401)), r.due(ms(9000))), (None, None));
        // Another button in its place: one that repeats, one that does not.
        r.saw((EV_KEY, L1, 1), t);
        r.saw((EV_KEY, WEST, 1), t);
        r.saw((EV_KEY, L1, 0), t);
        assert_eq!(r.due(ms(400)), Some((EV_KEY, WEST, 2)));
        // A menu that goes on from this one: while the button is down.
        assert_eq!(r.still(&[SOUTH, WEST]).due(ms(9000)), Some((EV_KEY, WEST, 2)));
        assert_eq!(r.still(&[SOUTH]).due(ms(9000)), None);
        r.saw((EV_KEY, SOUTH, 1), ms(500));
        assert_eq!(r.due(ms(9000)), None);
    }

    #[test]
    fn stick() {
        // A DualShock's 0 to 255 one way, an Xbox pad's -32768 to 32767 the other.
        let mut s = Stick { axes: [(127, 127), (-1, 32767)], at: [0; 2] };
        let moves = [(0, 140), (0, 200), (0, 230), (0, 170), (0, 150), (0, 0), (1, -20000), (1, -10000), (1, 0)];
        let evs: Vec<_> = moves.iter().filter_map(|&(c, v)| s.event(c, v)).collect();
        assert_eq!(evs, [(3, 0x10, 1), (3, 0x10, 0), (3, 0x10, -1), (3, 0x11, -1), (3, 0x11, 0)]);
        assert_eq!(s.event(2, 0), None);
        // Tilted down as it is opened: no press until it was let go.
        let mut s = Stick::at([(127, 127); 2], [128, 253]);
        assert_eq!(s.holds().collect::<Vec<_>>(), [BTN_DPAD_DOWN]);
        let evs: Vec<_> = [240, 200, 150, 128, 250].iter().filter_map(|&v| s.event(1, v)).collect();
        assert_eq!(evs, [(3, 0x11, 0), (3, 0x11, 1)]);
    }
}
