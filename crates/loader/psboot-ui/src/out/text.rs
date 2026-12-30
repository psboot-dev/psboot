//! The menu and psboot's screens as text on a terminal.
use crate::bind::{self, Shown};
use crate::line;
use crate::menu::{BarAt, Item};
use crate::out::Under;
use crate::pad;
use crate::render::common::CAPS;
use crate::theme::Text;
use crate::tree::metrics::wrap;
use crate::tree::text::Kept;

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
    match safe(&b.bar.says()) {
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

/// The columns beside systemd-boot's entries.
const PAD: usize = 3;

/// The most columns of a bar's rows in systemd-boot's look, which has them in the middle: an 80-column terminal's.
const BAR: usize = 76;

/// How psboot's own text looks on a terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Style {
    pub theme: Text,
    /// A serial console: GRUB's frame and every arrow in ASCII, as GRUB draws them there.
    pub ascii: bool,
}

impl Style {
    fn grub(self) -> bool {
        self.theme == Text::Grub
    }

    /// Before the one in use, as wide as [`PAD`].
    fn mark(self, on: bool) -> &'static str {
        match (on, self.ascii) {
            (false, _) => "   ",
            (true, true) => "=> ",
            (true, false) => " ► ",
        }
    }

    /// `rows` in GRUB's frame, `w` columns inside it.
    fn framed(self, rows: Vec<String>, w: usize) -> Vec<String> {
        let [line, side, tl, tr, bl, br] =
            if self.ascii { ["-", "|", "+", "+", "+", "+"] } else { ["─", "│", "┌", "┐", "└", "┘"] };
        let edge = |l, r| format!(" {l}{}{r}", line.repeat(w));
        let row = |r: String| format!(" {side}{r}{side}");
        [edge(tl, tr)].into_iter().chain(rows.into_iter().map(row)).chain([edge(bl, br)]).collect()
    }
}

/// `s` in the middle of `w` columns, spaces before it.
fn middle(s: &str, w: usize) -> String {
    " ".repeat(w.saturating_sub(wide(s)) / 2) + s
}

/// `s` in `w` columns, spaces after it.
fn filled(s: &str, w: usize) -> String {
    let s = fit(s, w);
    let n = w.saturating_sub(wide(&s));
    s + &" ".repeat(n)
}

fn indented(rows: Vec<String>, by: usize) -> impl Iterator<Item = String> {
    rows.into_iter().map(move |r| if r.is_empty() { r } else { " ".repeat(by) + &r })
}

/// The screen as `lines`, from the top left, the cursor hidden: what was there before is gone, and nothing scrolls.
/// In ASCII a cut text ends as a typed line does, a bar's dot is a dash and an arrow is as GRUB has it there.
fn screen(style: Style, mut lines: Vec<String>, rows: usize) -> String {
    lines.truncate(rows.max(1));
    let s = format!("\x1b[H\x1b[?25l{}\x1b[K\x1b[J", lines.join("\x1b[K\n"));
    let ascii = [('…', ">"), ('·', "-"), ('↑', "^"), ('↓', "v"), ('←', "<"), ('→', ">")];
    if style.ascii { ascii.iter().fold(s, |s, (c, a)| s.replace(*c, a)) } else { s }
}

/// The title over a screen, in the middle; with room, a blank row on both sides.
fn head(title: &str, (rows, cols): (usize, usize)) -> Vec<String> {
    let title = middle(&fit(&safe(title).replace('\n', " "), cols.saturating_sub(2)), cols);
    if rows < 16 { vec![title] } else { vec![String::new(), title, String::new()] }
}

/// Whether a hint's keys are arrows.
fn arrows(key: &str) -> bool {
    matches!(key, "← →" | "↑ ↓")
}

/// A hint in text: its key, the pad's button, or both, and what they do. A letter is as it is typed, and the arrows
/// are a word: in text what there is to choose from is in rows. `apart`: other arrows of its row do another thing,
/// and each hint names its two.
fn hint((button, key, what): (String, &str, &str), apart: bool) -> String {
    let key = match (key, key.strip_prefix("Ctrl-")) {
        ("← →", _) if apart => "Left Right".to_string(),
        ("↑ ↓", _) if apart => "Up Down".to_string(),
        (k, _) if arrows(k) => "Arrows".to_string(),
        (_, Some(letter)) => format!("Ctrl-{}", letter.to_lowercase()),
        (k, _) if k.len() == 1 => k.to_lowercase(),
        (k, _) => k.to_string(),
    };
    match (button.as_str(), key.as_str()) {
        ("", k) | (k, "") => format!("{k}: {what}"),
        (b, k) => format!("{k} or {b}: {what}"),
    }
}

/// `keys` on the last of the screen's `rows`, under `s`.
fn with_keys(mut s: Vec<String>, rows: usize, keys: &str, w: usize) -> Vec<String> {
    s.resize(s.len().max(rows.saturating_sub(1)), String::new());
    s.push(format!("  {}", fit(keys, w)));
    s
}

/// `keys` in as many rows of `w` columns as they take, with the buttons of `pad`; under a field (`typing`) only
/// those a keyboard has.
fn keys_rows(keys: &[Shown], pad: Option<&pad::Profile>, typing: bool, w: usize) -> Vec<String> {
    let mut rows: Vec<String> = vec![];
    let keys: Vec<_> = bind::lines(keys, pad).into_iter().filter(|k| !typing || !k.1.is_empty()).collect();
    let apart = keys.iter().filter(|k| arrows(k.1)).count() > 1;
    for hint in keys.into_iter().map(|k| hint(k, apart)) {
        match rows.last_mut() {
            Some(l) if wide(l) + 3 + wide(&hint) <= w => *l += &format!("   {hint}"),
            _ => rows.push(hint),
        }
    }
    rows
}

/// `keys` in a row, as [`keys_rows`] has them.
fn keys_row(keys: &[Shown], pad: Option<&pad::Profile>, typing: bool) -> String {
    keys_rows(keys, pad, typing, usize::MAX).pop().unwrap_or_default()
}

