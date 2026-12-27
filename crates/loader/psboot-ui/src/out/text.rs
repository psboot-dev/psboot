//! The menu and psboot's screens as text on a terminal.
use crate::bind::{self, Shown};
use crate::input::Key;
use crate::line;
use crate::menu::{BarAt, Item};
use crate::pad;
use crate::render::common::CAPS;
use crate::tree::metrics::wrap;
use crate::tree::text::Kept;
use std::fs::File;
use std::os::fd::AsRawFd;

const KDFONTOP: libc::Ioctl = 0x4b72;
const KD_FONT_OP_SET_DEFAULT: u32 = 2;

#[repr(C)]
struct FontOp {
    op: u32,
    flags: u32,
    width: u32,
    height: u32,
    charcount: u32,
    data: *const u8,
}

/// A font that reads on a TV, when the kernel has it.
pub(super) fn big_font(tty: &File) {
    let data = c"TER16x32".as_ptr().cast();
    let op = FontOp { op: KD_FONT_OP_SET_DEFAULT, flags: 0, width: 0, height: 0, charcount: 0, data };
    unsafe { libc::ioctl(tty.as_raw_fd(), KDFONTOP, &op) };
}

pub(crate) fn size(tty: &File) -> (usize, usize) {
    let mut w: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCGWINSZ, &mut w) } != 0 || w.ws_row == 0 {
        return (25, 80);
    }
    (w.ws_row as usize, w.ws_col as usize)
}

/// A key, and the pad's button of `on` when it has one.
pub(super) fn or(pad: Option<&pad::Profile>, key: &str, on: &[u16]) -> String {
    match bind::name(pad, on) {
        "" => key.to_string(),
        n => format!("{key} or {n}"),
    }
}

/// The rows a bar takes in text: its step, the bar with what it says beside it, a blank one.
const BAR_ROWS: usize = 3;

/// A bar in text, `w` columns wide at most: `[#####.....]  41% · 1.2 of 2.9 GB`, or one that moves.
pub(crate) fn text_bar(b: &BarAt, w: usize) -> String {
    let n = w.saturating_sub(2).clamp(10, 40);
    let cells: String = match b.bar.part {
        Some(_) => {
            let full = ((b.at.clamp(0.0, 1.0) * n as f32).round() as usize).min(n);
            "#".repeat(full) + &".".repeat(n - full)
        }
        // A step each second.
        None => {
            let (len, moves) = (n / 4, (n - n / 4) as u64);
            let k = b.at as u64 % (2 * moves.max(1));
            let at = if k < moves { k } else { 2 * moves - k } as usize;
            " ".repeat(at) + &"=".repeat(len) + &" ".repeat(n - len - at)
        }
    };
    match b.bar.says() {
        s if s.is_empty() => format!("[{cells}]"),
        s => format!("[{cells}]  {s}"),
    }
}

/// The countdown's sentence on every screen; psboot-test waits for its first words.
pub(crate) fn countdown_text(seconds: u64) -> String {
    format!("Booting the highlighted entry in {seconds} s.")
}

/// `s` in rows of `w` columns, broken between words, at most `most`, the last ending in `…` when there is more.
fn words(s: &str, w: usize, most: usize) -> Vec<String> {
    wrap(&safe(s), w as u32, most.max(1), &|r| wide(r) as u32)
}

/// The rows of a list kept beside what is said of it.
const LIST_ROWS: usize = 3;

