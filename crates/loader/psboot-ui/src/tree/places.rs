//! psboot's own parts in a native tree: the corner tools, the notes and the key hints as clones of their
//! templates in their places, the data a node binds, the states and `when` conditions psboot knows on the boot
//! menu, and the built-in tree's places grafted into a theme that has none of its own.
use super::layout::Rect;
use super::menu::{Entry, Item as Placed, Menu, choose_class, too_many};
use super::node::{BUILT_MAX, Node};
use super::screen::said;
use super::state::{self, FOCUS, HOVER, OFF, WARN};
use super::value::{Kind, Sheet, set_parm};
use crate::menu::{BarAt, Item, MARKS, PartKind, Steps};

/// The most notes, hints and corner tools put in their places.
pub const NOTES_MAX: usize = 8;
pub const HINTS_MAX: usize = 12;
pub const TOOLS_MAX: usize = 16;
/// The most steps shown, and the most partitions of a drive.
pub const STEPS_MAX: usize = 12;
pub const PARTS_MAX: usize = 24;
/// The least of a bar a partition takes, so that it is seen.
const PART_LEAST: f64 = 0.012;
/// The most places of one kind that get the notes.
pub const PLACES_MAX: usize = 4;

/// The places a native theme must have, grafted from the built-in tree where its screen has none.
pub const REQUIRED: [&str; 5] = ["__title__", "__notes__", "__hints__", "__timeout__", "__bar__"];

/// What a node may `bind`: on a text, the text psboot shows; on a progress widget, how much of it is done.
pub const BINDS: &[(&str, Bound)] = &[
    ("menu.title", Bound::Text),
    ("menu.about", Bound::Text),
    ("steps.title", Bound::Text),
    ("picked.title", Bound::Text),
    ("picked.root", Bound::Text),
    ("countdown.seconds", Bound::Text),
    ("countdown.text", Bound::Text),
    ("countdown.part", Bound::Part),
    ("bar.step", Bound::Text),
    ("bar.says", Bound::Text),
    ("bar.part", Bound::Part),
    ("ask.title", Bound::Text),
    ("ask.text", Bound::Text),
];

/// What a bound name gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Text,
    Part,
}

/// What psboot shows on the boot menu now, for a native tree's places, binds and conditions.
pub(crate) struct Now<'a> {
    pub title: &'a str,
    /// [`crate::Menu::about`].
    pub about: &'a str,
    pub items: &'a [Item],
    pub sel: usize,
    /// The countdown's whole seconds left, and whether it runs.
    pub seconds: Option<u64>,
    pub counting: bool,
    pub notes: &'a [String],
    pub bar: Option<&'a BarAt>,
    /// A menu to go back from, without a bar.
    pub back: bool,
    pub hints: Vec<super::ask::Line<'a>>,
    /// A pad is there.
    pub pad: bool,
    /// The picked entry's root goes in rows under its name.
    pub rows: bool,
    /// The most rows any entry's root takes under its name, 0 to 3.
    pub rows_most: usize,
    /// The entries are a list: the root's `list` or `steps` is what is filled.
    pub list: bool,
    /// [`crate::Menu::steps`], where the root's `steps` is what is filled.
    pub steps: Option<&'a Steps>,
}

/// Whether item `i` begins a section: it has one, and the item before has another.
fn heads(items: &[Item], i: usize) -> bool {
    let of = |i: usize| items.get(i).map(|it| it.section.as_str()).unwrap_or_default();
    !of(i).is_empty() && (i == 0 || of(i - 1) != of(i))
}

/// Whether item `i` is the first on its drive.
fn on_drive(items: &[Item], i: usize) -> bool {
    let of = |i: usize| items.get(i).and_then(|it| it.drive.as_ref()).map(|d| &d.name);
    of(i).is_some() && (i == 0 || of(i - 1) != of(i))
}

impl Now<'_> {
    /// The step of `item`, past the entries as [`fill`] counts them: its place, and what was chosen in it.
    fn step(&self, item: Option<usize>) -> Option<(usize, &Steps, &str)> {
        let (i, s) = (item?.checked_sub(self.items.len())?, self.steps?);
        s.names.get(i).map(|n| (i, s, n.1.as_str()))
    }

    /// A flag of [`state::FLAGS`], in item `item` or outside any.
    fn flag(&self, name: &str, item: Option<usize>) -> bool {
        match name {
            "item.warn" => item.and_then(|i| self.items.get(i)).is_some_and(|it| it.warn),
            "item.more" => item.and_then(|i| self.items.get(i)).is_some_and(|it| it.more),
            "item.selected" => item == Some(self.sel),
            "item.on" => item.and_then(|i| self.items.get(i)).is_some_and(|it| it.on),
            "item.section" => item.is_some_and(|i| heads(self.items, i)),
            "item.value" => item.and_then(|i| self.items.get(i)).is_some_and(|it| !it.value.is_empty()),
            "item.mark" => item.and_then(|i| self.items.get(i)).is_some_and(|it| !it.marks.is_empty()),
            "item.drive" => item.is_some_and(|i| on_drive(self.items, i)),
            "item.picks" => item.and_then(|i| self.items.get(i)).is_some_and(|it| !it.picks.is_empty()),
            "step.done" => self.step(item).is_some_and(|(i, s, _)| i < s.at),
            "step.value" => self.step(item).is_some_and(|(_, _, v)| !v.is_empty()),
            "steps.done" => self.steps.is_some_and(|s| s.at >= s.names.len()),
            "steps.tiles" => self.steps.is_some_and(|s| s.tiles),
            "list.icons" => self.items.iter().any(|it| !it.look.ids.is_empty() || it.look.icon.is_some()),
            "list.on" => self.items.iter().any(|it| it.on),
            "menu.back" => self.back,
            "menu.about" => !self.about.is_empty(),
            "countdown" => self.counting,
            "bar" => self.bar.is_some(),
            "bar.moving" => self.bar.is_some_and(|b| b.bar.part.is_none()),
            "pad" => self.pad,
            "notes" => !self.notes.is_empty(),
            "tools" => self.items.iter().any(|it| it.tool),
            "picked.rows" => self.rows,
            // `holds` asks for names of `state::FLAGS` only: the rest are the prompt's and the dialog's.
            _ => false,
        }
    }

    fn text(&self, name: &str) -> String {
        let picked = self.items.get(self.sel);
        match name {
            "menu.title" => self.title.to_string(),
            "menu.about" => self.about.to_string(),
            "steps.title" => self.steps.map(|s| s.title.clone()).unwrap_or_default(),
            "picked.title" => picked.map(|it| it.title.clone()).unwrap_or_default(),
            "picked.root" => {
                picked.map(|it| if self.list { it.root.clone() } else { it.said().to_string() }).unwrap_or_default()
            }
            "countdown.seconds" => self.seconds.filter(|_| self.counting).map(|n| n.to_string()).unwrap_or_default(),
            "countdown.text" => match self.seconds.filter(|_| self.counting) {
                Some(n) => crate::out::countdown_text(n),
                None => String::new(),
            },
            _ => bar_text(name, self.bar),
        }
    }
}

