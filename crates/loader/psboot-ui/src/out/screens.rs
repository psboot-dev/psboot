//! psboot's screens as pictures: the boot menu through the theme's tree; the read page, command line and entry editor
//! in the theme's style ([`Style::own`]), its sheet where its tree has one, else psboot's own look; its prompts in
//! its own look.
use crate::Item;
use crate::bind::Shown;
use crate::frame::{Cache, Layout};
use crate::gfx::{Canvas, Fonts, Rect};
use crate::menu::BarAt;
use crate::osk::Osk;
use crate::styled::{self, Style};
use crate::theme::Theme;
use std::sync::Arc;

/// The boot menu, drawn by the theme's tree ([`Theme::menu_tree`]); the theme's background alone when it has none.
pub fn frame(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    items: &[Item],
    sel: usize,
    left: Option<f32>,
    notes: &[String],
    bar: Option<&BarAt>,
    keys: u8,
) -> Layout {
    cache.hints.clear();
    if let Some(b) = t.menu_tree()
        && let Some(l) = crate::tree::screen::frame(c, f, cache, t, b, title, items, sel, left, notes, bar, keys)
    {
        return l;
    }
    cache.background(c, t);
    Layout::default()
}

/// [`styled::page`] in the theme's style.
pub(crate) fn page(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    head: &str,
    text: &str,
    first: usize,
    keys: &[Shown],
) -> (usize, usize) {
    let st = Style::own(cache, t);
    styled::page(c, f, cache, t, &st, title, head, text, first, keys)
}