/// The menu in text for a terminal `rows` by `cols`: with a bar, the entries' rows are the same whatever it says.
fn text(
    (rows, cols): (usize, usize),
    pad: Option<&pad::Profile>,
    title: &str,
    about: &str,
    items: &[Item],
    sel: usize,
    left: Option<u64>,
    notes: &[String],
    bar: Option<&BarAt>,
    keys: u8,
) -> String {
    let w = cols.saturating_sub(4).max(20);
    let above = if bar.is_some() { BAR_ROWS } else { 0 };
    let list = keys & bind::LIST != 0;
    // What the list is about, then what there is to say of the picked one, leave the list its rows.
    let mut room = rows.saturating_sub(10 + notes.len() + above).max(1);
    let least = items.len().min(LIST_ROWS);
    let mut asked = vec![];
    if !about.is_empty() {
        asked = words(about, w, room.saturating_sub(least + 1));
        asked.push(String::new());
        room = room.saturating_sub(asked.len()).max(1);
    }
    let mut more = items
        .get(sel)
        .filter(|_| list)
        .map_or(vec![], |i| words(&i.root.replace('\n', " "), w, (room + 1).saturating_sub(least)));
    if more.is_empty() {
        more.push(String::new());
    }
    room = (room + 1).saturating_sub(more.len()).max(1);
    // A note wraps in the rows the list can spare.
    let mut spare = room.saturating_sub(least);
    let mut said = vec![];
    for n in notes {
        let rows = words(n, w, 1 + spare);
        spare = (1 + spare).saturating_sub(rows.len().max(1));
        said.extend(rows);
    }
    room = room.saturating_sub(said.len().saturating_sub(notes.len())).max(1);
    let top = sel.saturating_sub(room - 1).min(items.len().saturating_sub(room));
    let fit = |s: &str, w: usize| fit(&safe(s).replace('\n', ""), w);
    let mut s = format!("\x1b[H\x1b[?25l\n  {}\x1b[K\n\x1b[K\n", fit(title, cols.saturating_sub(2)));
    for l in &asked {
        s += &format!("  {l}\x1b[K\n");
    }
    if let Some(b) = bar {
        s += &format!("  {}\x1b[K\n", fit(&b.bar.step, w));
        s += &format!("  {}\x1b[K\n\x1b[K\n", fit(&text_bar(b, w), w));
    }
    // A list's rows end with the value and the lock; what else there is to say of the picked one is under them.
    let ends: Vec<String> = items.iter().map(|i| if list { i.end() } else { i.said().to_string() }).collect();
    let rw = ends.iter().map(|e| wide(e)).max().unwrap_or(0).min(w / 3);
    for (i, it) in items.iter().enumerate().skip(top).take(room) {
        let title = match (it.warn, list && it.on) {
            (true, _) => format!("! {}", it.title),
            (false, true) => format!("* {}", it.title),
            (false, false) => it.title.clone(),
        };
        let (title, end) = (fit(&title, w - rw - 4), fit(&ends[i], rw));
        let line = format!(" {title}{}{end} ", " ".repeat(w - 2 - wide(&title) - wide(&end)));
        let mark = if i == sel { "\x1b[7m" } else { "" };
        s += &format!("  {mark}{line}\x1b[0m\x1b[K\n");
    }
    for l in &more {
        s += &if l.is_empty() { "\x1b[K\n".to_string() } else { format!("  {l}\x1b[K\n") };
    }
    let or = |key: &str, act| or(pad, key, bind::MENU.on(act));
    let picked = bind::on_item(0, items.get(sel));
    let on =
        |bit, key, act, what| if picked & bit != 0 { format!("   {}: {what}", or(key, act)) } else { String::new() };
    let (more, edit) = (on(bind::MORE, "m", Key::More, "versions"), on(bind::EDIT, "e", Key::Edit, "edit"));
    let enter = or("Enter", Key::Boot);
    let does = if keys & (bind::BACK | bind::LIST) != 0 { "pick" } else { "boot" };
    let mut hints = format!("Arrows: choose   {enter}: {does}{more}{edit}");
    if keys & bind::BACK != 0 {
        let back = if keys & bind::CANCEL != 0 { "cancel" } else { "back" };
        hints += &format!("   {}: {back}", or("Esc", Key::Back));
    }
    if keys & bind::COMMANDS != 0 {
        hints += &format!("   {}: commands", or("c", Key::Shell));
    }
    s += &format!("  {}", fit(&hints, cols.saturating_sub(2)));
    s += "\x1b[K\n\x1b[K\n";
    if let Some(l) = left {
        s += &format!("  {}", countdown_text(l));
    }
    s += "\x1b[K\n\x1b[K\n";
    for n in &said {
        s += &format!("  {n}\x1b[K\n");
    }
    s += "\x1b[J";
    s
}

/// The menu in text: a BURG theme's when `kept` has one that shows it, else psboot's own.
pub(super) fn text_menu(
    kept: &mut Kept,
    size: (usize, usize),
    pad: Option<&pad::Profile>,
    title: &str,
    about: &str,
    items: &[Item],
    sel: usize,
    left: Option<(u64, f32)>,
    notes: &[String],
    bar: Option<&BarAt>,
    keys: u8,
) -> String {
    // In a theme it is among the notes, which are cut there.
    let apart = if about.is_empty() { vec![] } else { words(about, size.1 * 2 / 5, size.0 / 3) };
    let all: Vec<String> = notes.iter().cloned().chain(apart).collect();
    kept.frame(size, title, items, sel, left, &all, bar, keys)
        .unwrap_or_else(|| text(size, pad, title, about, items, sel, left.map(|l| l.0), notes, bar, keys))
}