/// Whether a node of the subtree of `n` shows the bind `name`.
pub(crate) fn binds(n: &Node, sheet: Sheet, name: &str) -> bool {
    sheet.get(n, "bind").map(str::trim) == Some(name) || n.children.iter().any(|c| binds(c, sheet, name))
}

/// A bar's text bind for `bar`, none when it is not shown.
fn bar_text(name: &str, bar: Option<&BarAt>) -> String {
    match name {
        "bar.step" => bar.map(|b| b.bar.step.clone()).unwrap_or_default(),
        "bar.says" => bar.map(|b| b.bar.says()).unwrap_or_default(),
        _ => String::new(),
    }
}

/// A progress bind's part (`None`: the countdown's own, as BURG draws it) and, for a bar that moves, the seconds
/// since it began.
fn bar_part(name: &str, bar: Option<&BarAt>) -> (Option<f32>, Option<f32>) {
    match name {
        "bar.part" => {
            let at = |b: &BarAt| if b.at.is_finite() { b.at } else { 0.0 };
            let part = bar.filter(|b| b.bar.part.is_some()).map_or(0.0, |b| at(b).clamp(0.0, 1.0));
            (Some(part), bar.filter(|b| b.bar.part.is_none()).map(|b| at(b).max(0.0)))
        }
        _ => (None, None),
    }
}

/// The bar's binds in the subtree of `n` set again for `bar`, as [`fill`] sets them.
pub(crate) fn rebind_bar(n: &mut Node, sheet: Sheet, bar: &BarAt) {
    if let Some(name) = sheet.get(n, "bind").map(str::trim).filter(|b| b.starts_with("bar.")) {
        match Kind::of(&n.name) {
            Some(Kind::Text) => set_text(n, &bar_text(name, Some(bar))),
            Some(Kind::Progressbar | Kind::CircularProgress) => (n.run.part, n.run.clock) = bar_part(name, Some(bar)),
            _ => {}
        }
    }
    for c in &mut n.children {
        rebind_bar(c, sheet, bar);
    }
}

fn set_text(n: &mut Node, t: &str) {
    if n.prop("gfx_text").is_some() {
        n.set("gfx_text", t);
    }
    n.set("text", t);
}

