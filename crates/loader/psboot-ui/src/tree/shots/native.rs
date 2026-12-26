//! The native test themes under tests/native/themes, each for a part of the native dialect.
use super::{draw, items};
use crate::bind;
use crate::frame::Cache;
use crate::gfx::{Canvas, Fonts};
use crate::input::Key;
use crate::menu::Item;
use crate::out::screens;
use crate::render::widgets::tests::keep;
use crate::theme::Theme;
use std::path::Path;

/// The native test theme under tests/native/themes: theme.toml with a theme.ui, drawn by the tree at psboot's
/// scale, `h/1080`.
#[test]
fn the_native_test_theme_draws_the_boot_menu() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/native/themes/row");
    let t = Theme::from_dir(&std::fs::read_to_string(dir.join("theme.toml")).unwrap(), &dir);
    let b = t.own.as_ref().expect("the native test theme makes a boot menu");
    assert_eq!(b.dialect, crate::tree::value::Dialect::Native);
    let vars = b.root.child("vars").unwrap();
    assert_eq!(
        (vars.prop("icon_size"), vars.prop("back"), vars.prop("gap")),
        (Some("100"), Some("#1b1f26"), Some("24"))
    );
    let mut cells = vec![];
    for (w, h, name) in [(1920, 1080, "1080"), (1280, 720, "720")] {
        let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
        let l = draw(&mut c, &mut cache, &t, 1, Some(0.4));
        keep(&c, &format!(".native-{name}"));
        // The theme's own background colour, from its [vars].
        assert_eq!(c.px[w * (h - 2) + 1], 0x1b1f26);
        assert!(l.countdown.is_some());
        cells.push(l.cells.clone());
    }
    // Nine items of 170 x 200 pixels and 24 apart, 1722 pixels, centred in the menu's 1766.
    let first = cells[0][0].unwrap();
    assert_eq!((first.x, first.y, first.w, first.h), (99.0, 360.0, 170.0, 200.0));
    assert_eq!(cells[0][8].unwrap().x, 99.0 + 8.0 * 194.0);
    // At 720 lines everything is two thirds as large and as far.
    for (a, b) in cells[0].iter().zip(&cells[1]) {
        assert_eq!(a.is_some(), b.is_some());
        let (Some(a), Some(b)) = (a, b) else { continue };
        for (x, y) in [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)] {
            assert!((x * 2.0 / 3.0 - y).abs() <= 1.0, "{a:?} {b:?}");
        }
    }
}

/// The native test theme `name` under tests/native/themes.
pub(super) fn native(name: &str) -> Theme {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/native/themes").join(name);
    Theme::from_dir(&std::fs::read_to_string(dir.join("theme.toml")).unwrap(), &dir)
}

/// The native paint test theme: fills, corners, strokes, shadows, see-through panels, text set every way, bars,
/// rings and every picture source, at 1080, 720 and 2160 lines.
#[test]
fn the_native_paint_theme_draws_each_of_its_properties() {
    let t = native("paint");
    assert!(t.own.is_some(), "the paint test theme makes a boot menu");
    for (w, h, name) in [(1920, 1080, "1080"), (1280, 720, "720"), (3840, 2160, "2160")] {
        let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
        let l = draw(&mut c, &mut cache, &t, 1, Some(0.4));
        keep(&c, &format!(".n23-paint-{name}"));
        assert_eq!(l.cells.iter().flatten().count(), 9);
        let k = h as f32 / 1080.0;
        let at = |x: f32, y: f32| c.px[(y * k) as usize * w + (x * k) as usize];
        let ch = |p: u32, sh: u32| (p >> sh) & 0xff;
        // Half the accent over the dark background; the radial disc white in its middle and nothing at its corner.
        let half = at(150.0, 115.0);
        assert!(ch(half, 0) > 0x80 && ch(half, 0) < 0xc0 && ch(half, 16) < ch(half, 0), "{half:06x}");
        let corner = at(802.0, 42.0);
        assert!(ch(at(875.0, 115.0), 8) > 0xf0 && ch(corner, 0) < ch(corner, 16) + 0x10, "{corner:06x}");
        // The white panel at half its opacity, its black text too.
        let white = at(1262.0, 180.0);
        assert!(ch(white, 8) > 0x80 && ch(white, 8) < 0xa0, "{white:06x}");
        // A shadow under the frosted panel: darker below it than beside it.
        assert!(ch(at(400.0, 205.0), 8) < ch(at(275.0, 205.0), 8));
        // The glow round the accent stroke is blue.
        let glow = at(1100.0, 30.0);
        assert!(ch(glow, 0) > ch(glow, 16) + 16, "{glow:06x}");
        // The big ring shows the 0.4 left of the countdown: drawn at its right, only its track at its left.
        let (right, left) = (at(810.0, 425.0), at(698.0, 425.0));
        assert!(ch(right, 8) > 0xd0 && ch(left, 8) < 0x80, "{right:06x} {left:06x}");
    }
}