/// The keys of a menu in `keys`' state, [`bind::MENU`]'s, in sentences, as under GRUB's frame: each hint's key and
/// button, and what its word is there.
fn sentences(pad: Option<&pad::Profile>, keys: u8) -> String {
    let (mut arrows, mut each) = ("Use the ↑ and ↓ keys to choose an entry.".to_string(), vec![]);
    for (button, key, what) in bind::lines(&bind::MENU.hints(keys), pad) {
        let what = match what {
            "choose" => continue,
            "change" => {
                arrows += " Use the ← and → keys to change it.";
                continue;
            }
            "boot" | "pick" => &format!("{what} the highlighted entry"),
            "versions" => "see its other versions",
            "edit" => "edit its options first",
            "commands" => "open the command line",
            "back" => "go back",
            w => w,
        };
        let key = if key.len() == 1 { format!("`{}'", key.to_lowercase()) } else { key.to_string() };
        let by = if button.is_empty() { String::new() } else { format!(" ({button})") };
        each.push(format!("{key}{by} to {what}"));
    }
    let last = each.pop().unwrap_or_default();
    let each = if each.is_empty() { last } else { format!("{} or {last}", each.join(", ")) };
    format!("{arrows}\nPress {each}.")
}

/// The menu in text for a terminal `rows` by `cols`. Its rows stay where they are whatever is picked, and with a bar
/// whatever it says.
fn text(
    style: Style,
    (rows, cols): (usize, usize),
    pad: Option<&pad::Profile>,
    title: &str,
    about: &str,
    items: &[Item],
    sel: usize,
    under: Option<Under>,
    notes: &[String],
    bar: Option<&BarAt>,
    keys: u8,
) -> String {
    let (w, grub, list) = (text_width(cols), style.grub(), keys & bind::LIST != 0);
    let boot = keys & (bind::LIST | bind::BACK) == 0;
    let one = |s: &str| safe(s).replace('\n', " ");
    // systemd-boot's boot menu has no title.
    let top = if boot && !grub && bar.is_none() { vec![] } else { head(title, (rows, cols)) };

    // What is said for any of the items, for the rows it takes.
    let picked = |i: &Item| bind::on_item(keys, Some(i));
    let help = |i: Option<&Item>| match grub {
        true if rows >= 20 => words(&sentences(pad, i.map_or(keys, picked)), cols.saturating_sub(12).max(20), 6),
        _ => {
            let keys = bind::MENU.hints(i.map_or(keys, picked));
            keys_rows(&keys, pad, false, cols.saturating_sub(2 * PAD + 2))
        }
    };
    let help_rows = items.iter().map(|i| help(Some(i)).len()).max().unwrap_or(1);
    let bar_w = if grub { w } else { w.min(BAR) };
    let bar =
        bar.map_or(vec![], |b| vec![fit(&one(&b.bar.step), bar_w), fit(&text_bar(b, bar_w), bar_w), String::new()]);
    // The countdown's row stays when it stopped.
    let counts = matches!(under, Some(Under::Count(..))) || boot;
    // GRUB's frame and the blank row under it; systemd-boot's line.
    let edges = if grub { 3 } else { 1 };
    let fixed = top.len() + bar.len() + edges + usize::from(counts) + help_rows + notes.len();

    // What the list is about, then what there is to say of the picked one, then the notes leave the list its rows.
    let least = items.len().min(LIST_ROWS).min(rows.saturating_sub(fixed)).max(1);
    let mut spare = rows.saturating_sub(fixed + least);
    let mut asked = vec![];
    if !about.is_empty() && spare > 1 {
        asked = words(about, w, spare - 1);
        asked.push(String::new());
        spare -= asked.len();
    }
    let what = |i: &Item| words(&one(if list { &i.root } else { i.said() }), w, spare.max(1));
    let what: Vec<Vec<String>> = items.iter().map(|i| if spare == 0 { vec![] } else { what(i) }).collect();
    let what_rows = what.iter().map(Vec::len).max().unwrap_or(0);
    let what_wide = what.iter().flatten().map(|l| wide(l)).max().unwrap_or(0);
    spare -= what_rows;
    let mut said = vec![];
    for (i, n) in notes.iter().enumerate() {
        // The boot menu's last is a key's answer: one row, which is there while nothing is said.
        let answer = boot && i + 1 == notes.len();
        let mut rows = words(n, w, if answer { 1 } else { 1 + spare });
        rows.resize(rows.len().max(1), String::new());
        spare = (1 + spare).saturating_sub(rows.len());
        said.extend(rows);
    }
    let room = (least + spare).max(1);

    // The picked one in the middle, but at the list's ends.
    let first = sel.saturating_sub(room / 2).min(items.len().saturating_sub(room));
    let on = list && items.iter().any(|i| i.on);
    let named = |i: &Item| if i.warn { format!("! {}", one(&i.title)) } else { one(&i.title) };
    let ends: Vec<String> = items.iter().map(|i| if list { one(&i.end()) } else { String::new() }).collect();
    let ends_w = ends.iter().map(|e| wide(e)).max().unwrap_or(0).min(w / 3);
    let gap = if ends_w > 0 { PAD } else { 0 };
    let longest = items.iter().map(|i| wide(&named(i))).max().unwrap_or(0);
    let row = |i: usize, inner: usize| {
        let (title, end) = (named(&items[i]), fit(&ends[i], ends_w));
        let room = inner.saturating_sub(gap + ends_w);
        let title = if items[i].drive.is_some() { fit_drive(&title, room) } else { title };
        filled(&title, room) + &" ".repeat(gap + ends_w - wide(&end)) + &end
    };
    let shown = first..(first + room).min(items.len());
    let lit = |i: usize, r: String| if i == sel { format!("\x1b[7m{r}\x1b[0m") } else { r };
    let what = what.into_iter().nth(sel).unwrap_or_default();
    let blank = |n: usize| std::iter::repeat_n(String::new(), n);
    let what_blank = what_rows - what.len();
    let mut help = help(items.get(sel));
    if let Some(Under::Leaving(_)) = under {
        help.fill(String::new());
    }
    let help_blank = help_rows.saturating_sub(help.len());
    let mut count = match under {
        Some(Under::Count(n, _)) => countdown_text(n),
        Some(Under::Leaving(line)) => fit(&one(line), w),
        None => String::new(),
    };
    // Without the countdown's row a menu that ends says it in the first of the keys', and nothing moves.
    if !counts && let Some(first) = help.first_mut().filter(|_| !count.is_empty()) {
        std::mem::swap(first, &mut count);
    }

    let mut s = top;
    if grub {
        let inner = cols.saturating_sub(5).max(20);
        s.extend(indented(asked, PAD));
        s.extend(indented(bar, PAD));
        let mut list: Vec<String> = shown
            .clone()
            .map(|i| {
                let mark = if on { style.mark(items[i].on) } else { "" };
                let star = if i == sel { "*" } else { " " };
                lit(i, format!("{star}{mark}{} ", row(i, inner - 2 - wide(mark))))
            })
            .collect();
        list.resize(room, " ".repeat(inner));
        let mut list = style.framed(list, inner);
        if shown.start > 0 {
            list[1] += "↑";
        }
        if shown.end < items.len() {
            list[room] += "↓";
        }
        s.extend(list);
        s.extend(indented(what, PAD).chain(blank(what_blank + 1)));
        s.extend(indented(help, 2 * PAD).chain(blank(help_blank)));
        s.extend(indented(vec![count], PAD).take(counts.into()));
        s.extend(indented(said, PAD));
        return screen(style, s, rows);
    }
    let inner = (longest + gap + ends_w).min(cols.saturating_sub(2 * PAD + 2));
    let wide_all = inner + 2 * PAD;
    let x = " ".repeat(cols.saturating_sub(wide_all) / 2);
    let mut block: Vec<String> = asked.iter().map(|l| middle(l, cols)).collect();
    block.extend(indented(bar, cols.saturating_sub(bar_w) / 2));
    for i in shown {
        let name = fit(&named(&items[i]), inner);
        let r = match list {
            true => format!("{}{}{}", style.mark(items[i].on), row(i, inner), " ".repeat(PAD)),
            // systemd-boot's, each in the middle.
            false => " ".repeat(PAD) + &filled(&middle(&name, inner), inner) + &" ".repeat(PAD),
        };
        block.push(x.clone() + &lit(i, r));
    }
    let line = (wide_all.max(wide(&count)).max(what_wide) + 2 * PAD).min(cols.saturating_sub(2));
    let line = if matches!(under, Some(Under::Count(..))) || what_rows > 0 { line } else { 0 };
    block.push(middle(&if style.ascii { "-" } else { "─" }.repeat(line), cols));
    block.extend(what.iter().map(|l| middle(l, cols)).chain(blank(what_blank)));
    block.extend([middle(&count, cols)].into_iter().take(counts.into()));
    let foot: Vec<String> = said.iter().chain(&help).map(|l| middle(l, cols)).collect();
    // In the middle of the screen, as far as what is over and under it leaves it there.
    let under = rows.saturating_sub(foot.len() + block.len());
    let at = (rows.saturating_sub(block.len()) / 2).min(under).max(s.len());
    s.resize(at, String::new());
    s.extend(block);
    s.resize(s.len().max(rows.saturating_sub(foot.len())), String::new());
    s.extend(foot);
    screen(style, s, rows)
}