/// The path from `n` to the first node in pre-order whose `id` is `id`, not looking below `skip`.
fn find_outside(n: &Node, id: &str, skip: &[usize]) -> Option<Vec<usize>> {
    fn go(n: &Node, id: &str, skip: &[usize], path: &mut Vec<usize>) -> bool {
        if !skip.is_empty() && path.as_slice() == skip {
            return false;
        }
        if n.prop("id") == Some(id) {
            return true;
        }
        for (i, c) in n.children.iter().enumerate() {
            path.push(i);
            if go(c, id, skip, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    let mut path = vec![];
    go(n, id, skip, &mut path).then_some(path)
}

/// Adds to `out` the path from `n` (at `path`) to each node whose `id` is `id`, not looking below `skip`; at
/// most [`PLACES_MAX`] of them.
fn each_outside(n: &Node, id: &str, skip: &[usize], path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
    if out.len() >= PLACES_MAX || (!skip.is_empty() && path.as_slice() == skip) {
        return;
    }
    if n.prop("id") == Some(id) {
        out.push(path.clone());
    }
    for (i, c) in n.children.iter().enumerate() {
        path.push(i);
        each_outside(c, id, skip, path, out);
        path.pop();
    }
}

/// Copies into a native `root` the built-in tree `base`'s places that its screen lacks ([`REQUIRED`]), each the
/// built-in's node with its attachments, as the screen's last children; and the built-in's `__warn__` into its
/// item template. A countdown inside the item template counts as the screen's. The built-in's node is the one in
/// its `places`, else the one in its screen or item template. The same for its `list`. Returns a line for each.
pub fn graft(root: &mut Node, base: &Node) -> Vec<String> {
    let mut said = graft_in(root, base, base);
    for name in ["list", "steps"] {
        if let (Some(l), Some(b)) = (root.children.iter_mut().find(|c| c.name == name), base.child(name)) {
            said.extend(graft_in(l, b, base).into_iter().map(|s| format!("{name}: {s}")));
        }
    }
    said
}

/// The node `steps` with its tiles in the place of its rows: `__tiles__` as its `__menu__`, `template_tile` as its
/// `template_menuitem`.
pub fn tiled(steps: &Node) -> Node {
    let mut n = steps.clone();
    if n.child("template_tile").is_none() || n.find_id("__tiles__").is_none() {
        return n;
    }
    for (was, id) in [("__menu__", ""), ("__tiles__", "__menu__")] {
        if let Some(at) = n.find_id(was).and_then(|p| n.at_mut(&p)) {
            at.set("id", id);
        }
    }
    n.children.retain(|c| c.name != "template_menuitem");
    if let Some(t) = n.children.iter_mut().find(|c| c.name == "template_tile") {
        t.name = "template_menuitem".into();
    }
    n
}

/// How much of a bar each of `sizes` takes, of 1, none too little to be seen.
fn shares(sizes: &[u64]) -> Vec<f64> {
    let all = sizes.iter().map(|&s| s as f64).sum::<f64>().max(1.0);
    let v: Vec<f64> = sizes.iter().map(|&s| (s as f64 / all).max(PART_LEAST)).collect();
    let sum = v.iter().sum::<f64>().max(1.0);
    v.into_iter().map(|p| p / sum).collect()
}

fn graft_in(root: &mut Node, base: &Node, all: &Node) -> Vec<String> {
    let kept = |id: &str| all.child("places").and_then(|p| p.find_id(id).and_then(|at| p.at(&at))).cloned();
    let mut said = vec![];
    let item_has = |root: &Node, id: &str| {
        root.child("template_menuitem").and_then(|t| t.children.first()).is_some_and(|t| t.find_id(id).is_some())
    };
    let base_screen = base.child("screen");
    for id in REQUIRED {
        let Some(screen) = root.child("screen") else { break };
        if screen.find_id(id).is_some() || (id == "__timeout__" && item_has(root, id)) {
            continue;
        }
        let own = || base_screen.and_then(|s| s.find_id(id).and_then(|p| s.at(&p))).cloned();
        let Some(node) = kept(id).or_else(own) else { continue };
        if let Some(s) = root.children.iter_mut().find(|c| c.name == "screen") {
            s.children.push(node);
            said.push(format!("no {id} in its screen; the built-in one instead"));
        }
    }
    let own = || base.child("template_menuitem").and_then(|t| t.find_id("__warn__").and_then(|p| t.at(&p))).cloned();
    let warn = kept("__warn__").or_else(own);
    if let Some(w) = warn
        && !item_has(root, "__warn__")
        && let Some(t) = root.children.iter_mut().find(|c| c.name == "template_menuitem")
        && let Some(item) = t.children.first_mut()
    {
        item.children.push(w);
        said.push("no __warn__ in its template_menuitem; the built-in one instead".into());
    }
    said
}

/// Whether the native tree `root` has a place in its screen for the corner's `n` tools, and a template for each.
pub fn holds(root: &Node, n: usize) -> bool {
    let template = root.child("template_toolitem").is_some_and(|t| !t.children.is_empty());
    n <= TOOLS_MAX && template && root.child("screen").is_some_and(|s| s.find_id("__tools__").is_some())
}

/// The boot menu as [`Menu::build`] makes it; in a native tree with `__tools__` and `template_toolitem`, the
/// entries from `tools` on (the corner tools, at most [`TOOLS_MAX`]) go there instead of into `__menu__`. `part` is
/// the node of `root` with the screen: `root` itself, or its `list`.
pub fn build(root: &Node, part: &Node, entries: &[Entry], tools: Option<usize>) -> Result<Menu, String> {
    let template = root.child("template_toolitem");
    let n = tools.filter(|&n| n <= entries.len() && entries.len() - n <= TOOLS_MAX && template.is_some());
    let Some(n) = n.filter(|&n| n < entries.len()) else { return Menu::build_in(root, part, entries) };
    let mut m = Menu::build_in(root, part, &entries[..n])?;
    let Some(at) = find_outside(&m.screen, "__tools__", &m.menu) else { return Menu::build_in(root, part, entries) };
    let classes = root.child("class");
    let template = template.map_or(&[][..], |t| &t.children[..]);
    let (each, mut built) = (template.iter().map(Node::count).sum::<usize>(), m.screen.count());
    let Some(target) = m.screen.at_mut(&at) else { return Menu::build_in(root, part, entries) };
    for (k, e) in entries[n..].iter().enumerate() {
        built = built.saturating_add(each);
        if built > BUILT_MAX {
            return Err(too_many());
        }
        let class = choose_class(classes, &e.classes);
        let first = target.children.len();
        for t in template {
            let mut c = t.clone();
            set_parm(&mut c, "title", &e.title);
            if let Some(cl) = &class {
                set_parm(&mut c, "class", cl);
            }
            c.set("index", &(n + k).to_string());
            target.children.push(c);
        }
        // An empty template leaves the tool out: the items stay in psboot's order.
        if target.children.len() == first {
            return Menu::build_in(root, part, entries);
        }
        let mut path = at.clone();
        path.push(first);
        m.items.push(Placed { path, class, command: e.command.clone(), tool: true });
    }
    Ok(m)
}

/// Fills `menu`, built from a native `root` with what psboot shows now: the items' `root` parameter, their
/// states, the notes and the hints in their places, the binds, the countdown inside the picked item when the
/// screen has none of its own, and drops the nodes whose `when` does not hold. `theme` names it in the log.
/// Returns each hint's place among those asked for and the path to its clone.
pub(crate) fn fill(menu: &mut Menu, root: &Node, sheet: Sheet, now: &Now, theme: &str) -> Vec<(usize, Vec<usize>)> {
    for (it, placed) in now.items.iter().zip(&menu.items) {
        let Some(n) = menu.screen.at_mut(&placed.path) else { continue };
        set_parm(n, "root", if now.list { &it.root } else { it.said() });
        if now.list {
            set_parm(n, "value", &it.value);
            set_parm(n, "section", &it.section);
            // The last at the row's end, whether one is before it or not.
            for (k, m) in ["mark2", "mark1"].iter().zip(it.marks.iter().take(MARKS).rev()) {
                set_parm(n, k, &format!("@mark/{m}"));
            }
        }
        if let Some(d) = &it.drive {
            set_parm(n, "drive", &d.name);
            set_parm(n, "drive_value", &d.value);
        }
        let bits = if it.off { OFF } else { 0 } | if it.warn { WARN } else { 0 };
        state::add(n, bits);
        // The warning mark is psboot's own picture unless the theme names one.
        if let Some(w) = n.find_id("__warn__").and_then(|p| n.at_mut(&p))
            && w.name == "image"
            && sheet.get(w, "image").is_none()
        {
            w.set("image", "@warning");
        }
    }
    // The notes and the hints stop where the screen would pass BUILT_MAX.
    let mut room = BUILT_MAX.saturating_sub(menu.screen.count());
    let mut full = false;
    let mut fits = |each: usize| {
        full |= each > room;
        room = room.saturating_sub(each);
        !full
    };
    let mut steps = vec![];
    let mut notes = vec![];
    each_outside(&menu.screen, "__notes__", &menu.menu, &mut vec![], &mut notes);
    if let Some(t) = root.child("template_note") {
        for at in notes {
            let Some(target) = menu.screen.at_mut(&at) else { continue };
            let each: usize = t.children.iter().map(Node::count).sum();
            for note in now.notes.iter().take(NOTES_MAX) {
                if !fits(each) {
                    break;
                }
                for c in &t.children {
                    let mut c = c.clone();
                    set_parm(&mut c, "text", note);
                    target.children.push(c);
                }
            }
        }
    }
    let own = now.steps.and_then(|_| root.child("steps"));
    if let (Some(s), Some(own)) = (now.steps, own) {
        drives(menu, own, now, &mut fits);
        if let Some(at) = find_outside(&menu.screen, "__steps__", &menu.menu)
            && let Some(t) = own.child("template_step").and_then(|t| t.children.first())
            && let Some(target) = menu.screen.at_mut(&at)
        {
            for (i, (name, value)) in s.names.iter().enumerate().take(STEPS_MAX).take_while(|_| fits(t.count())) {
                let mut c = t.clone();
                set_parm(&mut c, "n", &(i + 1).to_string());
                set_parm(&mut c, "name", name);
                set_parm(&mut c, "value", value);
                state::add(&mut c, if i == s.at { FOCUS } else { 0 } | if i > s.at { OFF } else { 0 });
                steps.push(([&at[..], &[target.children.len()]].concat(), now.items.len() + i));
                target.children.push(c);
            }
        }
    }
    let mut hints = vec![];
    if let Some(at) = find_outside(&menu.screen, "__hints__", &menu.menu)
        && let Some(t) = own.and_then(|o| o.child("template_hint")).or(root.child("template_hint"))
        && let Some(target) = menu.screen.at_mut(&at)
    {
        let each: usize = t.children.iter().map(Node::count).sum();
        let shown = now.hints.iter().take(HINTS_MAX).take_while(|_| fits(each)).count();
        for (place, k) in super::ask::clones(target, &t.children, &now.hints[..shown], None, own.is_some()) {
            // Beside the steps they are buttons, the one that goes on lit.
            if own.is_some() && now.hints.iter().any(|h| h.place == place && h.key == "Enter") {
                state::add(&mut target.children[k], FOCUS);
            }
            hints.push((place, [&at[..], &[k]].concat()));
        }
    }
    if full {
        said(theme, &format!("its notes and hints would make the screen hold more than {BUILT_MAX} nodes"));
    }
    if menu.timeout.is_none() {
        for (i, placed) in menu.items.iter().enumerate() {
            let Some(n) = menu.screen.at_mut(&placed.path) else { continue };
            let Some(p) = n.find_id("__timeout__") else { continue };
            if i == now.sel {
                menu.timeout = Some(placed.path.iter().chain(&p).copied().collect());
            } else if let Some(t) = n.at_mut(&p) {
                t.hidden = true;
            }
        }
    }
    let own = menu.items.iter().enumerate().map(|(i, it)| (it.path.clone(), i));
    let items: Vec<(Vec<usize>, usize)> = own.chain(steps).collect();
    let mut unknown = vec![];
    walk(&mut menu.screen, &mut vec![], None, &items, sheet, root.child("vars"), now, &mut unknown);
    for u in unknown {
        said(theme, &u);
    }
    hints
}

/// The partitions of each drive in its heading's `__parts__`, as `steps`' `template_part`, and those with a name under
/// it in `__legend__`, as its `template_legend`: as the picked entry has them where it is on that drive.
fn drives(menu: &mut Menu, steps: &Node, now: &Now, fits: &mut dyn FnMut(usize) -> bool) {
    let of = |name| steps.child(name).and_then(|t| t.children.first());
    for (i, placed) in menu.items.iter().enumerate().filter(|(i, _)| on_drive(now.items, *i)) {
        let Some(own) = &now.items[i].drive else { continue };
        let on = |it: &&Item| it.drive.as_ref().is_some_and(|d| d.name == own.name) && !it.parts.is_empty();
        let parts = now.items.get(now.sel).filter(on).map_or(&own.parts, |it| &it.parts);
        let parts = &parts[..parts.len().min(PARTS_MAX)];
        let shares = shares(&parts.iter().map(|p| p.size).collect::<Vec<_>>());
        let Some(n) = menu.screen.at_mut(&placed.path) else { continue };
        for (id, name) in [("__parts__", "template_part"), ("__legend__", "template_legend")] {
            let (Some(t), Some(at)) = (of(name), n.find_id(id).and_then(|p| n.at_mut(&p))) else { continue };
            let bar = id == "__parts__";
            for (p, share) in parts.iter().zip(&shares).filter(|(p, _)| bar || !p.name.is_empty()) {
                if !fits(t.count()) {
                    return;
                }
                let mut c = t.clone();
                match bar {
                    true => c.set("width", &format!("{:.3}%", share * 100.0)),
                    false => set_parm(&mut c, "text", &p.name),
                }
                let bits = match p.kind {
                    PartKind::Kept => 0,
                    PartKind::New => FOCUS,
                    PartKind::Free => OFF,
                };
                state::add(&mut c, bits);
                at.children.push(c);
            }
        }
    }
}

/// Binds and `when` on `n` and its subtree; `item` is the item it is in.
fn walk(
    n: &mut Node,
    path: &mut Vec<usize>,
    item: Option<usize>,
    items: &[(Vec<usize>, usize)],
    sheet: Sheet,
    vars: Option<&Node>,
    now: &Now,
    unknown: &mut Vec<String>,
) {
    let item = items.iter().find(|i| i.0 == *path).map(|i| i.1).or(item);
    let mut said = |what: String| {
        if unknown.len() < 16 && !unknown.contains(&what) {
            unknown.push(what);
        }
    };
    if let Some(w) = sheet.get(n, "when") {
        let flag = |f: &str| now.flag(f, item);
        let value = |v: &str| match v {
            "detail.rows" => now.rows_most.to_string(),
            _ => String::new(),
        };
        let ok =
            state::holds(w, &flag, &value, vars, &mut |u| said(format!("when: {u} is no flag or variable; false")));
        if !ok {
            n.run.dropped = true;
            return;
        }
    }
    if let Some(name) = sheet.get(n, "bind").map(str::trim) {
        let kind = Kind::of(&n.name);
        match BINDS.iter().find(|b| b.0 == name).map(|b| b.1) {
            Some(Bound::Text) if kind == Some(Kind::Text) => set_text(n, &now.text(name)),
            Some(Bound::Part) if matches!(kind, Some(Kind::Progressbar | Kind::CircularProgress)) => {
                (n.run.part, n.run.clock) = bar_part(name, now.bar);
            }
            Some(_) => said(format!("bind: {name} is not for a {}; left as it is", n.name)),
            None => said(format!("bind: {name} is not known; left as it is")),
        }
    }
    for (i, c) in n.children.iter_mut().enumerate() {
        path.push(i);
        walk(c, path, item, items, sheet, vars, now, unknown);
        path.pop();
    }
}

/// The focus on the node at `path` (a theme's button reached by its anchors).
pub fn focus(menu: &mut Menu, path: &[usize]) {
    if let Some(n) = menu.screen.at_mut(path) {
        state::add(n, FOCUS);
    }
}

/// The bar beside a list that is longer than its room: the one child of `__scroll__`, as high of it as the part of
/// `__menu__` that shows is of the whole; none for a list that fits.
pub fn thumb(menu: &mut Menu) {
    let Some(at) = menu.screen.find_id("__scroll__") else { return };
    let Some(m) = menu.screen.at(&menu.menu) else { return };
    let room = m.laid.inner.intersect(m.laid.clip);
    let shown = |c: &&Node| c.laid.kind.is_some() && c.laid.outer.h > 0;
    let top = m.children.iter().filter(shown).map(|c| c.laid.outer.y).min().unwrap_or(0);
    let end = m.children.iter().filter(shown).map(|c| c.laid.outer.bottom()).max().unwrap_or(0);
    let all = i64::from(end) - i64::from(top);
    let Some(n) = menu.screen.at_mut(&at) else { return };
    let track = n.laid.outer;
    let Some(c) = n.children.first_mut() else { return };
    if all <= i64::from(room.h) || all <= 0 {
        c.laid.visible = false;
        return;
    }
    let part = |v: i32| (i64::from(v) * i64::from(track.h) / all) as i32;
    let r = Rect { x: track.x, y: track.y + part(room.y.saturating_sub(top)), w: track.w, h: part(room.h).max(1) };
    (c.laid.outer, c.laid.inner) = (r, r);
}

/// What the pointer can be over, in theme pixels as laid out: the items, the theme's buttons and the hints;
/// each with its path.
pub fn spots(menu: &Menu, sheet: &Sheet, hints: &[(usize, Vec<usize>)]) -> Vec<(Vec<usize>, Rect)> {
    let shown = |p: &[usize]| {
        let l = &menu.screen.at(p)?.laid;
        let r = l.outer.intersect(l.clip);
        (l.visible && !r.is_empty()).then_some(r)
    };
    let mut out: Vec<(Vec<usize>, Rect)> =
        menu.items.iter().filter(|it| !it.tool).filter_map(|it| Some((it.path.clone(), shown(&it.path)?))).collect();
    let mut stack: Vec<(&Node, Vec<usize>)> = vec![(&menu.screen, vec![])];
    while let Some((n, path)) = stack.pop() {
        if path == menu.menu || menu.items.iter().any(|it| it.path == path) {
            continue;
        }
        if n.laid.focusable
            && sheet.get(n, "command").and_then(super::keys::action).is_some()
            && let Some(r) = shown(&path)
        {
            out.push((path.clone(), r));
        }
        for (i, c) in n.children.iter().enumerate().rev() {
            let mut p = path.clone();
            p.push(i);
            stack.push((c, p));
        }
    }
    out.extend(hints.iter().filter_map(|(_, p)| Some((p.clone(), shown(p)?))));
    out
}

/// The pointer over the node at `path`.
pub fn hover(menu: &mut Menu, path: &[usize]) {
    if let Some(n) = menu.screen.at_mut(path) {
        state::add(n, HOVER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::ask::Line;
    use crate::tree::keys::Action;
    use crate::tree::layout::tests::{env, setup};
    use crate::tree::node::parse_str_in;
    use crate::tree::value::Dialect;
    use std::path::Path;

    fn entries(n: usize) -> Vec<Entry> {
        (0..n).map(|i| Entry { title: format!("E{i}"), classes: vec![], command: Action::Choose }).collect()
    }

    fn items() -> Vec<Item> {
        let it = |t: &str, root: &str| Item { title: t.into(), root: root.into(), ..Default::default() };
        vec![
            it("Fedora", "SSD"),
            Item { warn: true, ..it("Network boot", "Network") },
            Item { tool: true, off: true, ..it("Wi-Fi", "Not connected") },
            Item { tool: true, ..it("Power", "") },
        ]
    }

    fn now<'a>(items: &'a [Item], notes: &'a [String]) -> Now<'a> {
        Now {
            title: "Advanced",
            about: "",
            items,
            sel: 1,
            seconds: Some(4),
            counting: true,
            notes,
            bar: None,
            back: true,
            hints: vec![
                Line { place: 0, button: "cross".into(), key: "Enter", what: "start" },
                Line { place: 2, button: String::new(), key: "Esc", what: "back" },
            ],
            pad: false,
            rows: false,
            rows_most: 0,
            list: false,
            steps: None,
        }
    }

    const TREE: &str = "
        vars { style = tile }
        screen {
          panel { id = __menu__ direction = left_to_right }
          panel { id = __tools__ direction = left_to_right attach_top = 0 attach_right = 0 }
          text { id = __title__ bind = menu.title when = \"show_title=yes|menu.back\" }
          text { id = detail bind = picked.root }
          panel { id = __notes__ }
          panel { id = __hints__ direction = left_to_right }
          text { bind = \"rm -rf /\" }
          text { bind = countdown.text when = \"!countdown\" }
          progressbar { bind = bar.part }
        }
        template_menuitem { panel { width = 10 height = 10 parameters = \"title=t.text:root=r.text\"
          text { id = t } text { id = r } image { id = __warn__ when = item.warn width = 3 height = 3 }
          panel { id = __timeout__ text { bind = countdown.seconds } } } }
        template_toolitem { panel { width = 5 height = 5 parameters = \"title=t.text:root=r.text\"
          text { id = t } text { id = r } } }
        template_note { text { color = \"#fff\" } }
        template_hint { panel { parameters = \"button=b.image:key=k.text:what=w.text\"
          image { id = b when = pad } text { id = k } text { id = w } } }";

    fn native(text: &str) -> Node {
        parse_str_in(Path::new("/themes"), text, true).0
    }

    #[test]
    fn tools_go_in_their_own_place_and_keep_their_index() {
        let root = native(TREE);
        let m = build(&root, &root, &entries(4), Some(2)).unwrap();
        let paths: Vec<_> = m.items.iter().map(|i| i.path.clone()).collect();
        assert_eq!(paths, [vec![0, 0], vec![0, 1], vec![1, 0], vec![1, 1]]);
        assert_eq!(m.screen.at(&[1, 1, 0]).unwrap().prop("text"), Some("E3"));
        assert_eq!(m.screen.at(&[1, 1]).unwrap().prop("index"), Some("3"));
        // Without the place or its template, as BURG: after the entries in the menu.
        for t in [TREE.replace("id = __tools__", ""), TREE.replace("template_toolitem", "x")] {
            let m = build(&native(&t), &native(&t), &entries(4), Some(2)).unwrap();
            assert_eq!(m.items[3].path, [0, 3]);
        }
        // Too many to place: all in the menu.
        let m = build(&root, &root, &entries(TOOLS_MAX + 3), Some(2)).unwrap();
        assert_eq!(m.items.last().unwrap().path, [0, TOOLS_MAX + 2]);
    }

    #[test]
    fn places_binds_states_and_conditions_are_filled() {
        let root = native(TREE);
        let sheet = Sheet::of(&root, Dialect::Native);
        let items = items();
        let notes = vec!["Network: eth0".to_string(), "Typed: x".to_string()];
        let mut m = build(&root, &root, &entries(4), Some(2)).unwrap();
        let hints = fill(&mut m, &root, sheet, &now(&items, &notes), "t");
        let s = &m.screen;
        // The title and the picked entry's root.
        assert_eq!(s.at(&[2]).unwrap().prop("text"), Some("Advanced"));
        assert!(!s.at(&[2]).unwrap().run.dropped);
        assert_eq!(s.at(&[3]).unwrap().prop("text"), Some("Network"));
        // Notes and hints as clones of their templates.
        let notes_at = s.at(&[4]).unwrap();
        assert_eq!(
            notes_at.children.iter().map(|n| n.prop("text").unwrap()).collect::<Vec<_>>(),
            ["Network: eth0", "Typed: x"]
        );
        let hint = s.at(&[5, 0]).unwrap();
        assert_eq!(hint.children[0].prop("image"), Some("@pad/cross"));
        assert!(hint.children[0].run.dropped, "no pad");
        assert_eq!(s.at(&[5, 1, 0]).unwrap().prop("image"), Some(""));
        assert_eq!((hint.children[1].prop("text"), hint.children[2].prop("text")), (Some("Enter"), Some("start")));
        assert_eq!(hints, [(0, vec![5, 0]), (2, vec![5, 1])]);
        // An unknown bind is left as it is; a condition on the countdown hides its node.
        assert_eq!(s.at(&[6]).unwrap().prop("text"), None);
        assert!(s.at(&[7]).unwrap().run.dropped);
        assert_eq!(s.at(&[8]).unwrap().run.part, Some(0.0));
        // Items: their root, their states, the warning only on the warned one, the countdown in the picked one.
        assert_eq!(s.at(&[0, 0, 1]).unwrap().prop("text"), Some("SSD"));
        assert!(s.at(&[0, 0, 2]).unwrap().run.dropped && !s.at(&[0, 1, 2]).unwrap().run.dropped);
        assert_eq!(s.at(&[0, 1, 2]).unwrap().prop("image"), Some("@warning"));
        assert_eq!(s.at(&[0, 1, 1]).unwrap().run.states, WARN);
        assert_eq!(s.at(&[1, 0, 1]).unwrap().prop("text"), Some("Not connected"));
        assert_eq!(s.at(&[1, 0, 0]).unwrap().run.states, OFF);
        assert_eq!(m.timeout, Some(vec![0, 1, 3]));
        assert!(s.at(&[0, 0, 3]).unwrap().hidden);
        assert_eq!(s.at(&[0, 1, 3, 0]).unwrap().prop("text"), Some("4"));
    }

    #[test]
    fn templates_fill_a_screen_up_to_built_max_nodes() {
        let big = |name: &str| {
            let mut p = Node::named("panel");
            p.children = vec![Node::named("text"); BUILT_MAX / 3];
            let mut t = Node::named(name);
            t.children.push(p);
            t
        };
        let mut root = native("screen { panel { id = __menu__ } panel { id = __notes__ } panel { id = __notes__ } }");
        root.children.push(big("template_menuitem"));
        assert!(build(&root, &root, &entries(2), None).is_ok());
        assert_eq!(build(&root, &root, &entries(3), None).err(), Some(too_many()));
        root.children.push(big("template_note"));
        let mut m = build(&root, &root, &entries(1), None).unwrap();
        let (items, notes) = (items(), vec!["a".to_string(); 3]);
        fill(&mut m, &root, Sheet::of(&root, Dialect::Native), &now(&items, &notes), "t");
        assert!(m.screen.count() <= BUILT_MAX);
        let placed: usize = m.screen.children[1..].iter().map(|n| n.children.len()).sum();
        assert_eq!(placed, 1);
    }

    /// A list 100 high of three rows of 100, scrolled: the thumb is a third of its bar, as far down as what shows.
    #[test]
    fn the_thumb_is_the_part_that_shows() {
        let t = |row: u32| {
            native(&format!(
                "screen {{ panel {{ id = __menu__ direction = top_to_bottom width = 50 height = 100 }}
                   panel {{ id = __scroll__ attach_left = 60 attach_top = 10 width = 4 height = 90
                     panel {{ width = 4 height = 1 }} }} }}
                 template_menuitem {{ panel {{ width = 50 height = {row} }} }}"
            ))
        };
        let (dir, _) = setup("");
        let thumb_of = |row: u32, scroll: i32| {
            let root = t(row);
            let mut m = build(&root, &root, &entries(3), None).unwrap();
            m.screen.at_mut(&m.menu.clone()).unwrap().scroll = scroll;
            m.select((scroll / 100) as usize);
            let mut e = env(&root, &dir);
            e.sheet = Sheet::of(&root, Dialect::Native);
            m.layout(&e, 100, 100);
            thumb(&mut m);
            let l = &m.screen.children[1].children[0].laid;
            l.visible.then_some((l.outer.x, l.outer.y, l.outer.w, l.outer.h))
        };
        assert_eq!([0, 100, 200].map(|s| thumb_of(100, s)), [10, 40, 70].map(|y| Some((60, y, 4, 30))));
        assert_eq!(thumb_of(30, 0), None, "a list that fits");
    }

    #[test]
    fn a_hidden_node_takes_no_room() {
        let t = "screen { panel { id = __menu__ direction = left_to_right
                   text { text = a width = 10 height = 5 } text { text = b width = 10 height = 5 when = bar }
                   text { text = c width = 10 height = 5 } } }
                 template_menuitem { panel { } }";
        let (dir, _) = setup("");
        let root = native(t);
        let mut m = build(&root, &root, &[], None).unwrap();
        let items = items();
        fill(&mut m, &root, Sheet::of(&root, Dialect::Native), &now(&items, &[]), "t");
        let mut e = env(&root, &dir);
        e.sheet = Sheet::of(&root, Dialect::Native);
        m.layout(&e, 100, 100);
        let xs: Vec<_> = m.screen.children[0].children.iter().map(|c| (c.laid.visible, c.laid.outer.x)).collect();
        assert_eq!(xs, [(true, 0), (false, 0), (true, 10)]);
    }

    #[test]
    fn missing_places_are_grafted_from_the_built_in() {
        let base = native(
            "screen { text { id = __title__ attach_top = 9 } panel { id = __notes__ } panel { id = __hints__ }
                      text { id = __timeout__ } }
             template_menuitem { panel { image { id = __warn__ attach_right = 0 } } }",
        );
        let mut root = native(
            "screen { panel { id = __menu__ } panel { id = __hints__ } }
            template_menuitem { panel { text { } } }",
        );
        let said = graft(&mut root, &base);
        assert_eq!(said.len(), 4);
        let s = root.child("screen").unwrap();
        let ids: Vec<_> = s.children.iter().map(|c| c.prop("id").unwrap()).collect();
        assert_eq!(ids, ["__menu__", "__hints__", "__title__", "__notes__", "__timeout__"]);
        assert_eq!(s.children[2].prop("attach_top"), Some("9"));
        let item = &root.child("template_menuitem").unwrap().children[0];
        assert_eq!(item.children[1].prop("id"), Some("__warn__"));
        // A countdown in the item template is the theme's own.
        let mut root = native("screen { } template_menuitem { panel { text { id = __timeout__ } } }");
        graft(&mut root, &base);
        assert!(root.child("screen").unwrap().find_id("__timeout__").is_none());
    }

    #[test]
    fn a_list_gets_the_places_it_lacks() {
        let base = native(
            "places { text { id = __title__ attach_top = 9 } }
             screen { panel { id = __menu__ } } template_menuitem { panel { } }
             list { screen { panel { id = __menu__ } } template_menuitem { panel { image { id = __warn__ } } } }",
        );
        let mut root = native(
            "screen { panel { id = __menu__ } } template_menuitem { panel { } }
             list { screen { panel { id = __menu__ } } template_menuitem { panel { } } }",
        );
        let said = graft(&mut root, &base);
        assert_eq!(said.iter().filter(|s| s.starts_with("list: ")).count(), 2, "{said:?}");
        let list = root.child("list").unwrap();
        let title = list.child("screen").unwrap().find_id("__title__").unwrap();
        assert_eq!(list.child("screen").unwrap().at(&title).unwrap().prop("attach_top"), Some("9"));
        assert!(list.child("template_menuitem").unwrap().find_id("__warn__").is_some());
    }

    #[test]
    fn the_built_in_places_node_is_grafted_before_its_screen() {
        let base = native(
            "screen { text { id = __title__ attach_top = 9 } panel { id = __notes__ } }
             template_menuitem { panel { image { id = __warn__ attach_right = 0 } } }
             places { text { id = __title__ attach_top = 1 } image { id = __warn__ attach_left = 2 } }",
        );
        let mut root = native("screen { panel { id = __menu__ } } template_menuitem { panel { } }");
        assert_eq!(graft(&mut root, &base).len(), 3);
        let s = root.child("screen").unwrap();
        assert_eq!((s.children[1].prop("attach_top"), s.children[2].prop("id")), (Some("1"), Some("__notes__")));
        let item = &root.child("template_menuitem").unwrap().children[0];
        assert_eq!(item.children[0].prop("attach_left"), Some("2"));
    }

    #[test]
    fn every_notes_place_gets_the_notes_and_when_knows_the_tools_and_the_rows() {
        let root = native(
            "screen { panel { id = __menu__ } panel { id = __notes__ } panel { panel { id = __notes__ } }
               text { when = tools } text { when = \"detail.rows=2\" } text { when = \"!tools|detail.rows=1\" } }
             template_menuitem { panel { } } template_note { text { } }",
        );
        let (items, notes) = (items(), vec!["a".to_string(), "b".into()]);
        let mut m = build(&root, &root, &entries(4), None).unwrap();
        fill(&mut m, &root, Sheet::of(&root, Dialect::Native), &Now { rows_most: 2, ..now(&items, &notes) }, "t");
        let s = &m.screen;
        assert_eq!((s.at(&[1]).unwrap().children.len(), s.at(&[2, 0]).unwrap().children.len()), (2, 2));
        let dropped: Vec<bool> = (3..6).map(|i| s.at(&[i]).unwrap().run.dropped).collect();
        assert_eq!(dropped, [false, false, true]);
        let mut m = build(&root, &root, &entries(4), None).unwrap();
        fill(&mut m, &root, Sheet::of(&root, Dialect::Native), &now(&items[..2], &notes), "t");
        let dropped: Vec<bool> = (3..6).map(|i| m.screen.at(&[i]).unwrap().run.dropped).collect();
        assert_eq!(dropped, [true, true, false]);
    }

    #[test]
    fn a_progress_bound_to_the_bar_shows_its_part_and_not_the_countdown() {
        use crate::gfx::{Canvas, Fonts};
        use crate::tree::draw::{Draw, Images, Pics};
        use crate::tree::pf2::Faces;
        let root = native(
            "screen { panel { id = __menu__ }
               progressbar { bind = bar.part width = 100 height = 10 color = \"#ffffff:#808080\" } }
             template_menuitem { panel { } }",
        );
        let sheet = Sheet::of(&root, Dialect::Native);
        let mut m = build(&root, &root, &[], None).unwrap();
        let bar = BarAt { bar: crate::menu::Bar { part: Some(0.9), ..Default::default() }, at: 0.75 };
        let items = items();
        let now = Now { bar: Some(&bar), ..now(&items, &[]) };
        fill(&mut m, &root, sheet, &now, "t");
        let (dir, _) = setup("");
        let mut e = env(&root, &dir);
        e.sheet = sheet;
        m.layout(&e, 100, 20);
        let (mut c, mut images, mut f, faces) =
            (Canvas::new(100, 20), Images::default(), Fonts::new(), Faces::default());
        let p = Pics { c: &mut c, images: &mut images, s: 1.0, faces: None };
        let mut d = Draw { p, f: &mut f, faces: &faces, sheet, done: 0.1 };
        d.tree(&m.screen, &mut vec![], &[], false);
        assert_eq!((c.px[5 * 100 + 74], c.px[5 * 100 + 76]), (0xffffff, 0x808080));
    }

    #[test]
    fn native_paint_follows_the_states() {
        use crate::gfx::{Canvas, Fonts};
        use crate::tree::draw::{Draw, Images, Pics};
        use crate::tree::pf2::Faces;
        use crate::tree::state::{HOVER, OFF};
        let root = native(
            "screen { panel { id = __menu__ }
               panel { width = 20 height = 10 fill = \"#101010\" fill@hover = \"#ff0000\" fill@selected = \"#00ff00\"
                       stroke_width = 0 stroke_width@off = 2 stroke = \"#0000ff\" } }
             template_menuitem { panel { } }",
        );
        let sheet = Sheet::of(&root, Dialect::Native);
        let mut m = build(&root, &root, &[], None).unwrap();
        let (dir, _) = setup("");
        let mut e = env(&root, &dir);
        e.sheet = sheet;
        m.layout(&e, 20, 10);
        let drawn = |m: &Menu| {
            let (mut c, mut images, mut f, faces) =
                (Canvas::new(20, 10), Images::default(), Fonts::new(), Faces::default());
            let p = Pics { c: &mut c, images: &mut images, s: 1.0, faces: None };
            let mut d = Draw { p, f: &mut f, faces: &faces, sheet, done: 0.0 };
            d.tree(&m.screen, &mut vec![], &[], false);
            (c.px[5 * 20 + 10], c.px[0])
        };
        assert_eq!(drawn(&m), (0x101010, 0x101010));
        m.screen.children[1].run.states = HOVER;
        assert_eq!(drawn(&m), (0xff0000, 0xff0000));
        m.screen.children[1].selected = true;
        assert_eq!(drawn(&m), (0x00ff00, 0x00ff00));
        m.screen.children[1].run.states |= OFF;
        assert_eq!(drawn(&m), (0x00ff00, 0x0000ff));
    }
}