/// The native test theme with places for psboot's own parts: its tools, notes, title, detail, hints, warning
/// mark, countdown and states drawn where it puts them, nothing of psboot's drawn over it.
#[test]
fn the_native_places_theme_holds_psboots_parts() {
    use crate::tree::state::{FOCUS, HOVER};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/native/themes/places");
    let t = Theme::from_dir(&std::fs::read_to_string(dir.join("theme.toml")).unwrap(), &dir);
    assert!(t.own.is_some());
    let mut items = items();
    for it in items.iter_mut().filter(|it| it.tool) {
        it.root = if it.title == "Wi-Fi" { "Not connected".into() } else { String::new() };
        it.off = it.title == "Wi-Fi";
    }
    let notes = ["Network: eth0: 192.168.7.20".to_string(), "Version 0.9".to_string()];
    let mut f = Fonts::new();
    let mut cells = vec![];
    for (w, h, name) in [(1920, 1080, "1080"), (1280, 720, "720")] {
        let s = h as f32 / 1080.0;
        let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
        // Ubuntu picked with 4 s left, the pointer over Windows.
        cache.seconds = Some(4);
        cache.pointer = Some((1000.0 * s, 400.0 * s));
        let l = screens::frame(&mut c, &mut f, &mut cache, &t, "psboot", &items, 1, Some(0.4), &notes, None, 6);
        keep(&c, &format!(".n4-main-{name}"));
        let m = &l.drawn.as_ref().unwrap().menu;
        let node = |id: &str| m.screen.find_id(id).and_then(|p| m.screen.at(&p)).unwrap();
        // The title is left out without show_title, the detail is the picked entry's.
        assert!(node("__title__").run.dropped);
        let detail = node("__detail__");
        assert_eq!(detail.children[0].prop("text"), Some("Ubuntu 24.04"));
        assert_eq!(detail.children[1].prop("text"), Some("SSD"));
        assert_eq!(node("__notes__").children.len(), 2);
        // A node whose `when` does not hold is no room between its neighbours.
        let shown = node("shown");
        assert!(shown.children[1].run.dropped && !shown.children[1].laid.visible);
        assert_eq!(shown.children[2].laid.outer.x, shown.children[0].laid.outer.right() + 12);
        // The tools in the top right corner, in their own place; the six entries in the menu.
        let tools = &l.cells[6..];
        assert!(tools.iter().all(|r| r.is_some_and(|r| r.y < 100.0 * s && r.x > w as f32 / 2.0)));
        assert!(l.cells[..6].iter().all(|r| r.is_some_and(|r| r.y >= 300.0 * s)));
        let wifi = tools[0].unwrap();
        assert_eq!(l.hit(wifi.x + 2.0, wifi.y + 2.0), Some(6));
        // The pointer's item is in its hover state; the hints' boxes are kept.
        assert_eq!(l.hovered.map(|i| l.hover[i]), l.cells[3]);
        assert!(m.screen.at(&m.items[3].path).unwrap().run.states & HOVER != 0);
        assert_eq!(cache.hints.len(), 4);
        assert!(cache.hints.iter().all(|(_, r)| r.y > h as f32 * 0.9 && r.x > 0.0 && r.x + r.w < w as f32));
        // The countdown in the picked item only.
        assert!(m.timeout.as_ref().is_some_and(|p| p.starts_with(&m.items[1].path)));
        assert!(l.countdown.is_some());
        cells.push(l.cells.clone());

        // A submenu: its title shown; no countdown.
        cache.pointer = None;
        let l = screens::frame(&mut c, &mut f, &mut cache, &t, "Advanced", &items, 5, None, &[], None, bind::BACK);
        keep(&c, &format!(".n4-submenu-{name}"));
        let m = &l.drawn.as_ref().unwrap().menu;
        let title = m.screen.find_id("__title__").and_then(|p| m.screen.at(&p)).unwrap();
        assert!(!title.run.dropped && title.prop("text") == Some("Advanced"));
        assert!(l.countdown.is_none());

        // The focus on the theme's button, reached by its anchors; the pointer over Bluetooth.
        let at = m.screen.find_id("power").unwrap();
        cache.focus = Some(at.clone());
        cache.pointer = tools[1].map(|r| (r.x + 4.0, r.y + 4.0));
        let l = screens::frame(&mut c, &mut f, &mut cache, &t, "psboot", &items, 2, None, &notes, None, 6);
        keep(&c, &format!(".n4-focus-{name}"));
        let m = &l.drawn.as_ref().unwrap().menu;
        assert!(m.screen.at(&at).unwrap().run.states & FOCUS != 0);
        // A tool shows its state only.
        assert!(l.hovered.is_none() && m.screen.at(&m.items[7].path).unwrap().run.states & HOVER == 0);
        assert_eq!(l.buttons.len(), 1);
    }
    // At 720 lines everything is two thirds as large and as far.
    for (a, b) in cells[0].iter().zip(&cells[1]) {
        let (Some(a), Some(b)) = (a, b) else { panic!("{a:?} {b:?}") };
        for (x, y) in [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)] {
            assert!((x * 2.0 / 3.0 - y).abs() <= 1.5, "{a:?} {b:?}");
        }
    }
}

