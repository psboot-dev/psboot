//! Messages and questions on the screen.
use crate::bind::{self, Read};
use crate::evdev::*;
use crate::input::Key;
use crate::line;
use crate::out::{OnScreen, Out, read_safe, safe};
use crate::pointer::{Act, Cursor};
use crate::{Inputs, Term, connected, console_tty, serial};
use psboot_rt::log;
use std::time::Duration;

/// A message on the screen, or the console, while something takes a while; gone when dropped.
pub struct Busy {
    out: Option<OnScreen>,
    /// The text the log has last.
    logged: String,
}

pub fn busy(title: &str, text: &str, note: &str) -> Busy {
    let mut b = Busy { out: OnScreen::open(), logged: String::new() };
    b.say(title, text, note);
    b
}

impl Busy {
    /// Another message, on the same screen: no console in between. The log has a text once, whatever its notes.
    pub fn say(&mut self, title: &str, text: &str, note: &str) {
        if self.logged != text {
            log!("{text}");
            self.logged = text.to_string();
        }
        match &mut self.out {
            Some(out) => {
                let cur = Cursor::new(0, 0);
                if !out.ask(text, note, false, &[], None, &[], &cur) {
                    out.prompt(title, text, None, note, None, &cur, &[]);
                }
            }
            // The log says it there unless psboot is quiet.
            None if serial() && psboot_rt::hushed() => {
                for l in [text, note].iter().filter(|l| !l.is_empty()) {
                    println!("  {}", safe(l));
                }
            }
            None => {}
        }
    }
}

/// How long a dialog waits for a key before it looks for new devices again.
const WAIT: Duration = Duration::from_millis(100);

/// What came in during one turn of a dialog's loop.
struct Turn {
    events: Vec<(u16, u16, i32)>,
    /// Without what a held key repeats.
    term: Vec<line::Key>,
    /// The hint clicked, by its place.
    clicked: Option<usize>,
}

/// One turn of a dialog's loop: the devices looked for again, a pad's change told to `out`, `draw` called with the
/// cursor and whether the pad changed, then what the keys, the pointer and the serial console did within [`WAIT`].
fn turn(inputs: &mut Inputs, out: &mut Out, cur: &mut Cursor, draw: impl FnOnce(&mut Out, &Cursor, bool)) -> Turn {
    inputs.scan();
    let changed = out.pad(inputs.pad());
    draw(out, cur, changed);
    let (events, acts) = inputs.events(WAIT, cur);
    let clicked = clicked(out, cur, &acts);
    let term = inputs.term().into_iter().filter(|k| !k.1).map(|k| k.0).collect();
    Turn { events, term, clicked }
}

/// What the pointer did on a screen with hints: the one clicked, by its place; else the cursor is where it went.
fn clicked(out: &mut Out, cur: &Cursor, acts: &[Act]) -> Option<usize> {
    if acts.is_empty() {
        return None;
    }
    let hit = out.hint(cur).filter(|_| acts.iter().any(|a| matches!(a, Act::Click)));
    if hit.is_none() {
        out.point(cur);
    }
    hit
}

/// Where a message or question goes: the screen, else the console as text.
enum To {
    Screen(OnScreen),
    Console(Out),
}

impl To {
    fn open() -> Option<To> {
        OnScreen::open().map(To::Screen).or_else(|| Some(To::Console(Out::serial(console_tty().ok()?))))
    }

    fn out(&mut self) -> &mut Out {
        match self {
            To::Screen(s) => s,
            To::Console(o) => o,
        }
    }
}

impl Drop for To {
    fn drop(&mut self) {
        if let To::Console(o) = self {
            o.done();
        }
    }
}