/// The characters a row of text holds on a terminal `cols` wide, inside its margins.
pub(super) fn text_width(cols: usize) -> usize {
    cols.saturating_sub(4).max(20)
}

/// `l` in rows of `w` columns; an empty line is one empty row.
pub(super) fn cut(l: &str, w: usize) -> Vec<String> {
    let (mut rows, mut used) = (vec![String::new()], 0);
    for c in l.chars() {
        let n = line::cols(c);
        if used + n > w && used > 0 {
            rows.push(String::new());
            used = 0;
        }
        rows.last_mut().unwrap().push(c);
        used += n;
    }
    rows
}

/// The read page on a terminal of `size` (rows, columns), from row `first`: what to write, the first row shown and
/// the rows a page holds. A line wider than the terminal goes on in the rows under it.
pub(super) fn text_page(
    size: (usize, usize),
    title: &str,
    head: &str,
    text: &str,
    first: usize,
) -> (String, usize, usize) {
    let (per, w) = (size.0.saturating_sub(6).max(1), text_width(size.1));
    let rows: Vec<String> = text.lines().flat_map(|l| cut(&safe(&l.replace('\t', "    ")), w)).collect();
    let first = first.min(rows.len().saturating_sub(per));
    let shown: String = rows.iter().skip(first).take(per).map(|r| format!("  {r}\n")).collect();
    (format!("\x1b[H\x1b[J\n  {}: {}\n\n{shown}", safe(title), safe(head)), first, per)
}

/// A prompt on a terminal `cols` wide: `label` and `note` indented, in as many rows as they take, a passphrase's
/// dots as stars, which every console font has. `keys` are under the note, with the buttons of `pad`: all of them for
/// a message or question (`typed` None), those a keyboard has for a field.
pub(super) fn text_prompt(
    cols: usize,
    title: &str,
    label: &str,
    typed: Option<(&str, usize)>,
    caps: bool,
    note: &str,
    keys: &[Shown],
    pad: Option<&pad::Profile>,
) -> String {
    let w = text_width(cols);
    let indented = |s: &str| -> String { words(s, w, usize::MAX - 1).iter().map(|l| format!("  {l}\n")).collect() };
    let s = format!("\x1b[H\x1b[J\n  {}\n\n{}\n", safe(title), indented(label));
    let line = |(button, key, what): (String, &str, &str)| match (button.as_str(), key) {
        ("", k) | (k, "") => format!("{k}: {what}"),
        (b, k) => format!("{k} or {b}: {what}"),
    };
    let keys = bind::lines(keys, pad).into_iter().filter(|k| typed.is_none() || !k.1.is_empty());
    let keys: Vec<String> = keys.map(line).collect();
    let keys = if keys.is_empty() { String::new() } else { format!("  {}\n", fit(&keys.join("   "), w)) };
    let under = [indented(note), keys].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n");
    if let Some((text, at)) = typed {
        let caps = if caps { format!("   [{}]", CAPS) } else { String::new() };
        let typed = caret(&text.replace('•', "*"), at, cols.saturating_sub(4 + caps.len()));
        return format!("{s}  {typed}{caps}\n\n{under}");
    }
    s + &under
}

/// The columns `s` takes.
fn wide(s: &str) -> usize {
    s.chars().map(line::cols).sum()
}

/// As much of `s` as `w` columns hold.
pub(super) fn fit(s: &str, w: usize) -> String {
    let mut used = 0;
    s.chars()
        .take_while(|&c| {
            used += line::cols(c);
            used <= w
        })
        .collect()
}

/// `s` for a terminal, which would act on a control character (ESC above all): each is a `?`, but line breaks
/// and tabs (a space).
pub(crate) fn safe(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' => '\n',
            '\t' => ' ',
            c if c.is_control() => '?',
            c => c,
        })
        .collect()
}

fn byte(s: &str, at: usize) -> usize {
    s.char_indices().nth(at).map_or(s.len(), |(b, _)| b)
}

