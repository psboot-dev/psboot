//! The boot menu as a BURG tree (menu/ext/main.c `show_menu`): the theme's `screen` with one `template_menuitem`
//! per entry in `__menu__`, the selection, the countdown subtree and the items' rectangles.
use super::keys::{Action, action};
use super::layout::{Env, Rect, layout, scroll_to};
use super::tree::Node;
use super::value::set_parm;

/// BURG class names (burg.cfg's `--class`) for systems that psboot calls otherwise, from psboot#161.
pub const CLASSES: &[(&str, &[&str])] = &[
    ("macosx", &["macos"]),
    ("osx", &["macos"]),
    ("mac", &["macos"]),
    ("suse", &["opensuse", "suse"]),
    ("opensuse", &["opensuse", "suse"]),
    ("archlinux", &["arch"]),
    ("mint", &["linuxmint"]),
    ("shutdown", &["power"]),
    ("restart", &["restart"]),
];

/// One item psboot puts in the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    /// Ids for the item's class, best first (`Look.ids`).
    pub classes: Vec<String>,
    pub command: Action,
}

/// One item in the laid tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Child indices from the screen to the item's root node.
    pub path: Vec<usize>,
    /// The class the item got, if the style sheet has one for it.
    pub class: Option<String>,
    pub command: Action,
}

/// The menu's tree and where its parts are in it.
pub struct Menu {
    /// The clone of the theme's `screen`, with the items in it.
    pub screen: Node,
    /// The path to `__menu__`.
    pub menu: Vec<usize>,
    /// The path to `__timeout__`, if the theme has one in its screen.
    pub timeout: Option<Vec<usize>>,
    pub items: Vec<Item>,
    /// The picked item.
    pub picked: usize,
}

/// The class for an entry: the first candidate, or a BURG name for it, that the style sheet `class` has.
pub fn choose_class(classes: Option<&Node>, candidates: &[String]) -> Option<String> {
    let has = |c: &str| classes.is_some_and(|n| n.child(c).is_some());
    candidates.iter().find_map(|c| {
        let burg = CLASSES.iter().filter(|(_, ids)| ids.contains(&c.as_str())).map(|(b, _)| *b);
        std::iter::once(c.as_str()).chain(burg).find(|n| has(n)).map(String::from)
    })
}

impl Menu {
    /// Builds the menu from the loaded root. The theme's own root `menu` node is not used. Fails when the
    /// theme has no `screen`, no `__menu__` in it, or no `template_menuitem`.
    pub fn build(root: &Node, entries: &[Entry]) -> Result<Menu, String> {
        let mut screen = root.child("screen").ok_or("the theme has no screen")?.clone();
        let menu = screen.find_id("__menu__").ok_or("the theme's screen has no __menu__")?;
        let template = root.child("template_menuitem").ok_or("the theme has no template_menuitem")?;
        let classes = root.child("class");
        let timeout = screen.find_id("__timeout__");
        let target = screen.at_mut(&menu).ok_or("no __menu__")?;
        let mut items = vec![];
        for (i, e) in entries.iter().enumerate() {
            let class = choose_class(classes, &e.classes);
            let first = target.children.len();
            for t in &template.children {
                let mut n = t.clone();
                set_parm(&mut n, "title", &e.title);
                if let Some(c) = &class {
                    set_parm(&mut n, "class", c);
                }
                n.set("index", &i.to_string());
                target.children.push(n);
            }
            if target.children.len() > first {
                let mut path = menu.clone();
                path.push(first);
                items.push(Item { path, class, command: e.command.clone() });
            }
        }
        Ok(Menu { screen, menu, timeout, items, picked: 0 })
    }

    /// `grub_widget_select_node`: item `i` is picked; it, its subtree and its ancestors are SELECTED, nothing
    /// else. Lay out again afterwards, since a selected image may have another size.
    pub fn select(&mut self, i: usize) {
        let Some(item) = self.items.get(i) else { return };
        self.picked = i;
        self.screen.flag_all(false);
        let mut n = &mut self.screen;
        for &k in &item.path {
            n.selected = true;
            let Some(c) = n.children.get_mut(k) else { return };
            n = c;
        }
        n.flag_all(true);
    }

    /// Lays out the screen at `w` x `h` theme pixels and scrolls the picked item into its parent's area.
    pub fn layout(&mut self, env: &Env, w: i32, h: i32) {
        layout(&mut self.screen, env, w, h);
        if let Some(it) = self.items.get(self.picked) {
            scroll_to(&mut self.screen, env, &it.path);
        }
    }