/// A message on the screen, or the serial console without one, until Enter, Esc, a pad's button or a click on what
/// says so; with neither, only logged.
pub fn tell(title: &str, label: &str, note: &str) {
    log!("{label}");
    let term = serial().then(Term::open).flatten();
    if !connected() && term.is_none() {
        return;
    }
    let Some(mut to) = To::open() else { return };
    let out = to.out();
    let mut inputs = Inputs::new(term);
    let mut cur = out.cursor();
    let ok = |&(kind, code, v): &(u16, u16, i32)| kind == EV_KEY && v == 1 && bind::TELL.event(kind, code, v).is_some();
    let (mut shown, mut card) = (false, false);
    loop {
        let t = turn(&mut inputs, out, &mut cur, |out, cur, changed| {
            if changed || !shown || (card && out.hover_moved(cur)) {
                let keys = bind::TELL.hints(0);
                card = out.ask(label, note, false, &keys, Some(0), &keys, cur);
                if !card {
                    out.prompt(title, label, None, note, None, cur, &keys);
                }
                shown = true;
            }
        });
        let typed = t.term.into_iter().any(|k| bind::TELL.term(k).is_some());
        if t.events.iter().any(ok) || typed || t.clicked.is_some() {
            break;
        }
    }
}

/// A question before something boots that is not to be trusted ([`confirm_to`]).
pub fn confirm(title: &str, label: &str, note: &str) -> bool {
    confirm_to(title, label, note, "boot", true)
}

/// A question's answer as picked so far: yes, or Back.
struct Answer {
    yes: bool,
}

impl Answer {
    /// A question that warns starts on Back: Enter pressed unread agrees to nothing.
    fn first(warn: bool) -> Answer {
        Answer { yes: !warn }
    }

    /// What `k` answers; none: it picked one, or did nothing.
    fn key(&mut self, k: Key) -> Option<bool> {
        match k {
            Key::Boot => return Some(self.yes),
            Key::Back => return Some(false),
            Key::Left => self.yes = false,
            Key::Right => self.yes = true,
            _ => {}
        }
        None
    }
}

/// A question on the screen, or the console without one, with Back and `verb` ("stop", "enroll") as its answers:
/// true for `verb`, false for Back and Esc. `warn` draws the card as a warning and starts on Back.
pub fn confirm_to(title: &str, label: &str, note: &str, verb: &str, warn: bool) -> bool {
    log!("{label}");
    let Some(mut to) = To::open() else { return false };
    let out = to.out();
    let mut inputs = Inputs::every();
    let mut cur = out.cursor();
    let mut at = Answer::first(warn);
    // The answer picked in the picture.
    let (mut shown, mut card) = (None, false);
    loop {
        let t = turn(&mut inputs, out, &mut cur, |out, cur, changed| {
            if changed || shown != Some(at.yes) || (card && out.hover_moved(cur)) {
                let (answers, hints) = (bind::answers(verb, at.yes), bind::CONFIRM.hints(0));
                card = out.ask(label, note, warn, &answers, Some(usize::from(!at.yes)), &hints, cur);
                if !card {
                    let note = format!("{note}\n\n{}", said(verb, at.yes));
                    out.prompt(title, label, None, note.trim_start(), None, cur, &hints);
                }
                shown = Some(at.yes);
            }
        });
        // A click on an answer gives it.
        let hint = match t.clicked {
            Some(i) if card && i < 2 => break i == 0,
            // A click on "choose" picks the other one.
            Some(i) => match bind::CONFIRM.hint(0, if card { i - 2 } else { i }) {
                Some(Key::Left) if !at.yes => Some(Key::Right),
                k => k,
            },
            None => None,
        };
        // A key held since the menu repeats: only one pressed now counts.
        let pressed = t.events.into_iter().filter(|e| e.0 != EV_KEY || e.2 == 1);
        let pressed = pressed.filter_map(|(t, c, v)| bind::CONFIRM.event(t, c, v));
        let mut keys = pressed.chain(hint).chain(t.term.into_iter().filter_map(|k| bind::CONFIRM.term(k)));
        if let Some(yes) = keys.find_map(|k| at.key(k)) {
            break yes;
        }
    }
}

