//! The installer's process: its log, its progress and how it ended.
use super::api::Installer;
use super::screens::{Line, Screens, line};
use crate::{log, policy};
use psboot_images::installer::{self, Said};
use std::io::{BufRead, BufReader, Read};
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How many of the log's last lines a failure shows.
const FAILED_LINES: usize = 40;
/// How long the child's output is read on after it ended.
const READERS: Duration = Duration::from_secs(1);
/// Where psboot-install's `auto` keeps its whole log, and so a platform's installer on it.
const INSTALL_LOG: &str = installer::LOG;

/// What the installer says it does ([`installer::Said`]), and how far, of 100 when it knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Now {
    pub step: String,
    pub percent: Option<f32>,
    pub detail: String,
}

/// An install's log as it comes, what it does now, and whether it ended.
#[derive(Default)]
pub(crate) struct Log {
    pub lines: Mutex<Vec<String>>,
    pub now: Mutex<Now>,
    pub ended: Mutex<bool>,
    /// What went wrong without stopping it ([`Said::Warning`]), for the screen once it ended.
    pub warnings: Mutex<Vec<String>>,
    /// It ended because it was asked to, and what it left ([`Said::Stopped`]).
    pub stopped: Mutex<Option<String>>,
}

impl Log {
    /// A line of the child's: what it does now, or one of the log's. Whether it is the log's: progress is not.
    pub fn add(&self, line: &str) -> bool {
        let mut now = self.now.lock().unwrap();
        match installer::said(line) {
            Said::Progress(percent, detail) => {
                (now.percent, now.detail) = (percent, detail.to_string());
                return false;
            }
            Said::Step(step) => *now = Now { step: step.to_string(), ..Now::default() },
            Said::Warning(w) => self.warnings.lock().unwrap().push(w.to_string()),
            Said::Stopped(left) => *self.stopped.lock().unwrap() = Some(left.to_string()),
            Said::Log => {}
        }
        self.lines.lock().unwrap().push(line.to_string());
        true
    }

    pub fn now(&self) -> Now {
        self.now.lock().unwrap().clone()
    }

    pub fn last(&self, n: usize) -> Vec<String> {
        let l = self.lines.lock().unwrap();
        l[l.len().saturating_sub(n)..].to_vec()
    }

    pub fn ended(&self) -> bool {
        *self.ended.lock().unwrap()
    }
}

/// What watching an install ended with.
#[derive(Debug, PartialEq)]
pub(crate) enum Watch {
    Ended,
    /// Esc or Cancel while it runs.
    Cancel,
    /// Its log so far, asked for.
    Log,
}

/// What the installer's child does.
#[derive(Clone, Copy)]
pub(crate) enum Doing {
    Install,
    Store,
    /// The partitioning tool's download.
    Tool,
    /// The partitioning tool, which has a screen of its own ([`on_screen`]).
    Partition,
    Remove,
    Repair,
    /// Looking for an update, and the update.
    Check,
    Update,
}

impl Doing {
    /// What it does before it says ([`Now::step`]).
    pub(super) fn first(self) -> &'static str {
        match self {
            Doing::Install | Doing::Store | Doing::Tool => "Getting ready",
            Doing::Partition => "Partitioning",
            Doing::Remove => "Removing",
            Doing::Repair => "Repairing",
            Doing::Check => "Looking for an update",
            Doing::Update => "Updating",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Doing::Install => "install",
            Doing::Store | Doing::Tool => "download",
            Doing::Partition => "partitioning",
            Doing::Remove => "removal",
            Doing::Repair => "repair",
            Doing::Check => "check",
            Doing::Update => "update",
        }
    }
}

/// Shows how far `child` is under `head` until it ends, Cancel stopping it once agreed to, its log when asked for;
/// whether it succeeded. A failure shows the log's last lines and where the rest is.
pub(crate) fn run_child(s: &mut dyn Screens, i: &dyn Installer, child: Child, head: &str, doing: Doing) -> bool {
    watched(s, i, child, head, doing).is_some()
}

/// [`run_child`], with the child's whole log once it succeeded.
pub(crate) fn watched(
    s: &mut dyn Screens,
    i: &dyn Installer,
    child: Child,
    head: &str,
    doing: Doing,
) -> Option<Vec<String>> {
    let noun = doing.noun();
    let log = Arc::new(Log::default());
    log.now.lock().unwrap().step = doing.first().into();
    let ok = follow(child, log.clone(), noun);
    let note = match doing {
        Doing::Install => Some("It stops after the step it is in."),
        Doing::Store => Some("It stops before it reads on; what it saved so far is not offered."),
        Doing::Remove | Doing::Partition => None,
        Doing::Repair => Some("It writes at once: it is done before it can be stopped."),
        Doing::Check | Doing::Tool => Some("It stops before it reads on."),
        Doing::Update => Some("It stops before it writes; once it writes, it writes every file."),
    };
    let mut stopping = false;
    loop {
        let cancel = match note {
            Some(n) if stopping => Line { off: true, ..line("Stopping", n, "warning") },
            Some(_) => line("Cancel", format!("Stop the {noun}"), "warning"),
            None => Line { off: true, ..line("Cancel", "It cannot be stopped", "warning") },
        };
        match s.watch(head, &cancel, &log) {
            Watch::Ended => break,
            Watch::Cancel if note.is_some_and(|n| s.confirm(&format!("Stop the {noun}?"), n)) => {
                i.cancel();
                stopping = true;
            }
            Watch::Cancel => {}
            Watch::Log => s.show(&format!("{head}: the log so far"), &log.lines.lock().unwrap().join("\n")),
        }
    }
    ended(s, &log, &ok, doing)
}