    /// The countdown is over or a key was pressed: `__timeout__` is no longer drawn.
    pub fn hide_timeout(&mut self) {
        if let Some(n) = self.timeout.as_ref().and_then(|p| self.screen.at_mut(p)) {
            n.hidden = true;
        }
    }

    /// The `__timeout__` node, laid out.
    pub fn timeout_node(&self) -> Option<&Node> {
        self.timeout.as_ref().and_then(|p| self.screen.at(p))
    }

    /// Each item's outer rectangle and the part of it that is shown: inside its ancestors' areas, and empty when
    /// the item is hidden.
    pub fn item_rects(&self) -> Vec<(Rect, Rect)> {
        let one = |it: &Item| {
            let l = self.screen.at(&it.path).map(|n| &n.laid);
            l.map_or_else(Default::default, |l| {
                (l.outer, if l.visible { l.outer.intersect(l.clip) } else { Rect::default() })
            })
        };
        self.items.iter().map(one).collect()
    }

    /// The item at a point, for the pointer.
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.item_rects().iter().position(|(_, shown)| shown.contains(x, y))
    }

    /// Other widgets of the screen whose `command` maps to an action (button bars): their rectangles, for
    /// pointer clicks only. Nodes inside `__menu__` are not among them.
    pub fn buttons(&self, env: &Env) -> Vec<(Rect, Action)> {
        let mut out = vec![];
        let mut stack: Vec<(&Node, Vec<usize>)> = vec![(&self.screen, vec![])];
        while let Some((n, path)) = stack.pop() {
            if path == self.menu {
                continue;
            }
            if n.laid.focusable
                && n.laid.visible
                && let Some(a) = env.sheet.get(n, "command").and_then(action)
            {
                out.push((n.laid.outer.intersect(n.laid.clip), a));
            }
            for (i, c) in n.children.iter().enumerate().rev() {
                let mut p = path.clone();
                p.push(i);
                stack.push((c, p));
            }
        }
        out
    }

    /// The next item after `from`, cyclic, whose class is `class` (or the class of `from` when `None`).
    pub fn next_class(&self, from: usize, class: Option<&str>) -> Option<usize> {
        let want = class.map(String::from).or_else(|| self.items.get(from)?.class.clone())?;
        let n = self.items.len();
        (1..=n).map(|k| (from + k) % n).find(|&i| self.items[i].class.as_deref() == Some(want.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::burg::layout::tests::{env, setup};

    const THEME: &str = "
        class { image { image = \"$$/8x8-unknown.png:$$/16x16-unknown.png\" }
                ubuntu { image = \"$$/32x32-ubuntu.png:$$/64x64-ubuntu.png\" }
                macosx { image = \"$$/32x32-osx.png\" } }
        screen {
          panel { halign = center attach_vcenter = 0 id = __menu__ direction = left_to_right space = 1 }
          panel { id = __timeout__ attach_bottom = 1 progressbar { height = 1 } }
          image { command = halt image = \"$$/16x16-halt.png\" attach_right = 0 attach_top = 0 }
        }
        template_menuitem {
          panel { width = 10 height = 5 parameters = \"class=image.class:title=label.text\"
                  image { attach_hcenter = 0 attach_vcenter = 0 } text { id = label } }
        }
        menu { Shutdown { command = halt } }";

    fn entries() -> Vec<Entry> {
        let e = |t: &str, c: &[&str]| Entry {
            title: t.into(),
            classes: c.iter().map(|s| s.to_string()).collect(),
            command: Action::Choose,
        };
        vec![
            e("Ubuntu", &["ubuntu-server", "ubuntu"]),
            e("Mac", &["macos"]),
            e("Other", &["x"]),
            e("Ubuntu 2", &["ubuntu"]),
        ]
    }

    #[test]
    fn items_are_template_clones_in_the_menu() {
        let (_, root) = setup(THEME);
        let m = Menu::build(&root, &entries()).unwrap();
        let menu = m.screen.at(&m.menu).unwrap();
        assert_eq!(menu.children.len(), 4);
        assert_eq!(m.items[0].path, [0, 0]);
        assert_eq!(menu.children[0].children[1].prop("text"), Some("Ubuntu"));
        assert_eq!(menu.children[3].prop("index"), Some("3"));
        // The theme's own `menu` node adds nothing.
        assert_eq!(m.items.len(), 4);
    }

    #[test]
    fn the_class_is_the_first_candidate_the_sheet_has() {
        let (_, root) = setup(THEME);
        let m = Menu::build(&root, &entries()).unwrap();
        let classes: Vec<_> = m.items.iter().map(|i| i.class.as_deref()).collect();
        assert_eq!(classes, [Some("ubuntu"), Some("macosx"), None, Some("ubuntu")]);
        let menu = m.screen.at(&m.menu).unwrap();
        assert_eq!(menu.children[1].children[0].prop("class"), Some("macosx"));
        assert_eq!(menu.children[2].children[0].prop("class"), None);
    }

    #[test]
    fn only_the_first_class_reaches_the_template() {
        let (_, root) = setup(
            "class { a { } b { } } screen { panel { id = __menu__ } }
            template_menuitem { panel { parameters = \"class=image.class\" image { } } }",
        );
        let e = Entry { title: "t".into(), classes: vec!["b".into(), "a".into()], command: Action::Choose };
        let m = Menu::build(&root, &[e]).unwrap();
        assert_eq!(m.screen.at(&[0, 0, 0]).unwrap().prop("class"), Some("b"));
    }

    #[test]
    fn selection_spreads_to_descendants_and_ancestors() {
        let (_, root) = setup(THEME);
        let mut m = Menu::build(&root, &entries()).unwrap();
        m.select(1);
        let s = &m.screen;
        assert!(s.selected && s.at(&[0]).unwrap().selected);
        assert!(s.at(&[0, 1]).unwrap().selected && s.at(&[0, 1, 0]).unwrap().selected);
        assert!(!s.at(&[0, 0]).unwrap().selected && !s.at(&[1]).unwrap().selected);
        m.select(0);
        assert!(!m.screen.at(&[0, 1, 0]).unwrap().selected);
        assert!(m.screen.at(&[0, 0, 1]).unwrap().selected);
    }

    #[test]
    fn items_are_laid_out_and_hit() {
        let (dir, root) = setup(THEME);
        let mut m = Menu::build(&root, &entries()).unwrap();
        let env = env(&root, &dir);
        m.select(0);
        m.layout(&env, 1000, 500);
        let r = m.item_rects();
        // 4 x 80 px plus 3 x 8 px of space, centred.
        assert_eq!(r[0].0, Rect { x: 328, y: 210, w: 80, h: 80 });
        assert_eq!(r[0].1, r[0].0);
        assert_eq!(r[1].0.x, 416);
        // The picked item's icon is its selected half; the others' are the normal one.
        let icon = |i: usize| m.screen.at(&m.items[i].path).unwrap().children[0].laid.outer;
        assert_eq!(icon(0), Rect { x: 336, y: 218, w: 64, h: 64 });
        assert_eq!(icon(1), Rect { x: 440, y: 234, w: 32, h: 32 });
        assert_eq!(icon(2), Rect { x: 540, y: 246, w: 8, h: 8 });
        assert_eq!(m.hit(330, 215), Some(0));
        assert_eq!(m.hit(0, 0), None);
    }

    #[test]
    fn the_countdown_is_found_and_hidden() {
        let (dir, root) = setup(THEME);
        let mut m = Menu::build(&root, &entries()).unwrap();
        let env = env(&root, &dir);
        m.layout(&env, 1000, 500);
        assert!(m.timeout_node().unwrap().laid.visible);
        m.hide_timeout();
        m.layout(&env, 1000, 500);
        let t = m.timeout_node().unwrap();
        assert!(!t.laid.visible && !t.children[0].laid.visible);
    }

    #[test]
    fn buttons_are_widgets_with_mapped_commands() {
        let (dir, root) = setup(THEME);
        let mut m = Menu::build(&root, &entries()).unwrap();
        let env = env(&root, &dir);
        m.layout(&env, 1000, 500);
        assert_eq!(m.buttons(&env), [(Rect { x: 984, y: 0, w: 16, h: 16 }, Action::Off)]);
    }

    #[test]
    fn next_class_finds_the_next_item_of_a_class() {
        let (_, root) = setup(THEME);
        let m = Menu::build(&root, &entries()).unwrap();
        assert_eq!(m.next_class(0, None), Some(3));
        assert_eq!(m.next_class(3, None), Some(0));
        assert_eq!(m.next_class(0, Some("macosx")), Some(1));
        assert_eq!(m.next_class(2, None), None);
    }

    #[test]
    fn a_theme_without_its_parts_is_refused() {
        let (_, root) = setup("screen { panel { } } template_menuitem { panel { } }");
        assert!(Menu::build(&root, &entries()).is_err());
        let (_, root) = setup("screen { panel { id = __menu__ } }");
        assert!(Menu::build(&root, &entries()).is_err());
    }
}