/// The answers where there is no card for them, the picked one in brackets.
fn said(verb: &str, yes: bool) -> String {
    if yes { format!("back   [{verb}]") } else { format!("[back]   {verb}") }
}

/// Text to read on the screen, from its end, scrolled with the arrows or d-pad and a page at a time, until
/// Enter, Esc, a pad's button or a click on what says so; on the console printed, the serial one's menu waiting for a
/// key before it draws over it.
pub fn show(title: &str, head: &str, text: &str) {
    page(title, head, text, false)
}

/// [`show`] from the text's start.
pub fn read(title: &str, head: &str, text: &str) {
    page(title, head, text, true)
}

fn page(title: &str, head: &str, text: &str, top: bool) {
    let Some(mut out) = OnScreen::open() else {
        println!("\n  {}\n\n{}", safe(head), read_safe(text));
        if let Some(term) = serial().then(Term::open).flatten() {
            println!("\n  Any key: back");
            let mut inputs = Inputs::new(Some(term));
            while inputs.term().is_empty() {
                inputs.events(Duration::from_millis(200), &mut Cursor::new(0, 0));
            }
        }
        return;
    };
    let mut inputs = Inputs::every();
    let mut cur = out.cursor();
    let (mut first, mut dirty, mut per) = (if top { 0 } else { usize::MAX }, true, 1);
    'read: loop {
        if dirty {
            (first, per) = out.page(title, head, text, first, &cur);
            dirty = false;
        }
        inputs.scan();
        dirty |= out.pad(inputs.pad());
        let (events, acts) = inputs.events(WAIT, &mut cur);
        let done = clicked(&mut out, &cur, &acts).and_then(|i| bind::READ.hint(0, i)).filter(|a| *a == Read::Done);
        let typed = inputs.term().into_iter().filter_map(|k| bind::READ.term(k.0));
        let keys = events.into_iter().filter_map(|(kind, code, v)| bind::READ.event(kind, code, v));
        for act in keys.chain(typed).chain(done) {
            let Some(to) = scrolled(first, per, act) else { break 'read };
            dirty |= to != first;
            first = to;
        }
    }
}

/// The first line to show after `act` from `first`, `per` lines a page; the next picture brings one past the end
/// back to the last page. None for [`Read::Done`].
fn scrolled(first: usize, per: usize, act: Read) -> Option<usize> {
    Some(match act {
        Read::Done => return None,
        Read::PageUp => first.saturating_sub(per),
        Read::PageDown => first.saturating_add(per),
        Read::Up => first.saturating_sub(1),
        Read::Down => first.saturating_add(1),
        Read::First => 0,
        Read::Last => usize::MAX,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enter on a warning is Back, however often; what it warns of is picked first. Another question starts on yes.
    #[test]
    fn what_warns_starts_on_back() {
        let answer = |warn, keys: &[Key]| {
            let mut a = Answer::first(warn);
            keys.iter().find_map(|&k| a.key(k))
        };
        assert_eq!(answer(true, &[Key::Boot]), Some(false));
        assert_eq!(answer(true, &[Key::Right]), None);
        assert_eq!(answer(true, &[Key::Right, Key::Boot]), Some(true));
        assert_eq!(answer(true, &[Key::Right, Key::Left, Key::Boot]), Some(false));
        assert_eq!(answer(false, &[Key::Boot]), Some(true));
        assert_eq!(answer(false, &[Key::Back]), Some(false));
    }

    /// End, then Down or a page more in the same batch of keys, stays at the end.
    #[test]
    fn scrolled_past_the_end() {
        let end = scrolled(0, 20, Read::Last).unwrap();
        assert_eq!([Read::Down, Read::PageDown].map(|a| scrolled(end, 20, a)), [Some(usize::MAX); 2]);
        assert_eq!(scrolled(5, 20, Read::PageUp), Some(0));
        assert_eq!(scrolled(5, 20, Read::Done), None);
    }
}