/// The menu in text: a BURG theme's when `kept` has one that shows it, else psboot's own.
pub(super) fn text_menu(
    kept: &mut Kept,
    style: Style,
    size: (usize, usize),
    pad: Option<&pad::Profile>,
    title: &str,
    about: &str,
    items: &[Item],
    sel: usize,
    under: Option<Under>,
    notes: &[String],
    bar: Option<&BarAt>,
    keys: u8,
) -> String {
    // In a theme it is among the notes, which are cut there; a note that says nothing keeps a row only in psboot's own.
    let apart = if about.is_empty() { vec![] } else { words(about, size.1 * 2 / 5, size.0 / 3) };
    let (left, leaving) = match under {
        Some(Under::Count(n, part)) => (Some((n, part)), None),
        Some(Under::Leaving(line)) => (None, Some(line.to_string())),
        None => (None, None),
    };
    let all: Vec<String> = notes.iter().filter(|n| !n.is_empty()).cloned().chain(apart).chain(leaving).collect();
    kept.frame(size, title, items, sel, left, &all, bar, keys)
        .unwrap_or_else(|| text(style, size, pad, title, about, items, sel, under, notes, bar, keys))
}

/// The characters a row of text holds on a terminal `cols` wide, inside its margins.
pub(super) fn text_width(cols: usize) -> usize {
    cols.saturating_sub(4).max(20)
}

