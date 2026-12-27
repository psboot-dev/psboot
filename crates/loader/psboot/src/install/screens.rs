//! The screens the flow asks, and psboot's own ones.
use super::child::{Log, Watch};
use crate::{log, title, ui};
use std::time::Duration;

/// A line of a list on a screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Line {
    pub title: String,
    /// What more there is to say of it, shown for the one picked.
    pub sub: String,
    /// Short, at the end of its row: a size.
    pub value: String,
    pub icon: &'static str,
    /// Grey: not to be had here, `sub` says why.
    pub off: bool,
}

pub(super) fn line(title: impl Into<String>, sub: impl Into<String>, icon: &'static str) -> Line {
    Line { title: title.into(), sub: sub.into(), icon, ..Line::default() }
}

impl Line {
    pub fn value(self, value: impl Into<String>) -> Line {
        Line { value: value.into(), ..self }
    }
}

/// The screens the chooser shows.
pub(crate) trait Screens {
    /// The line picked, None for Esc; `about` in full under the head.
    fn choose_about(&mut self, head: &str, about: &str, items: &[Line], default: usize) -> Option<usize>;

    fn choose(&mut self, head: &str, items: &[Line], default: usize) -> Option<usize> {
        self.choose_about(head, "", items, default)
    }

    /// Whether `yes` is picked, which does what `about` says, over Back.
    fn agree(&mut self, head: &str, about: &str, yes: Line) -> bool {
        self.choose_about(head, about, &[line("Back", "", "back"), yes], 0) == Some(1)
    }

    /// What is typed, `text` at first; None for Esc.
    fn ask(&mut self, label: &str, note: &str, text: &str) -> Option<String>;
    fn tell(&mut self, label: &str, note: &str);
    fn show(&mut self, head: &str, text: &str);
    /// Shown until the next screen.
    fn busy(&mut self, text: &str);
    /// Takes psboot's screen away and lets go of the input, for a program that has its own.
    fn leave(&mut self);
    /// What it does and how far ([`Log::now`]) until it ends, `cancel` in its place whatever the log; grey where it
    /// cannot be stopped, or is being stopped.
    fn watch(&mut self, head: &str, cancel: &Line, log: &Log) -> Watch;
    /// Whether to stop the install or the store.
    fn confirm(&mut self, label: &str, note: &str) -> bool;
}

/// psboot's menu, and what it shows while the next screen is not up yet.
pub(crate) struct Ui(pub Option<ui::Busy>);

fn ui_items(items: &[Line]) -> Vec<ui::Item> {
    let item = |l: &Line| ui::Item {
        title: l.title.clone(),
        root: l.sub.clone(),
        value: l.value.clone(),
        look: ui::Look::system(l.icon, &l.title, ui::accent::DEVICE),
        off: l.off,
        ..Default::default()
    };
    items.iter().map(item).collect()
}

impl Screens for Ui {
    fn choose_about(&mut self, head: &str, about: &str, items: &[Line], default: usize) -> Option<usize> {
        self.0 = None;
        log!("{head}");
        let shown = ui_items(items);
        match ui::choose(ui::Menu { title: head, about, entries: &shown, default, back: true, ..Default::default() }) {
            ui::Choice::Boot(n) => Some(n),
            _ => None,
        }
    }

    fn ask(&mut self, label: &str, note: &str, text: &str) -> Option<String> {
        self.0 = None;
        ui::edit(title(), label, note, text)
    }

    fn tell(&mut self, label: &str, note: &str) {
        self.0 = None;
        log!("{label}: {note}");
        ui::tell(title(), label, note);
    }

    fn show(&mut self, head: &str, text: &str) {
        self.0 = None;
        ui::show(title(), head, text);
    }

    fn busy(&mut self, text: &str) {
        match &mut self.0 {
            Some(b) => b.say(title(), text, ""),
            None => self.0 = Some(ui::busy(title(), text, "")),
        }
    }

    fn leave(&mut self) {
        self.0 = None;
        ui::leave();
    }

    /// The step and its bar under the head, Cancel and Log below them in their places, until the child ends.
    fn watch(&mut self, head: &str, cancel: &Line, log: &Log) -> Watch {
        self.0 = None;
        let entries = ui_items(&[cancel.clone(), line("Log", "What it said so far", "file")]);
        let bar = || {
            let now = log.now();
            Some(ui::Bar { step: now.step, part: now.percent.map(|p| p / 100.0), detail: now.detail })
        };
        let ended = || log.ended();
        loop {
            if log.ended() {
                return Watch::Ended;
            }
            let menu = ui::Menu {
                title: head,
                entries: &entries,
                back: !cancel.off,
                bar: &bar,
                news: &ended,
                ..Default::default()
            };
            match ui::choose(menu) {
                ui::Choice::News(..) => return Watch::Ended,
                ui::Choice::Boot(1) => return Watch::Log,
                ui::Choice::Boot(_) | ui::Choice::Back if !cancel.off => return Watch::Cancel,
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }

    fn confirm(&mut self, label: &str, note: &str) -> bool {
        self.0 = None;
        ui::confirm_to(title(), label, note, "stop", false)
    }
}