/// [`styled::console`] in the theme's style.
pub(crate) fn console(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    rows: &[String],
    back: usize,
    typed: Option<(&str, &str, usize)>,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> (usize, Vec<Rect>) {
    let st = Style::own(cache, t);
    styled::console(c, f, cache, t, &st, title, rows, back, typed, osk, keys)
}

/// [`styled::entry`] in the theme's style.
pub(crate) fn entry(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    head: &str,
    lines: &[String],
    at: (usize, usize),
    note: &str,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> Vec<Rect> {
    let st = Style::own(cache, t);
    styled::entry(c, f, cache, t, &st, title, head, lines, at, note, osk, keys)
}

/// [`styled::prompt`] in psboot's own look, in every theme: a message, a question, a typed line where the theme draws
/// none.
pub(crate) fn prompt(
    c: &mut Canvas,
    f: &mut Fonts,
    cache: &mut Cache,
    t: &Theme,
    title: &str,
    label: &str,
    typed: Option<(&str, usize)>,
    note: &str,
    osk: Option<&Osk>,
    keys: &[Shown],
) -> Vec<Rect> {
    styled::prompt(c, f, cache, t, &Arc::new(Style::plain(t)), title, label, typed, note, osk, keys)
}

/// `text` in rows as wide as the console's, in the theme's text.
pub(crate) fn rows(c: &Canvas, f: &mut Fonts, cache: &mut Cache, t: &Theme, text: &str) -> Vec<String> {
    styled::rows(c, f, &Style::own(cache, t), text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Look;
    use crate::bind;
    use crate::input::Key;
    use crate::render::widgets::bar_again;
    use crate::render::widgets::tests::{keep, theme};
    use crate::tree::metrics::foot;

    #[test]
    fn rows() {
        assert_eq!([Key::Down, Key::Left].map(|k| Layout::default().step(0, 0, k, true)), [0, 0]);
        // Nothing to show.
        let mut t = Theme::default();
        t.builtin = crate::tree::screen::Loaded::builtin(std::path::Path::new("/"), "", &[]);
        let (mut c, mut f, mut cache) = (Canvas::new(640, 480), Fonts::new(), Cache::default());
        let none = frame(&mut c, &mut f, &mut cache, &t, "psboot", &[], 0, None, &[], None, bind::BACK);
        assert_eq!((none.cells.len(), none.hit(320.0, 240.0), none.step(0, 0, Key::Down, true)), (0, None, 0));
    }

    #[test]
    fn console_picture() {
        use crate::out::screens;
        let (mut c, mut f, mut cache, t) = (Canvas::new(1920, 1080), Fonts::new(), Cache::default(), theme());
        let mut said = screens::rows(
            &c,
            &mut f,
            &mut cache,
            &t,
            "psboot> ls\n/dev/vda1: ext4 LABEL=kroot UUID=11111111-2222-3333-4444-555555555555\n",
        );
        said.extend(screens::rows(
            &c,
            &mut f,
            &mut cache,
            &t,
            &"a long line of what a command wrote, to wrap; ".repeat(8),
        ));
        let width = (crate::tree::metrics::READING_WIDTH * c.scale()).min(c.w as f32 * 0.9);
        assert!(said.len() > 3 && said.iter().all(|r| f.width(false, 24.0, r) <= width));
        said.extend((0..40).map(|i| format!("row {i}")));
        let typed = Some(("psboot> ", "linux /boot/vmlinuz-6.17 root=UUID=1234 rw", 12));
        let osk = Osk::default();
        let keys = bind::CONSOLE.screen.hints(0);
        // Fewer rows over the keyboard, each of its keys a box; the last rows unless it is scrolled back.
        let (all, none) = screens::console(&mut c, &mut f, &mut cache, &t, "psboot", &said, 0, typed, None, &keys);
        let (per, boxes) =
            screens::console(&mut c, &mut f, &mut cache, &t, "psboot", &said, 7, typed, Some(&osk), &keys);
        assert!(per > 3 && per < all && none.is_empty());
        assert_eq!(boxes.len(), osk.caps().len());
        keep(&c, ".console");
        // More rows back than there are.
        screens::console(&mut c, &mut f, &mut cache, &t, "psboot", &said[..2], 9, None, None, &keys);
    }

    #[test]
    fn entry_picture() {
        let (mut c, mut f, mut cache, t) = (Canvas::new(1920, 1080), Fonts::new(), Cache::default(), theme());
        let mut lines = vec![
            format!("linux /boot/vmlinuz-6.17.9 root=UUID=1234 rw quiet {}", "console=tty0 ".repeat(12)),
            "initrd /boot/initramfs-6.17.9.img".to_string(),
        ];
        let (osk, keys) = (Osk::default(), bind::ENTRY.screen.hints(bind::SHELL));
        assert_eq!((keys.len(), bind::ENTRY.screen.hints(0).len()), (6, 5));
        let none = crate::out::screens::entry(
            &mut c,
            &mut f,
            &mut cache,
            &t,
            "psboot",
            "Fedora Linux 43",
            &lines,
            (1, 6),
            "",
            None,
            &keys,
        );
        assert!(none.is_empty());
        // More lines than fit over the keyboard, the caret in the last one.
        lines.extend((0..20).map(|i| format!("line {i}")));
        let note = "For this boot only";
        let boxes = crate::out::screens::entry(
            &mut c,
            &mut f,
            &mut cache,
            &t,
            "psboot",
            "Fedora Linux 43",
            &lines,
            (21, 3),
            note,
            Some(&osk),
            &keys,
        );
        assert_eq!(boxes.len(), osk.caps().len());
        crate::out::screens::entry(
            &mut c,
            &mut f,
            &mut cache,
            &t,
            "psboot",
            "Fedora Linux 43",
            &lines[..2],
            (0, 40),
            note,
            Some(&osk),
            &keys,
        );
        keep(&c, ".entry");
    }

    /// In a BURG theme, which psboot draws its own bar over: Cancel and Log are where they are whatever the bar says,
    /// however much of it there is, and with notes; the bar drawn again alone changes nothing outside its place.
    #[test]
    fn a_bar_keeps_the_entries_in_place() {
        let themes = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/burg/themes");
        let items: Vec<Item> = [("Cancel", "Stop the install", "warning"), ("Log", "What it said so far", "file")]
            .map(|(title, root, icon)| Item {
                title: title.into(),
                root: root.into(),
                look: Look::system(icon, title, crate::accent::DEVICE),
                ..Default::default()
            })
            .into();
        let bar = |step: &str, part, detail: &str, at| BarAt {
            bar: crate::Bar { step: step.into(), part, detail: detail.into() },
            at,
        };
        let notes: Vec<String> = (0..12).map(|i| format!("psboot-install: line {i}")).collect();
        let head = "Installing Fedora on SSD";
        let download = bar("Downloading the image", Some(0.413), "1.2 of 2.9 GB · 31 MB/s", 0.4);
        // A 14-inch MacBook Pro's screen too.
        for (w, h, name) in [(1920, 1080, ""), (3024, 1964, ".mac")] {
            let t = Theme::burg(&themes, "plain").unwrap();
            let (mut c, mut f, mut cache) = (Canvas::new(w, h), Fonts::new(), Cache::default());
            let mut cells = vec![];
            for (b, notes) in [
                (bar("Getting ready", None, "", 0.0), &[][..]),
                (download.clone(), &[][..]),
                (bar("Installing the image", None, "3.1 GB · 140 MB/s", 1.3), &notes[..]),
                (bar("Writing the boot files", Some(1.0), "", 1.0), &notes[..3]),
            ] {
                let l = frame(&mut c, &mut f, &mut cache, &t, head, &items, 0, None, notes, Some(&b), bind::BACK);
                cells.push(l.cells);
                keep(&c, &format!(".burg-bar{}{name}", cells.len()));
            }
            assert!(cells.iter().all(|c| *c == cells[0]));
            let l = frame(&mut c, &mut f, &mut cache, &t, head, &items, 0, None, &[], Some(&download), bind::BACK);
            let was = c.px.clone();
            let a = bar_again(&mut c, &mut f, &t, l.bar.as_ref().unwrap(), &download);
            assert!(c.px == was);
            bar_again(&mut c, &mut f, &t, l.bar.as_ref().unwrap(), &bar("Downloading the image", Some(0.6), "", 0.6));
            let changed: Vec<usize> = (0..was.len()).filter(|&i| c.px[i] != was[i]).collect();
            let inside = |i: &usize| (a.x..a.x + a.w).contains(&(i % c.w)) && (a.y..a.y + a.h).contains(&(i / c.w));
            assert!(!changed.is_empty() && changed.iter().all(inside));
            let without = frame(&mut c, &mut f, &mut cache, &t, head, &items, 0, None, &[], None, bind::BACK);
            assert!(without.cells[0].is_some() && cells[0][0].is_some());
        }
    }

    #[test]
    fn prompt_pictures() {
        let (mut c, mut f, mut cache, t) = (Canvas::new(1920, 1080), Fonts::new(), Cache::default(), theme());
        let why = "Nothing checks what comes from tftp://192.168.7.1:\nanyone on this network can have put it there.";
        crate::out::screens::prompt(
            &mut c,
            &mut f,
            &mut cache,
            &t,
            "fedora-bootc",
            "Boot Fedora Linux 43?",
            None,
            why,
            None,
            &bind::CONFIRM.hints(0),
        );
        keep(&c, ".confirm");
        // A click on a hint: each has its place, the ones not drawn without a pad keep theirs.
        let at = cache.hints.clone();
        assert_eq!(at.iter().map(|h| h.0).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(at[0].1.x + at[0].1.w <= at[1].1.x && at[0].1.contains(at[0].1.x + 30.0, foot(&c) - 8.0));
        assert_eq!([1, 2, 3].map(|i| bind::CONFIRM.hint(0, i)), [Some(Key::Boot), Some(Key::Back), None]);
        crate::out::screens::page(&mut c, &mut f, &mut cache, &t, "psboot", "Log", "a line", 0, &bind::READ.hints(0));
        assert_eq!(cache.hints.iter().map(|h| h.0).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(bind::READ.hint(0, 2), Some(bind::Read::Done));
        // A question and a note longer than a row, and a note that leaves the keyboard its room.
        let label = "Could not write the boot files to the EFI system partition of Samsung SSD 990 PRO 2TB";
        let note = "The drive is full, or it stopped answering. ".repeat(6);
        let before = c.px.clone();
        crate::out::screens::prompt(
            &mut c,
            &mut f,
            &mut cache,
            &t,
            "fedora-bootc",
            label,
            None,
            &note,
            None,
            &bind::TELL.hints(0),
        );
        keep(&c, ".tell");
        assert!(c.px != before);
        let (osk, keys) = (Osk::default(), bind::LINE.screen.hints(0));
        let boxes = crate::out::screens::prompt(
            &mut c,
            &mut f,
            &mut cache,
            &t,
            "fedora-bootc",
            label,
            Some(("", 0)),
            &note,
            Some(&osk),
            &keys,
        );
        keep(&c, ".ask");
        let low = boxes.iter().map(|b| b.y + b.h).fold(0.0, f32::max);
        assert!(boxes.len() == osk.caps().len() && low < foot(&c) - 30.0, "{low}");
        // Caps Lock says so in the field, and nowhere else.
        let before = c.px.clone();
        cache.caps = true;
        crate::out::screens::prompt(
            &mut c,
            &mut f,
            &mut cache,
            &t,
            "fedora-bootc",
            label,
            Some(("", 0)),
            &note,
            Some(&osk),
            &keys,
        );
        keep(&c, ".caps");
        let changed: Vec<usize> = (0..before.len()).filter(|&i| c.px[i] != before[i]).collect();
        assert!(!changed.is_empty() && changed.iter().all(|i| i / c.w < boxes[0].y as usize && i % c.w > c.w / 2));
    }
}