/// The child's whole log once it succeeded, its warnings told; else that it was stopped, where it says so, or its
/// failure shown.
fn ended(s: &mut dyn Screens, log: &Log, ok: &Mutex<Option<bool>>, doing: Doing) -> Option<Vec<String>> {
    let noun = doing.noun();
    if ok.lock().unwrap().unwrap_or(false) {
        let warnings = log.warnings.lock().unwrap().join("\n");
        if !warnings.is_empty() {
            s.tell(&format!("The {noun} is done, with a warning"), &warnings);
        }
        return Some(log.lines.lock().unwrap().clone());
    }
    if let Some(left) = log.stopped.lock().unwrap().as_deref() {
        let left = match doing {
            Doing::Install => left,
            Doing::Store => "What it saved so far is not offered.",
            Doing::Check | Doing::Update => "psboot's files are as they were.",
            Doing::Tool | Doing::Repair | Doing::Partition | Doing::Remove => "",
        };
        s.tell(&format!("The {noun} was stopped"), format!("{left}\n{}", whole(doing, policy().console)).trim_start());
        return None;
    }
    s.show(&format!("The {noun} failed"), &failed(doing, &log.last(FAILED_LINES), policy().console));
    None
}

/// Waits for `child`, which has a screen of its own, with psboot's released; whether it succeeded. A failure shows
/// the log's last lines.
pub(crate) fn on_screen(s: &mut dyn Screens, child: Child, doing: Doing) -> bool {
    s.leave();
    let log = Arc::new(Log::default());
    let ok = follow(child, log.clone(), doing.noun());
    while !log.ended() {
        std::thread::sleep(Duration::from_millis(100));
    }
    ended(s, &log, &ok, doing).is_some()
}

/// A failure's page: the log's last lines, then where the whole log is, and how to read it with the `console`.
pub(super) fn failed(doing: Doing, last: &[String], console: bool) -> String {
    format!("{}\n\n{}", last.join("\n"), whole(doing, console))
}

/// Where the whole log is, and how to read it with the `console`.
fn whole(doing: Doing, console: bool) -> String {
    let whole = match (doing, console) {
        (Doing::Install, true) => format!("{INSTALL_LOG} (c, then cat {INSTALL_LOG})"),
        (Doing::Install, false) => INSTALL_LOG.to_string(),
        (d, true) => format!("the kernel's, its lines that start \"{}: \" (c, then dmesg)", d.noun()),
        (d, false) => format!("the kernel's, its lines that start \"{}: \"", d.noun()),
    };
    format!("The whole log: {whole}")
}

/// Waits for `child`, which no screen shows, its output in psboot's log.
#[cfg(feature = "net")]
pub(crate) fn logged(child: Child, noun: &str) {
    match child.wait_with_output() {
        Ok(o) => {
            for l in [o.stdout, o.stderr].iter().flat_map(|b| b.split(|&c| c == b'\n')).filter(|l| !l.is_empty()) {
                log!("{noun}: {}", String::from_utf8_lossy(l).trim_end());
            }
        }
        Err(e) => log!("{noun}: {e}"),
    }
}

/// The child's output into `log`, a line at a time, and once it ends whether it succeeded.
fn follow(mut child: Child, log: Arc<Log>, noun: &'static str) -> Arc<Mutex<Option<bool>>> {
    let ok = Arc::new(Mutex::new(None));
    let readers: Vec<Box<dyn Read + Send>> = [
        child.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>),
        child.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    let threads: Vec<_> = readers
        .into_iter()
        .map(|r| {
            let log = log.clone();
            std::thread::spawn(move || {
                // Read to the pipe's end whatever the bytes: a child that cannot write on never ends.
                for l in BufReader::new(r).split(b'\n').map_while(Result::ok) {
                    let l = String::from_utf8_lossy(&l);
                    let l = l.trim_end_matches('\r');
                    if log.add(l) {
                        log!("{noun}: {l}");
                    }
                }
            })
        })
        .collect();
    let done = ok.clone();
    // The power button asks the child to stop and waits for it.
    let job = crate::power::job(|| {
        if let Some(i) = super::installer() {
            i.cancel()
        }
    });
    std::thread::spawn(move || {
        let status = child.wait();
        // A process the child left behind may keep the pipes open.
        let end = Instant::now() + READERS;
        while threads.iter().any(|t| !t.is_finished()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Ok(s) = &status
            && !s.success()
        {
            log.lines.lock().unwrap().push(format!("the installer ended: {s}"));
        }
        *done.lock().unwrap() = Some(status.is_ok_and(|s| s.success()));
        *log.ended.lock().unwrap() = true;
        drop(job);
    });
    ok
}