/// A line being typed, for a terminal: as much as `width` columns hold, the char at the caret in reverse.
pub(super) fn caret(text: &str, at: usize, width: usize) -> String {
    let (shown, col) = line::window(&safe(text), at, width);
    let at = shown.chars().scan(0, |c, ch| Some(std::mem::replace(c, *c + line::cols(ch)))).take_while(|&c| c < col);
    let (before, after) = shown.split_at(byte(&shown, at.count()));
    let mut after = after.chars();
    format!("{before}\x1b[7m{}\x1b[0m{}", after.next().unwrap_or(' '), after.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_text() {
        assert_eq!(safe("a\x1b[2Jb\tc\u{9b}d\n"), "a?[2Jb c?d\n");
        assert_eq!(caret("x\x1by", 1, 80), "x\x1b[7m?\x1b[0my");
        assert_eq!(caret("가나x", 2, 80), "가나\x1b[7mx\x1b[0m");
        assert_eq!(caret("가나다라마바사", 6, 12), "< 라마바\x1b[7m사\x1b[0m");
    }

    /// Only the passphrase's dots become stars; a note's lines are each indented and wrapped.
    #[test]
    fn text_prompts() {
        let s = text_prompt(
            30,
            "• Disk •",
            "Passphrase for\nsda2",
            Some(("•••", 3)),
            false,
            &format!("• {}\nnext", "n".repeat(40)),
            &[],
            None,
        );
        assert_eq!(
            s,
            format!(
                "\x1b[H\x1b[J\n  • Disk •\n\n  Passphrase for\n  sda2\n\n  ***\x1b[7m \x1b[0m\n\n  •\n  {}\n  {}\n  next\n",
                "n".repeat(26),
                "n".repeat(14)
            )
        );
        let s = text_prompt(30, "T", "", Some(("", 0)), true, "한국어 노트가 아주 깁니다 정말로 깁니다", &[], None);
        assert!(s.ends_with("[Caps Lock]\n\n  한국어 노트가 아주 깁니다\n  정말로 깁니다\n"), "{s:?}");
    }

    /// A field names the keys a keyboard has, the one that shows a passphrase too.
    #[test]
    fn text_prompts_name_their_keys() {
        let pad = pad::parse("id *\nsouth cross\nselect Share\n");
        let say = |state, note: &str, pad| {
            text_prompt(76, "T", "Key", Some(("ab", 2)), false, note, &bind::LINE.screen.hints(state), pad)
        };
        let s = say(bind::SECRET, "", None);
        assert!(s.ends_with("ab\x1b[7m \x1b[0m\n\n  Tab: show   Enter: OK   Esc: back\n"), "{s:?}");
        let s = say(bind::SECRET | bind::SEEN | bind::SKIP, "Why", pad.as_ref());
        assert!(s.ends_with("\n\n  Why\n\n  Tab or Share: hide   Enter: OK   Esc: skip\n"), "{s:?}");
    }

    /// A message has no field; it and a question name their keys, and a pad's buttons with one.
    #[test]
    fn text_messages() {
        let pad = pad::parse("id *\nsouth cross\neast circle\n");
        let say = |note: &str, keys: &[Shown], pad| text_prompt(76, "T", "Gone", None, true, note, keys, pad);
        assert_eq!(say("Why\nso", &[], None), "\x1b[H\x1b[J\n  T\n\n  Gone\n\n  Why\n  so\n");
        let tell = bind::TELL.hints(0);
        assert_eq!(say("", &tell, None), "\x1b[H\x1b[J\n  T\n\n  Gone\n\n  Enter: OK   Esc: back\n");
        let s = say("Why", &bind::CONFIRM.hints(0), pad.as_ref());
        assert!(
            s.ends_with("  Gone\n\n  Why\n\n  ← → or dpad: choose   Enter or cross: pick   Esc or circle: back\n"),
            "{s:?}"
        );
    }

    /// A line wider than the terminal takes the rows under it, and the page counts them.
    #[test]
    fn text_page_wraps() {
        let long = "x".repeat(50);
        let text = format!("one\n{long}\n\ttwo\nthree\nfour");
        let (s, first, per) = text_page((10, 24), "Log", "kmsg", &text, 0);
        assert_eq!((first, per), (0, 4));
        let rows: Vec<&str> = s.lines().skip(3).collect();
        assert_eq!(rows, ["  one", &format!("  {}", &long[..20]), &format!("  {}", &long[20..40]), "  xxxxxxxxxx"]);
        assert!(s.lines().all(|l| l.chars().count() <= 24));
        // The last page ends with the last row.
        let (s, first, _) = text_page((10, 24), "Log", "kmsg", &text, usize::MAX);
        assert_eq!(first, 3);
        assert_eq!(s.lines().skip(3).collect::<Vec<_>>(), ["  xxxxxxxxxx", "      two", "  three", "  four"]);
    }

    fn at(step: &str, part: Option<f32>, detail: &str, at: f32) -> BarAt {
        BarAt { bar: crate::Bar { step: step.into(), part, detail: detail.into() }, at }
    }

    /// A row of wide characters is as many columns as one of ASCII, and none is wider than the terminal.
    #[test]
    fn wide_characters_stay_in_their_columns() {
        let item = |title: &str, value: &str| Item { title: title.into(), value: value.into(), ..Item::default() };
        let items =
            [item("우리집 와이파이 다섯 번째 방", "연결됨"), item("Cafe", "Connected"), item(&"가".repeat(60), "")];
        let title = "제목".repeat(30);
        let s = text((25, 50), None, &title, "", &items, 9, None, &[], None, bind::BACK | bind::COMMANDS | bind::LIST);
        let rows: Vec<String> = s
            .lines()
            .map(|l| ["\x1b[K", "\x1b[7m", "\x1b[0m"].iter().fold(l.to_string(), |l, e| l.replace(e, "")))
            .collect();
        assert!(rows.iter().skip(1).all(|l| wide(l) <= 50), "{rows:?}");
        assert!(rows[3..6].iter().all(|l| wide(l) == 48), "{rows:?}");
        assert_eq!(cut("가나다ab라", 5), ["가나", "다ab", "라"]);
        assert_eq!(cut("", 5), [""]);
    }

    #[test]
    fn text_bars() {
        assert_eq!(text_bar(&at("", Some(0.0), "", 0.0), 12), "[..........]  0%");
        assert_eq!(
            text_bar(&at("", Some(0.413), "1.2 of 2.9 GB", 0.41), 22),
            "[########............]  41% · 1.2 of 2.9 GB"
        );
        assert_eq!(text_bar(&at("", Some(1.5), "", 1.0), 12), "[##########]  100%");
        assert_eq!(text_bar(&at("", Some(0.999), "", 1.0), 12), "[##########]  99%");
        // One that moves: across and back, as wide each time.
        let moving: Vec<String> = (0..16).map(|t| text_bar(&at("", None, "5 MB", t as f32), 22)).collect();
        assert_eq!(moving[0], "[=====               ]  5 MB");
        assert_eq!(moving[15], "[               =====]  5 MB");
        assert!(moving.iter().all(|m| m.len() == moving[0].len()));
    }

    /// The keys it names are the ones the menu takes: `c` only where it is the command line's.
    #[test]
    fn the_menus_keys_in_text() {
        let keys = |state| {
            let s = text((25, 80), None, "psboot", "", &[Item::default()], 0, None, &[], None, state);
            s.lines().find(|l| l.contains("Arrows")).unwrap().trim().trim_end_matches("\x1b[K").to_string()
        };
        assert_eq!(keys(bind::COMMANDS), "Arrows: choose   Enter: boot   c: commands");
        assert_eq!(keys(bind::BACK), "Arrows: choose   Enter: pick   Esc: back");
        assert_eq!(keys(bind::BACK | bind::COMMANDS), "Arrows: choose   Enter: pick   Esc: back   c: commands");
    }

    /// The row Cancel is on, whatever the bar says and however much of it there is.
    #[test]
    fn cancel_stays_in_its_row() {
        let items = [
            Item { title: "Cancel".into(), root: "Stop the install".into(), ..Default::default() },
            Item { title: "Log".into(), ..Default::default() },
        ];
        let row = |b: &BarAt| {
            let s = text((25, 80), None, "Installing Fedora on SSD", "", &items, 0, None, &[], Some(b), bind::BACK);
            s.split('\n').position(|l| l.contains("Cancel")).unwrap()
        };
        let long = "a step that says a lot more than the screen has room for, ".repeat(4);
        let bars = [
            at("Getting ready", None, "", 0.0),
            at("Downloading the image", Some(0.41), "1.2 of 2.9 GB · 31 MB/s", 0.4),
            at(&long, Some(1.0), &long, 1.0),
            at("Installing the image", None, "2.7 GB", 7.0),
            at("", None, "", 3.0),
        ];
        let rows: Vec<usize> = bars.iter().map(row).collect();
        assert!(rows.iter().all(|&r| r == rows[0]), "{rows:?}");
        assert_eq!(rows[0], 6);
    }

    /// Five systems, the last to be warned of, and two tools, as a text menu shows them.
    fn sample() -> Vec<Item> {
        let entry = |title: &str, warn| Item {
            title: title.into(),
            root: "SSD".into(),
            edit: true,
            warn,
            ..Default::default()
        };
        let tool = |title: &str| Item { title: title.into(), tool: true, ..Default::default() };
        vec![
            entry("Fedora Linux 43", false),
            entry("Ubuntu 24.04", false),
            entry("Debian 13", false),
            entry("Arch Linux", false),
            entry("Network boot", true),
            tool("Wi-Fi"),
            tool("Power"),
        ]
    }

    fn notes() -> [String; 2] {
        ["Network: eth0: 192.168.7.20".to_string(), "Wi-Fi: off".to_string()]
    }

    fn bar() -> BarAt {
        at("Downloading the image", Some(0.41), "1.2 of 2.9 GB", 0.4)
    }

    /// A list says the value, the lock and the one in use in its rows, and the picked one's root under them.
    #[test]
    fn a_list_in_text() {
        let items = [
            Item {
                title: "Home".into(),
                value: "Connected".into(),
                marks: vec!["locked"],
                on: true,
                ..Item::default()
            },
            Item { title: "Cafe".into(), marks: vec!["signal-2"], ..Item::default() },
            Item { title: "Other".into(), root: "Type\nits name".into(), ..Item::default() },
        ];
        let rows = |sel, keys| -> Vec<String> {
            let s = text((25, 60), None, "Wi-Fi", "", &items, sel, None, &[], None, keys);
            let plain = s.replace("\x1b[K", "").replace("\x1b[7m", "").replace("\x1b[0m", "");
            plain.lines().skip(3).take(4).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect()
        };
        assert_eq!(rows(2, bind::BACK | bind::LIST), ["* Home Connected, locked", "Cafe", "Other", "Type its name"]);
        assert_eq!(rows(0, bind::BACK | bind::LIST)[3], "");
        assert_eq!(rows(2, bind::BACK), ["Home Connected", "Cafe", "Other Typeits name", ""]);
    }

    /// What an erase destroys is there in full, the list's last rows giving way to it, and `…` where it cannot be.
    #[test]
    fn what_a_list_says_wraps() {
        let gone = "All of it goes: EFI system partition, Microsoft reserved partition, Windows, Windows RE, Data.";
        let items: Vec<Item> =
            (0..20).map(|i| Item { title: format!("Row {i}"), root: gone.into(), ..Item::default() }).collect();
        let rows = |size, about: &str, items: &[Item]| -> Vec<String> {
            let s = text(size, None, "Erase?", about, items, 0, None, &[], None, bind::BACK | bind::LIST);
            let plain = s.replace("\x1b[K", "").replace("\x1b[7m", "").replace("\x1b[0m", "").replace("\x1b[J", "");
            plain.lines().map(|l| l.trim().to_string()).collect()
        };
        let all = rows((25, 80), "", &items);
        assert!(all.join(" ").contains(gone) && all.contains(&"Row 13".into()) && !all.contains(&"Row 14".into()));
        assert!(all.len() <= 25, "{all:?}");
        let asked = rows((25, 80), gone, &[Item::default(), Item::default()]);
        assert!(asked[3..].join(" ").starts_with(gone), "{asked:?}");
        let small = rows((14, 40), &gone.repeat(3), &items);
        assert!(small.iter().any(|l| l.ends_with('…')) && small.contains(&"Row 0".into()), "{small:?}");
        assert!(small.len() <= 14 + 2, "{small:?}");
    }

    /// A note is there to its end, and what is picked with it; one with no room for it says so.
    #[test]
    fn long_notes_wrap() {
        let long = "Plugins for another version of psboot are left out: wifi, remote, theme-tools. Replace their .psb files \
                    with the ones of this version.";
        let notes = [long.to_string(), "Wi-Fi: off".to_string()];
        let items: Vec<Item> = (0..30).map(|i| Item { title: format!("Row {i}"), ..Item::default() }).collect();
        let rows = |size| -> Vec<String> {
            let s = text(size, None, "psboot", "", &items, 20, Some(5), &notes, None, bind::COMMANDS);
            let plain = ["\x1b[K", "\x1b[7m", "\x1b[0m", "\x1b[J"].iter().fold(s, |s, e| s.replace(e, ""));
            plain.lines().map(|l| l.trim().to_string()).collect()
        };
        for size in [(25, 80), (24, 80), (30, 100)] {
            let all = rows(size);
            assert!(all.join(" ").contains(long) && all.contains(&"Row 20".into()), "{all:?}");
            assert!(all.len() <= size.0 && all.last().unwrap() == "Wi-Fi: off", "{all:?}");
        }
        let small = rows((15, 40));
        assert!(small.iter().any(|l| l.ends_with('…')) && small.contains(&"Row 20".into()), "{small:?}");
    }

    /// psboot's own text menu, byte for byte: the serial console's tests read it.
    #[test]
    fn the_text_menu_as_the_tests_read_it() {
        let s = text((25, 80), None, "psboot", "", &sample(), 1, Some(5), &notes(), None, bind::COMMANDS);
        assert_eq!(
            s,
            "\u{1b}[H\u{1b}[?25l\n  psboot\u{1b}[K\n\u{1b}[K\n   Fedora Linux 43                                                        SSD \u{1b}[0m\u{1b}[K\n  \u{1b}[7m Ubuntu 24.04                                                           SSD \u{1b}[0m\u{1b}[K\n   Debian 13                                                              SSD \u{1b}[0m\u{1b}[K\n   Arch Linux                                                             SSD \u{1b}[0m\u{1b}[K\n   ! Network boot                                                         SSD \u{1b}[0m\u{1b}[K\n   Wi-Fi                                                                      \u{1b}[0m\u{1b}[K\n   Power                                                                      \u{1b}[0m\u{1b}[K\n\u{1b}[K\n  Arrows: choose   Enter: boot   e: edit   c: commands\u{1b}[K\n\u{1b}[K\n  Booting the highlighted entry in 5 s.\u{1b}[K\n\u{1b}[K\n  Network: eth0: 192.168.7.20\u{1b}[K\n  Wi-Fi: off\u{1b}[K\n\u{1b}[J"
        );
        let s = text((24, 60), None, "Installing Fedora", "", &sample()[..2], 0, None, &[], Some(&bar()), bind::BACK);
        assert_eq!(
            s,
            "\u{1b}[H\u{1b}[?25l\n  Installing Fedora\u{1b}[K\n\u{1b}[K\n  Downloading the image\u{1b}[K\n  [################........................]  41% · 1.2 of\u{1b}[K\n\u{1b}[K\n  \u{1b}[7m Fedora Linux 43                                    SSD \u{1b}[0m\u{1b}[K\n   Ubuntu 24.04                                       SSD \u{1b}[0m\u{1b}[K\n\u{1b}[K\n  Arrows: choose   Enter: pick   e: edit   Esc: back\u{1b}[K\n\u{1b}[K\n\u{1b}[K\n\u{1b}[K\n\u{1b}[J"
        );
    }

    /// Without a BURG theme, or with one that leaves the menu to psboot, the text menu is psboot's own.
    #[test]
    fn the_text_menu_without_a_burg_theme() {
        let mut none = Kept::default();
        none.load(|| None);
        let s = text_menu(&mut none, (25, 80), None, "psboot", "", &sample(), 1, Some((5, 0.5)), &notes(), None, 0);
        assert_eq!(s, text((25, 80), None, "psboot", "", &sample(), 1, Some(5), &notes(), None, 0));
        let s =
            text_menu(&mut none, (24, 60), None, "Installing", "", &sample(), 0, None, &[], Some(&bar()), bind::BACK);
        assert_eq!(s, text((24, 60), None, "Installing", "", &sample(), 0, None, &[], Some(&bar()), bind::BACK));
    }

    /// A BURG theme draws it from its tree, in cells.
    #[test]
    fn the_text_menu_with_a_burg_theme() {
        let themes = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/burg/themes");
        let mut kept = Kept::default();
        kept.load(|| crate::tree::screen::Loaded::get(&themes, "plain"));
        let s = text_menu(&mut kept, (25, 80), None, "psboot", "", &sample(), 1, Some((5, 0.5)), &notes(), None, 0);
        assert!(s.starts_with("\x1b[H\x1b[?25l") && s.ends_with("\x1b[J"));
        assert!(s.contains("CHOOSE A SYSTEM") && s.contains("╔") && !s.contains("Arrows: choose"));
    }
}