/// `l` in rows of `w` columns; an empty line is one empty row.
fn cut(l: &str, w: usize) -> Vec<String> {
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

/// Text to read, for a terminal: a tab is four columns.
pub(crate) fn read_safe(l: &str) -> String {
    safe(&l.replace('\t', "    "))
}

/// `text` to read in rows of `w` columns: a line wider than that goes on in the rows under it.
pub(super) fn read_rows(text: &str, w: usize) -> Vec<String> {
    text.lines().flat_map(|l| cut(&read_safe(l), w)).collect()
}

/// The read page on a terminal of `size` (rows, columns), from row `first`: what to write, the first row shown and
/// the rows a page holds. On the last row which rows these are, when there are more, and the keys.
pub(super) fn text_page(
    style: Style,
    size: (usize, usize),
    pad: Option<&pad::Profile>,
    title: &str,
    about: &str,
    text: &str,
    first: usize,
) -> (String, usize, usize) {
    let (per, w) = (size.0.saturating_sub(6).max(1), text_width(size.1));
    let rows = read_rows(text, w);
    let first = first.min(rows.len().saturating_sub(per));
    let of =
        if rows.len() > per { format!("{}-{} of {}   ", first + 1, first + per, rows.len()) } else { String::new() };
    let keys = of + &keys_row(&bind::READ.hints(0), pad, false);
    let mut s = head(&format!("{title}: {about}"), size);
    s.extend(indented(rows.into_iter().skip(first).take(per).collect(), 2));
    (screen(style, with_keys(s, size.0, &keys, w), size.0), first, per)
}

/// A prompt on a terminal of `size` (rows, columns): `label` and `note` in as many rows as they take, a passphrase's
/// dots as stars, which every console font has. `keys` are under the note, with the buttons of `pad`: all of them for
/// a message or question (`typed` None), those a keyboard has for a field.
pub(super) fn text_prompt(
    style: Style,
    size: (usize, usize),
    title: &str,
    label: &str,
    typed: Option<(&str, usize)>,
    caps: bool,
    note: &str,
    keys: &[Shown],
    pad: Option<&pad::Profile>,
) -> String {
    let (rows, cols) = size;
    let w = if style.grub() { cols.saturating_sub(7).max(20) } else { text_width(cols) };
    let keys = fit(&keys_row(keys, pad, typed.is_some()), w);
    let mut under = vec![];
    for part in [words(note, w, rows / 3), if keys.is_empty() { vec![] } else { vec![keys] }] {
        if !part.is_empty() {
            under.push(String::new());
            under.extend(part);
        }
    }
    let mut s = head(title, size);
    // The field and what is under it stay on the screen.
    let room = rows.saturating_sub(s.len() + under.len() + if typed.is_some() { 5 } else { 3 });
    let mut asked = words(label, w, room);
    if let Some((text, at)) = typed {
        let caps = if caps { format!("   [{CAPS}]") } else { String::new() };
        if !asked.is_empty() {
            asked.push(String::new());
        }
        asked.push(caret(&text.replace('•', "*"), at, w.saturating_sub(caps.len())) + &caps);
    }
    if style.grub() {
        let inner = w + 2;
        let row = |r: String| format!(" {r}{}", " ".repeat(inner.saturating_sub(1 + wide(&plain(&r)))));
        s.extend(style.framed(asked.into_iter().map(row).collect(), inner));
        s.extend(indented(under, PAD));
    } else {
        s.extend(indented([asked, under].concat(), 2));
    }
    screen(style, s, rows)
}

/// The entry editor: its `lines` from `first`, the caret at char `at.1` of line `at.0`; under them those of its
/// `keys` a keyboard has, with the buttons of `pad`, and a note.
pub(super) fn text_entry(
    style: Style,
    size: (usize, usize),
    title: &str,
    lines: &[String],
    at: (usize, usize),
    keys: &[Shown],
    pad: Option<&pad::Profile>,
    note: &str,
) -> String {
    let (rows, cols) = size;
    let mut s = head(title, size);
    let w = if style.grub() { cols.saturating_sub(7).max(20) } else { text_width(cols) };
    let keys = keys_rows(keys, pad, true, w);
    // The keys and the note, a blank row before each; GRUB's frame.
    let room = rows.saturating_sub(s.len() + 3 + keys.len() + if style.grub() { 2 } else { 0 }).max(1);
    let first = at.0.saturating_sub(room - 1).min(lines.len().saturating_sub(room));
    let shown = lines.iter().enumerate().skip(first).take(room);
    let shown =
        shown.map(|(i, l)| if i == at.0 { caret(l, at.1, w) } else { line::window(&safe(l), 0, w).0 }).collect();
    let mut shown: Vec<String> = shown;
    if style.grub() {
        shown.resize(room, String::new());
        let row = |r: String| format!(" {r}{}", " ".repeat((w + 1).saturating_sub(wide(&plain(&r)))));
        s.extend(style.framed(shown.into_iter().map(row).collect(), w + 2));
    } else {
        s.extend(indented(shown, 2));
    }
    let note = fit(&safe(note).replace('\n', " "), w);
    let under = [vec![String::new()], keys, vec![String::new(), note]].concat();
    s.extend(indented(under, if style.grub() { PAD } else { 2 }));
    screen(style, s, rows)
}

/// The command line: `rows` of output and the line typed, if one is; on the last row its keys, a keyboard's, which
/// is what types here.
pub(super) fn text_console(
    style: Style,
    size: (usize, usize),
    title: &str,
    rows: &[String],
    typed: Option<String>,
) -> String {
    let mut s = head(title, size);
    s.extend(indented(rows.iter().map(|r| safe(r)).chain(typed).collect(), 2));
    let keys = keys_row(&bind::CONSOLE.screen.hints(0), None, true);
    screen(style, with_keys(s, size.0, &keys, text_width(size.1)), size.0)
}

/// `s` without the marks of a [`caret`].
fn plain(s: &str) -> String {
    s.replace("\x1b[7m", "").replace("\x1b[0m", "")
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

/// [`fit`] for a row that ends with a drive's name, "<model> (<device>)": the device stays, which alone tells two drives
/// of one model apart.
fn fit_drive(s: &str, w: usize) -> String {
    match s.rfind(" (") {
        Some(at) if wide(s) > w && wide(&s[at..]) < w => fit(&s[..at], w - wide(&s[at..]) - 1) + "…" + &s[at..],
        _ => fit(s, w),
    }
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

    const SD: Style = Style { theme: Text::SystemdBoot, ascii: false };
    const GRUB: Style = Style { theme: Text::Grub, ascii: false };
    const COUNT: Option<Under> = Some(Under::Count(5, 0.5));

    /// The rows of a screen without their escapes, which it has at its start, its ends of rows and its end.
    fn rows(s: &str) -> Vec<String> {
        let s = s.strip_prefix("\x1b[H\x1b[?25l").unwrap().strip_suffix("\x1b[K\x1b[J").unwrap();
        s.split("\x1b[K\n").map(|l| plain(l).trim_end().to_string()).collect()
    }

    /// Only the passphrase's dots become stars; a note's lines are each indented and wrapped.
    #[test]
    fn text_prompts() {
        let note = format!("• {}\nnext", "n".repeat(40));
        let s =
            text_prompt(SD, (25, 30), "• Disk •", "Passphrase for\nsda2", Some(("•••", 3)), false, &note, &[], None);
        assert!(s.contains("  ***\x1b[7m \x1b[0m\x1b[K\n"));
        let (a, b) = (format!("  {}", "n".repeat(26)), format!("  {}", "n".repeat(14)));
        assert_eq!(
            rows(&s),
            ["", "           • Disk •", "", "  Passphrase for", "  sda2", "", "  ***", "", "  •", &a, &b, "  next"]
        );
        let ko = "한국어 노트가 아주 깁니다 정말로 깁니다";
        let s = rows(&text_prompt(SD, (25, 30), "T", "", Some(("", 0)), true, ko, &[], None));
        assert_eq!(s[3..], ["      [Caps Lock]", "", "  한국어 노트가 아주 깁니다", "  정말로 깁니다"]);
        // In GRUB's frame, which a wide character does not push.
        let s = rows(&text_prompt(GRUB, (25, 30), "T", "암호", Some(("•", 1)), false, "Why", &[], None));
        assert_eq!(s[3], format!(" ┌{}┐", "─".repeat(25)));
        assert_eq!(
            s[4..],
            [
                " │ 암호                    │",
                " │                         │",
                " │ *                       │",
                &format!(" └{}┘", "─".repeat(25)),
                "",
                "   Why"
            ]
        );
        // More to ask than there is room for leaves the field there.
        for style in [SD, GRUB] {
            let s = text_prompt(style, (12, 40), "T", &"word ".repeat(200), Some(("ab", 2)), false, "Why", &[], None);
            assert!(rows(&s).len() <= 12 && s.contains("ab\x1b[7m") && s.contains("Why"), "{s:?}");
        }
    }

    /// A field names the keys a keyboard has, the one that shows a passphrase too.
    #[test]
    fn text_prompts_name_their_keys() {
        let pad = pad::parse("id *\nsouth cross\nselect Share\n");
        let say = |state, note: &str, pad| {
            let keys = bind::LINE.screen.hints(state);
            rows(&text_prompt(SD, (25, 80), "T", "Key", Some(("ab", 2)), false, note, &keys, pad))
        };
        assert_eq!(say(bind::SECRET, "", None)[5..], ["  ab", "", "  Tab: show   Enter: OK   Esc: back"]);
        let s = say(bind::SECRET | bind::SEEN | bind::SKIP, "Why", pad.as_ref());
        assert_eq!(s[6..], ["", "  Why", "", "  Tab or Share: hide   Enter: OK   Esc: skip"]);
    }

    /// A message has no field; it and a question name their keys, and a pad's buttons with one.
    #[test]
    fn text_messages() {
        let pad = pad::parse("id *\nsouth cross\neast circle\n");
        let say = |note: &str, keys: &[Shown], pad| {
            rows(&text_prompt(SD, (25, 80), "T", "Gone", None, true, note, keys, pad))[3..].to_vec()
        };
        assert_eq!(say("Why\nso", &[], None), ["  Gone", "", "  Why", "  so"]);
        assert_eq!(say("", &bind::TELL.hints(0), None), ["  Gone", "", "  Enter: OK"]);
        assert_eq!(
            say("Why", &bind::CONFIRM.hints(0), pad.as_ref()),
            ["  Gone", "", "  Why", "", "  Arrows or dpad: choose   Enter or cross: pick   Esc or circle: back"]
        );
    }

    const KEYS: &str = "Left Right: move   Up Down: line   Ctrl-x: boot   Esc: discard";

    /// The line with the caret stays on the screen, and the keys and the note under the lines.
    #[test]
    fn the_editor_in_text() {
        let lines: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
        for (style, size) in [(SD, (25, 80)), (GRUB, (25, 80)), (GRUB, (12, 40))] {
            let keys = bind::ENTRY.screen.hints(0);
            let s = text_entry(style, size, "psboot: Fedora", &lines, (30, 2), &keys, None, "Why");
            assert!(s.contains("li\x1b[7mn\x1b[0me 30"), "{s:?}");
            let r = rows(&s);
            assert!(r.len() <= size.0 && r.iter().all(|l| wide(l) < size.1), "{r:?}");
            let n = if size.1 < 80 { 2 } else { 1 };
            let (keys, note) = r[r.len() - 2 - n..].split_at(n);
            assert_eq!(keys.iter().map(|l| l.trim()).collect::<Vec<_>>().join("   "), KEYS);
            assert_eq!(note.iter().map(|l| l.trim()).collect::<Vec<_>>(), ["", "Why"]);
        }
        // With the command line a key away and a pad, in as many rows as that takes.
        let pad = pad::parse("id *\nstart Options\neast circle\nselect Share\n");
        let keys = bind::ENTRY.screen.hints(bind::SHELL);
        let r = rows(&text_entry(SD, (25, 80), "T", &lines, (0, 0), &keys, pad.as_ref(), "Why"));
        assert_eq!(
            r[r.len() - 4..],
            [
                "  Left Right: move   Up Down or Share: line   Ctrl-x or Options: boot",
                "  Ctrl-c: commands   Esc or circle: discard",
                "",
                "  Why"
            ]
        );
    }

    /// A line wider than the terminal takes the rows under it, and the page counts them.
    #[test]
    fn text_page_wraps() {
        let long = "x".repeat(50);
        let text = format!("one\n{long}\n\ttwo\nthree\nfour");
        let (s, first, per) = text_page(SD, (10, 24), None, "Log", "kmsg", &text, 0);
        assert_eq!((first, per), (0, 4));
        let x = format!("  {}", "x".repeat(20));
        assert_eq!(rows(&s)[..5], ["       Log: kmsg", "  one", &x, &x, "  xxxxxxxxxx"]);
        // The last page ends with the last row.
        let (s, first, _) = text_page(SD, (10, 24), None, "Log", "kmsg", &text, usize::MAX);
        assert_eq!(first, 3);
        assert_eq!(rows(&s)[1..5], ["  xxxxxxxxxx", "      two", "  three", "  four"]);
    }

    /// The last row names the keys, a pad's too, and says which rows of a page are shown when there are more.
    #[test]
    fn the_page_and_the_command_line_name_their_keys() {
        let pad = pad::parse("id *\nsouth cross\nl1 L1\nr1 R1\n");
        let page = |text: &str, pad| rows(&text_page(SD, (10, 80), pad, "Log", "kmsg", text, 2).0);
        assert_eq!(page("1\n2\n3\n4\n5\n6\n7", None)[5..], ["", "", "", "", "  3-6 of 7   Arrows: scroll   Enter: OK"]);
        assert_eq!(page("1", pad.as_ref())[9], "  Arrows or dpad: scroll   L1 R1: page   Enter or cross: OK");
        let s = rows(&text_console(SD, (10, 80), "Commands", &["out".into()], Some("> ls".into())));
        assert_eq!(s[1..3], ["  out", "  > ls"]);
        assert_eq!(s[9], "  Tab: complete   Arrows: earlier   PgUp PgDn: scroll   Enter: run   Esc: menu");
        // A serial line has no arrows: the help's first row names them as GRUB does there.
        let ascii = Style { ascii: true, ..SD };
        let s = text_page(ascii, (25, 80), None, "psboot", "Keys", &bind::keys(true, true, true), 0).0;
        assert!(s.is_ascii() && s.contains("  ^ v < > k j "), "{s:?}");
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
        for style in [SD, GRUB] {
            let keys = bind::BACK | bind::COMMANDS | bind::LIST;
            let s = text(style, (25, 50), None, &title, "", &items, 9, None, &[], None, keys);
            assert!(rows(&s).iter().all(|l| wide(l) < 50), "{s:?}");
        }
        let s = rows(&text(GRUB, (25, 50), None, "T", "", &items, 9, None, &[], None, bind::LIST));
        assert!(s[4..7].iter().all(|l| wide(l) == 48 && l.ends_with('│')), "{s:?}");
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
        // What the installer says is no escape sequence on the terminal.
        assert_eq!(text_bar(&at("", None, "5 MB\x1b[2J", 0.0), 12), "[==        ]  5 MB?[2J");
        // One that moves: across and back, as wide each time.
        let moving: Vec<String> = (0..16).map(|t| text_bar(&at("", None, "5 MB", t as f32), 22)).collect();
        assert_eq!(moving[0], "[=====               ]  5 MB");
        assert_eq!(moving[15], "[               =====]  5 MB");
        assert!(moving.iter().all(|m| m.len() == moving[0].len()));
    }

    /// The keys it names are the ones the menu takes: `c` only where it is the command line's.
    #[test]
    fn the_menus_keys_in_text() {
        let hints = |keys, w| keys_rows(&bind::MENU.hints(keys), None, false, w);
        assert_eq!(hints(bind::COMMANDS, 80), ["Arrows: choose   Enter: boot   c: commands"]);
        assert_eq!(hints(bind::BACK, 80), ["Arrows: choose   Enter: pick   Esc: back"]);
        assert_eq!(hints(bind::BACK | bind::COMMANDS, 80), ["Arrows: choose   Enter: pick   Esc: back   c: commands"]);
        assert_eq!(hints(bind::BACK | bind::COMMANDS, 39), ["Arrows: choose   Enter: pick", "Esc: back   c: commands"]);
        // Which arrows change the picked row is said apart from the ones that choose.
        let picks = bind::BACK | bind::LIST | bind::PICKS;
        assert_eq!(hints(picks, 80), ["Up Down: choose   Left Right: change   Enter: pick   Esc: back"]);
        let pad = pad::parse("id *\nsouth cross\nnorth triangle\n");
        assert_eq!(
            sentences(pad.as_ref(), bind::COMMANDS | bind::EDIT),
            "Use the ↑ and ↓ keys to choose an entry.\nPress Enter (cross) to boot the highlighted entry, `e' \
             (triangle) to edit its options first or `c' to open the command line."
        );
        assert_eq!(
            sentences(None, picks | bind::CANCEL),
            "Use the ↑ and ↓ keys to choose an entry. Use the ← and → keys to change it.\nPress Enter to pick the \
             highlighted entry or Esc to cancel."
        );
        // On a serial line the arrows are GRUB's there.
        let sized = [Item { picks: vec![Default::default()], ..Item::default() }];
        let s = text(Style { ascii: true, ..GRUB }, (25, 80), None, "T", "", &sized, 0, None, &[], None, bind::LIST);
        assert!(
            s.is_ascii() && s.contains("Use the ^ and v keys to choose an entry. Use the < and > keys to"),
            "{s:?}"
        );
    }

    /// The row Cancel is on, whatever the bar says and however much of it there is.
    #[test]
    fn cancel_stays_in_its_row() {
        let items = [
            Item { title: "Cancel".into(), root: "Stop the install".into(), ..Default::default() },
            Item { title: "Log".into(), ..Default::default() },
        ];
        let long = "a step that says a lot more than the screen has room for, ".repeat(4);
        let bars = [
            at("Getting ready", None, "", 0.0),
            at("Downloading the image", Some(0.41), "1.2 of 2.9 GB · 31 MB/s", 0.4),
            at(&long, Some(1.0), &long, 1.0),
            at("Installing the image", None, "2.7 GB", 7.0),
            at("", None, "", 3.0),
        ];
        for style in [SD, GRUB] {
            let row = |b: &BarAt, sel| {
                let s =
                    rows(&text(style, (25, 80), None, "Installing", "", &items, sel, None, &[], Some(b), bind::BACK));
                assert!(s.iter().all(|l| wide(l) < 80), "{s:?}");
                s.iter().position(|l| l.contains("Cancel")).unwrap()
            };
            let at: Vec<usize> = bars.iter().flat_map(|b| [row(b, 0), row(b, 1)]).collect();
            assert!(at.iter().all(|&r| r == at[0]), "{at:?}");
        }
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
        let of = |style, sel| rows(&text(style, (20, 60), None, "Wi-Fi", "", &items, sel, None, &[], None, bind::LIST));
        let s = of(SD, 2);
        assert_eq!(s[7], "               ► Home    Connected, locked");
        assert_eq!(s[8..10], ["                 Cafe", "                 Other"]);
        assert_eq!((s[10].trim(), s[11].trim()), ("─".repeat(37).as_str(), "Type its name"));
        // The rows stay when one with nothing more to say is picked.
        assert_eq!((&of(SD, 0)[..11], of(SD, 0)[11].as_str()), (&s[..11], ""));
        let s = of(GRUB, 2);
        assert_eq!(s[4], format!(" │  ► Home{}Connected, locked │", " ".repeat(29)));
        assert!(s[6].starts_with(" │*   Other") && s.contains(&"   Type its name".to_string()), "{s:?}");
    }

    #[test]
    fn two_drives_of_one_model() {
        let of = |dev: &str| Item {
            title: format!("Erase the whole drive: Samsung SSD 970 EVO Plus 1TB ({dev})"),
            value: "All, 499 GB".into(),
            drive: Some(crate::menu::Drive { name: String::new(), value: String::new(), parts: vec![] }),
            ..Item::default()
        };
        let items = [of("nvme0n1"), of("nvme1n1")];
        for style in [SD, GRUB] {
            let s = text(style, (25, 80), None, "Where?", "", &items, 0, None, &[], None, bind::BACK | bind::LIST);
            for dev in ["… (nvme0n1) ", "… (nvme1n1) "] {
                assert!(rows(&s).iter().any(|r| r.contains(dev) && r.contains("All, 499 GB")), "{dev}: {s}");
            }
        }
    }

    /// What an erase destroys is there in full, the list's last rows giving way to it, and `…` where it cannot be.
    #[test]
    fn what_a_list_says_wraps() {
        let gone =
            "All on it is erased: EFI system partition, Microsoft reserved partition, Windows, Windows RE, Data.";
        let items: Vec<Item> =
            (0..20).map(|i| Item { title: format!("Row {i}"), root: gone.into(), ..Item::default() }).collect();
        for style in [SD, GRUB] {
            let of = |size: (usize, usize), about: &str, items: &[Item]| -> Vec<String> {
                let s = text(style, size, None, "Erase?", about, items, 0, None, &[], None, bind::BACK | bind::LIST);
                let all: Vec<String> = rows(&s).iter().map(|l| l.trim().to_string()).collect();
                assert!(all.len() <= size.0, "{all:?}");
                all
            };
            let all = of((25, 80), "", &items).join(" ");
            assert!(all.contains(gone) && all.contains("Row 8") && !all.contains("Row 19"), "{all}");
            let asked = of((25, 80), gone, &[Item::default(), Item::default()]);
            assert!(asked.join(" ").contains(gone), "{asked:?}");
            let small = of((14, 40), &gone.repeat(3), &items);
            assert!(small.iter().any(|l| l.ends_with('…')) && small.join(" ").contains("Row 0"), "{small:?}");
        }
    }

    /// A note is there to its end, and what is picked with it; one with no room for it says so.
    #[test]
    fn long_notes_wrap() {
        let long = "Plugins for another version of psboot are left out: wifi, remote, theme-tools. Replace their .psb files \
                    with the ones of this version.";
        let notes = [long.to_string(), "Wi-Fi: off".to_string()];
        let items: Vec<Item> = (0..30).map(|i| Item { title: format!("Row {i}"), ..Item::default() }).collect();
        for style in [SD, GRUB] {
            let of = |size: (usize, usize)| -> String {
                let s = text(style, size, None, "psboot", "", &items, 20, COUNT, &notes, None, bind::COMMANDS);
                let all = rows(&s);
                assert!(all.len() <= size.0, "{all:?}");
                all.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ")
            };
            for size in [(25, 80), (24, 80), (30, 100)] {
                let all = of(size);
                assert!(all.contains(long) && all.contains("Row 20") && all.contains("Wi-Fi: off"), "{all}");
            }
            let small = of((10, 40));
            assert!(small.contains('…') && small.contains("Row 20"), "{small}");
        }
    }

    /// A terminal of any size, a serial console's 0 columns too.
    #[test]
    fn any_size() {
        let mut items = sample();
        (items[0].value, items[0].on) = ("a value".into(), true);
        for (rows, cols) in (0..30).step_by(3).flat_map(|r| (0..90).step_by(7).map(move |c| (r, c))) {
            for style in [SD, GRUB] {
                for keys in [bind::COMMANDS, bind::LIST | bind::BACK] {
                    let b = bar();
                    text(style, (rows, cols), None, "T", "About", &items, 5, COUNT, &notes(), Some(&b), keys);
                }
                text_prompt(style, (rows, cols), "T", "Key", Some(("ab", 2)), true, "Why", &[], None);
                let keys = bind::ENTRY.screen.hints(bind::SHELL);
                text_entry(style, (rows, cols), "T", &["linux".into()], (0, 2), &keys, None, "Why");
            }
        }
    }

    /// As systemd-boot's menu: the entries in the middle, a line and the countdown under them.
    #[test]
    fn as_systemd_boot() {
        let of =
            |sel, left| text(SD, (20, 60), None, "psboot", "", &sample(), sel, left, &notes(), None, bind::COMMANDS);
        let s = of(1, COUNT);
        assert!(s.contains("\x1b[7m    Ubuntu 24.04     \x1b[0m"), "{s:?}");
        let want = "




                      Fedora Linux 43
                       Ubuntu 24.04
                         Debian 13
                        Arch Linux
                      ! Network boot
                           Wi-Fi
                           Power
        ───────────────────────────────────────────
                            SSD
           Booting the highlighted entry in 5 s.


                Network: eth0: 192.168.7.20
                         Wi-Fi: off
    Arrows: choose   Enter: boot   e: edit   c: commands";
        assert_eq!(rows(&s).join("\n"), want);
        // The entries stay where they are without the countdown, and with one picked that says nothing more.
        assert_eq!(rows(&of(6, None))[..12], rows(&s)[..12]);
        // A note that says nothing keeps its row: the notes over the keys stay when a key's answer comes there.
        let with = |last: &str| {
            let notes = [notes()[0].clone(), last.to_string()];
            rows(&text(SD, (20, 60), None, "psboot", "", &sample(), 1, COUNT, &notes, None, bind::COMMANDS))
        };
        assert_eq!((&with("")[..18], with("")[18].as_str()), (&with("Menu timeout set to 6s.")[..18], ""));
        // A firmware's console has neither the mark of a cut note nor a bar's dot.
        let ascii = Style { ascii: true, ..SD };
        let long = ["Plugins for another version of psboot are left out. ".repeat(20)];
        let s = text(ascii, (20, 60), None, "psboot", "", &sample(), 1, None, &long, Some(&bar()), 0);
        assert!(s.is_ascii() && s.contains("left out.>\x1b[K") && s.contains("41% - 1.2 of"), "{s:?}");
    }

    /// As GRUB 2's: a title, the entries in a frame as high as there is room for, the keys in sentences under it.
    #[test]
    fn as_grub() {
        let of = |style, rows, sel| {
            text(style, (rows, 60), None, "psboot", "", &sample(), sel, COUNT, &notes(), None, bind::COMMANDS)
        };
        let s = of(GRUB, 24, 1);
        assert!(s.contains(&format!(" │\x1b[7m*Ubuntu 24.04{}\x1b[0m│", " ".repeat(42))), "{s:?}");
        let title = middle("psboot", 60);
        let want = "
 ┌───────────────────────────────────────────────────────┐
 │ Fedora Linux 43                                       │
 │*Ubuntu 24.04                                          │
 │ Debian 13                                             │
 │ Arch Linux                                            │
 │ ! Network boot                                        │
 │ Wi-Fi                                                 │
 │ Power                                                 │
 │                                                       │
 │                                                       │
 │                                                       │
 └───────────────────────────────────────────────────────┘
   SSD

      Use the ↑ and ↓ keys to choose an entry.
      Press Enter to boot the highlighted entry, `e'
      to edit its options first or `c' to open the
      command line.
   Booting the highlighted entry in 5 s.
   Network: eth0: 192.168.7.20
   Wi-Fi: off";
        assert_eq!(rows(&s).join("\n"), format!("\n{title}\n{want}"));
        // A note that says nothing keeps its row: the frame is as high when a key's answer comes there.
        let with = |last: &str| {
            let notes = [notes()[0].clone(), last.to_string()];
            rows(&text(GRUB, (24, 60), None, "psboot", "", &sample(), 1, COUNT, &notes, None, bind::COMMANDS))
        };
        assert_eq!(with("")[..22], with("Menu timeout set to 6s.")[..22]);
        // An answer longer than a row is cut to it.
        let long = with(&"Preferred boot entry selected: 0123456789abcdef. ".repeat(3));
        assert_eq!((&long[..23], long.len()), (&with("")[..23], 24));
        assert!(long[23].ends_with('…'), "{long:?}");
        // More than fit: the picked one in the middle, an arrow where there are others.
        let s = rows(&of(GRUB, 12, 3));
        assert_eq!(s.iter().filter(|l| l.ends_with('↑') || l.ends_with('↓')).count(), 2, "{s:?}");
        assert!(of(Style { ascii: true, ..GRUB }, 24, 1).is_ascii());
    }

    /// Without a BURG theme, or with one that leaves the menu to psboot, the text menu is psboot's own.
    #[test]
    fn the_text_menu_without_a_burg_theme() {
        let mut none = Kept::default();
        none.load(|| None);
        let s = text_menu(&mut none, GRUB, (25, 80), None, "psboot", "", &sample(), 1, COUNT, &notes(), None, 0);
        assert_eq!(s, text(GRUB, (25, 80), None, "psboot", "", &sample(), 1, COUNT, &notes(), None, 0));
        let s = text_menu(
            &mut none,
            GRUB,
            (24, 60),
            None,
            "Installing",
            "",
            &sample(),
            0,
            None,
            &[],
            Some(&bar()),
            bind::BACK,
        );
        assert_eq!(s, text(GRUB, (24, 60), None, "Installing", "", &sample(), 0, None, &[], Some(&bar()), bind::BACK));
    }

    /// The line of a menu that ends is where the countdown was and the keys are gone; in a theme it is a note.
    #[test]
    fn a_menu_that_ends_says_what_comes() {
        let line = Some(Under::Leaving("Opening Advanced"));
        for style in [GRUB, SD] {
            let at = |under| {
                rows(&text(style, (25, 80), None, "psboot", "", &sample(), 1, under, &notes(), None, bind::COMMANDS))
            };
            let (counts, ends) = (at(COUNT), at(line));
            let y = counts.iter().position(|r| r.contains("Booting the")).unwrap();
            assert_eq!(ends[y].trim(), "Opening Advanced");
            let row = |of: &[String], what| of.iter().position(|r| r.contains(what)).unwrap();
            for what in ["Fedora Linux 43", "SSD", "Network: eth0", "Wi-Fi: off"] {
                assert_eq!(row(&counts, what), row(&ends, what), "{what}");
            }
            let keys = |of: &[String]| of.iter().any(|r| r.contains("Enter"));
            assert!(keys(&counts) && !keys(&ends), "{ends:?}");
            // A list has no countdown: the line takes the row of the keys.
            let list = bind::BACK | bind::LIST;
            let at = |under| rows(&text(style, (24, 80), None, "T", "", &sample(), 1, under, &[], None, list));
            let (was, ends) = (at(None), at(line));
            let moved: Vec<_> = was.iter().zip(&ends).filter(|(a, b)| a != b).map(|(_, b)| b.trim()).collect();
            assert_eq!(
                (moved.iter().filter(|r| !r.is_empty()).count(), was.len()),
                (1, ends.len()),
                "{was:?} {ends:?}"
            );
            assert!(moved.contains(&"Opening Advanced"));
        }
        let themes = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/burg/themes");
        let mut kept = Kept::default();
        kept.load(|| crate::tree::screen::Loaded::get(&themes, "plain"));
        let s = text_menu(&mut kept, GRUB, (25, 80), None, "psboot", "", &sample(), 1, line, &[], None, 0);
        assert!(s.contains("Opening Advanced") && s.contains("CHOOSE A SYSTEM"));
    }

    /// A BURG theme draws it from its tree, in cells.
    #[test]
    fn the_text_menu_with_a_burg_theme() {
        let themes = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/burg/themes");
        let mut kept = Kept::default();
        kept.load(|| crate::tree::screen::Loaded::get(&themes, "plain"));
        let s = text_menu(&mut kept, GRUB, (25, 80), None, "psboot", "", &sample(), 1, COUNT, &notes(), None, 0);
        assert!(s.starts_with("\x1b[H\x1b[?25l") && s.ends_with("\x1b[J"));
        assert!(s.contains("CHOOSE A SYSTEM") && s.contains("╔") && !s.contains("Arrows: choose"));
    }
}