/// Fourteen entries: the six of [`items`] over again, each with its own name.
fn many() -> Vec<Item> {
    let six = &items()[..6];
    (0..14).map(|i| Item { title: format!("{} ({i})", six[i % 6].title), ..six[i % 6].clone() }).collect()
}

/// A native grid of fourteen entries, shrunk and scrolled to the picked one; its countdown, with a shadow wider
/// than its box, drawn again alone is what a whole frame draws.
#[test]
fn a_grid_and_its_countdown_drawn_again_alone() {
    let t = native("grid");
    let items = many();
    let mut f = Fonts::new();
    for (w, h, name) in [(1920, 1080, "1080"), (1280, 720, "720"), (3840, 2160, "2160")] {
        let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
        let l = screens::frame(&mut c, &mut f, &mut cache, &t, "", &items, 12, Some(0.6), &[], None, 0);
        keep(&c, &format!(".n5-grid-{name}"));
        let shown: Vec<usize> = (0..14).filter(|&i| l.cells[i].is_some()).collect();
        assert!(shown.contains(&12) && !shown.contains(&0), "{shown:?}");
        // Round the ends too, to a row that is scrolled away.
        assert_eq!((l.step(12, 14, Key::Down, true), l.step(5, 14, Key::Up, true)), (5, 12));
        let cd = l.countdown.as_ref().expect("a countdown in the picked item");
        let n = cd.menu.screen.at(&cd.path).unwrap();
        let s = h as f32 / 1080.0;
        assert!(n.laid.shrink > 0.0 && n.laid.shrink < 1.0);
        assert!((cd.area.h as f32) > n.laid.outer.h as f32 * s + 10.0 * s, "the shadow is in the area");
        let again = crate::tree::screen::tick(&mut c, &mut f, &mut cache, &t, cd, 0.25).unwrap();
        assert_eq!((again.x, again.y), (cd.area.x, cd.area.y));
        let mut whole = Canvas::new(w, h);
        screens::frame(&mut whole, &mut f, &mut Cache::default(), &t, "", &items, 12, Some(0.25), &[], None, 0);
        let off = c.px.iter().zip(&whole.px).filter(|(a, b)| a != b).count();
        assert_eq!(off, 0, "{off} pixels differ at {w}x{h}");
    }
}

/// A native tree's installer bar in its place (here the built-in one, grafted), nothing of psboot's over it; drawn
/// again alone for a new part, a moving bar's clock or a longer step, it is what a whole frame draws.
#[test]
fn a_native_installer_bar_drawn_again_alone() {
    use crate::menu::{Bar, BarAt};
    let t = native("grid");
    let items = many();
    let mut f = Fonts::new();
    let bar = |part: Option<f32>, at: f32, step: &str| BarAt {
        bar: Bar { step: step.into(), part, detail: "1.2 of 2.9 GB".into() },
        at,
    };
    let frame = |c: &mut Canvas, f: &mut Fonts, cache: &mut Cache, b: &BarAt| {
        screens::frame(c, f, cache, &t, "Installing", &items, 12, None, &[], Some(b), 0)
    };
    for (w, h, name) in [(1920, 1080, "1080"), (1280, 720, "720")] {
        let pairs = [
            (bar(Some(0.4), 0.3, "Copying"), bar(Some(0.6), 0.5, "Copying")),
            (bar(None, 0.5, "Waiting for the network"), bar(None, 1.25, "Waiting for the network")),
            (bar(Some(0.2), 0.2, "Copying"), bar(Some(0.2), 0.2, "Copying what is left, which takes a while")),
        ];
        for (i, (a, b)) in pairs.iter().enumerate() {
            let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
            let l = frame(&mut c, &mut f, &mut cache, a);
            assert!(l.bar.is_none(), "psboot's own bar is not drawn over a native tree");
            let bd = l.tree_bar.as_ref().expect("the bar in its place");
            let before = c.px.clone();
            assert!(crate::tree::screen::bar_tick(&mut c, &mut f, &mut cache, &t, bd, b).is_some());
            assert!(c.px != before, "{i}: the bar changed");
            let mut whole = Canvas::new(w, h);
            let l = frame(&mut whole, &mut f, &mut Cache::default(), b);
            let off = c.px.iter().zip(&whole.px).filter(|(p, q)| p != q).count();
            assert_eq!(off, 0, "{i}: {off} pixels differ at {w}x{h}");
            keep(&whole, &format!(".n5-bar{i}-{name}"));
            // A bar that stops moving or starts is a whole frame again.
            let other = bar(if a.bar.part.is_some() { None } else { Some(0.5) }, 0.5, "x");
            let bd = l.tree_bar.as_ref().unwrap();
            assert!(crate::tree::screen::bar_tick(&mut c, &mut f, &mut cache, &t, bd, &other).is_none());
        }
    }
}
