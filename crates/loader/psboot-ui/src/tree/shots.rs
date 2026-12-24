//! The test theme under tests/burg/themes drawn as the boot menu and as a message, its pictures kept with
//! `PSBOOT_UI_PPM` as the other pictures are; and the program that made its pictures.
use super::prompt::tests::shipped;
use crate::bind;
use crate::frame::Cache;
use crate::gfx::{Canvas, Fonts, Rect};
use crate::menu::Item;
use crate::out::screens;
use crate::render::widgets::tests::keep;
use crate::theme::Theme;
use psboot_core::icon::Look;
use std::path::{Path, PathBuf};

fn themes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/burg/themes")
}

fn theme() -> Theme {
    Theme::burg(&themes(), "plain").expect("the test theme makes a boot menu")
}

/// Six entries, the fifth with no class in the theme and no icon, the sixth to be warned of; three tools.
fn items() -> Vec<Item> {
    let entry = |title: &str, id: &str| Item {
        title: title.into(),
        root: "SSD".into(),
        look: Look { name: title.into(), ids: vec![id.into()], ..Default::default() },
        edit: true,
        ..Default::default()
    };
    let mut v = vec![
        entry("Fedora Linux 43", "fedora"),
        entry("Ubuntu 24.04", "ubuntu"),
        entry("Debian 13", "debian"),
        entry("Windows 11", "windows"),
        Item {
            look: Look { color: Some(0x1793d1), ..entry("Arch Linux", "arch").look },
            ..entry("Arch Linux", "arch")
        },
        Item {
            warn: true,
            look: Look::system("network", "Network", crate::accent::NETWORK),
            ..entry("Network boot", "network")
        },
    ];
    for (t, id) in [("Wi-Fi", "wifi"), ("Bluetooth", "bluetooth"), ("Power", "power")] {
        v.push(Item {
            title: t.into(),
            look: Look::system(id, t, crate::accent::DEVICE),
            tool: true,
            ..Default::default()
        });
    }
    v
}

fn draw(c: &mut Canvas, cache: &mut Cache, t: &Theme, sel: usize, left: Option<f32>) -> crate::frame::Layout {
    let mut f = Fonts::new();
    let notes = ["Network: eth0: 192.168.7.20".to_string()];
    screens::frame(c, &mut f, cache, t, "psboot", &items(), sel, left, &notes, None, bind::COMMANDS)
}

/// What a BURG theme has no place for: an entry with versions is marked and says the key, a list's rows their values,
/// the picked one all of it.
#[test]
fn a_burg_theme_shows_versions_and_values() {
    let t = theme();
    let (mut c, mut f, mut cache) = (Canvas::new(1920, 1080), Fonts::new(), Cache::default());
    let mut show = |items: &[Item], sel, keys, name: &str| {
        let l = screens::frame(&mut c, &mut f, &mut cache, &t, "Fedora Linux", items, sel, None, &[], None, keys);
        keep(&c, name);
        (l, c.px.clone())
    };
    let mut menu = items();
    let plain = show(&menu, 1, 0, ".burg-one-version").1;
    menu[0].more = true;
    let (l, px) = show(&menu, 1, 0, ".burg-versions");
    let (item, mark) = (l.cells[0].unwrap(), l.marks[0].1);
    assert_eq!((l.marks.len(), l.marks[0].0), (1, 0));
    assert!(item.contains(mark.x, mark.y) && item.contains(mark.x + mark.w - 1.0, mark.y + mark.h - 1.0));
    // Only the mark is new until the entry is picked.
    let new = (0..px.len()).filter(|&i| px[i] != plain[i]);
    let all: Vec<usize> = new.filter(|i| !mark.contains((i % 1920) as f32, (i / 1920) as f32)).collect();
    assert!(all.is_empty() && px != plain);
    show(&menu, 0, 0, ".burg-versions-picked");
    let row = |value: &str| Item { title: "Fedora Linux 43".into(), value: value.into(), ..Default::default() };
    let keys = bind::BACK | bind::LIST;
    let old = show(&[row("6.17.8"), row("6.17.7")], 0, keys, ".burg-list").1;
    assert!(show(&[row("6.17.8"), row("6.16.1")], 0, keys, ".burg-list-other").1 != old);
}

fn inside(r: &Rect, c: &Canvas) -> bool {
    r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= c.w as f32 && r.y + r.h <= c.h as f32 && r.w > 0.0 && r.h > 0.0
}

#[test]
fn the_test_theme_draws_the_boot_menu() {
    let t = theme();
    assert_eq!(t.vignette, 0.0);
    // Its fonts: one by its family, BURG's graphics font by name; none for a family not there.
    let faces = &t.own.as_ref().unwrap().faces;
    assert_eq!(faces.find("Blocky Bold 26").map(|f| f.name.as_str()), Some("Blocky Regular 21"));
    assert_eq!(faces.find(super::pf2::DEFAULT).map(|f| f.name.as_str()), Some("Unifont Regular 16"));
    assert!(faces.find("Sans Bold 20").is_none());
    let mut cells = vec![];
    for (w, h, name) in [(1920, 1080, "1080"), (3840, 2160, "2160")] {
        let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
        let first = draw(&mut c, &mut cache, &t, 0, Some(0.6));
        keep(&c, &format!(".burg-{name}-first"));
        // The countdown drawn again alone is the frame's own; with less left, only its place changes.
        let was = c.px.clone();
        let mut f = Fonts::new();
        let cd = first.countdown.as_ref().expect("a countdown");
        let a = super::screen::tick(&mut c, &mut f, &mut cache, &t, cd, 0.6).unwrap();
        assert!(c.px == was);
        super::screen::tick(&mut c, &mut f, &mut cache, &t, cd, 0.2).unwrap();
        let changed: Vec<usize> = (0..was.len()).filter(|&i| c.px[i] != was[i]).collect();
        let at = |i: &usize| (a.x..a.x + a.w).contains(&(i % c.w)) && (a.y..a.y + a.h).contains(&(i / c.w));
        assert!(!changed.is_empty() && changed.iter().all(at));
        // Four of the nine items fit; the first four are shown, the last ones are scrolled away.
        let shown: Vec<&Rect> = first.cells.iter().flatten().collect();
        assert_eq!(shown.len(), 4);
        assert!(first.cells[..4].iter().all(Option::is_some) && first.cells[8].is_none());
        assert!(shown.iter().all(|r| inside(r, &c)));
        assert_eq!(first.hit(shown[1].x + 5.0, shown[1].y + 5.0), Some(1));
        assert_eq!((first.step(0, true), first.step(3, false)), (1, 2));
        assert_eq!(first.buttons.len(), 3);
        // The second picked: its item looks otherwise, the first's too.
        let one = cells_px(&c, first.cells[1].unwrap());
        let zero = cells_px(&c, first.cells[0].unwrap());
        draw(&mut c, &mut cache, &t, 1, None);
        assert!(cells_px(&c, first.cells[1].unwrap()) != one && cells_px(&c, first.cells[0].unwrap()) != zero);
        draw(&mut c, &mut cache, &t, 4, None);
        keep(&c, &format!(".burg-{name}-middle"));
        let last = draw(&mut c, &mut cache, &t, 8, None);
        keep(&c, &format!(".burg-{name}-last"));
        assert!(last.cells[8].is_some() && last.cells[0].is_none());
        assert!(last.countdown.is_none());
        cells.push((first.cells.clone(), last.cells.clone()));
    }
    // At 2160 lines everything is twice as large and twice as far.
    let twice = |r: &Option<Rect>| r.map(|r| Rect { x: r.x * 2.0, y: r.y * 2.0, w: r.w * 2.0, h: r.h * 2.0 });
    assert_eq!(cells[0].0.iter().map(twice).collect::<Vec<_>>(), cells[1].0);
    assert_eq!(cells[0].1.iter().map(twice).collect::<Vec<_>>(), cells[1].1);
}

fn cells_px(c: &Canvas, r: Rect) -> Vec<u32> {
    let (x0, y0) = (r.x as usize, r.y as usize);
    (y0..y0 + r.h as usize).flat_map(|y| c.px[y * c.w + x0..y * c.w + x0 + r.w as usize].to_vec()).collect()
}

#[test]
fn a_message_in_the_test_theme() {
    let t = theme();
    let (mut c, mut f, mut cache) = (Canvas::new(1920, 1080), Fonts::new(), Cache::default());
    let why = "Nothing checks what comes from tftp://192.168.7.1:\nanyone on this network can have put it there.";
    crate::out::screens::prompt(
        &mut c,
        &mut f,
        &mut cache,
        &t,
        "psboot",
        "Boot Fedora Linux 43?",
        None,
        why,
        None,
        &bind::CONFIRM.hints(0),
    );
    keep(&c, ".burg-prompt");
    // The theme's background, not psboot's gradient: its corner is the picture's.
    let mut d = Canvas::new(1920, 1080);
    Cache::default().background(&mut d, &Theme::default());
    assert!(c.px[0] != d.px[0]);
    // A menu to go back from has its title, in the theme's text colour.
    let items = items();
    let back =
        screens::frame(&mut c, &mut f, &mut cache, &t, "Fedora Linux 43", &items[..3], 0, None, &[], None, bind::BACK);
    keep(&c, ".burg-submenu");
    assert_eq!(back.cells.iter().flatten().count(), 3);
}

/// The native test theme under tests/native/themes: theme.toml with a theme.ui, drawn by the tree at psboot's
/// scale, `h/1080`.
#[test]
fn the_native_test_theme_draws_the_boot_menu() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/native/themes/row");
    let t = Theme::from_dir(&std::fs::read_to_string(dir.join("theme.toml")).unwrap(), &dir);
    let b = t.own.as_ref().expect("the native test theme makes a boot menu");
    assert_eq!(b.dialect, super::value::Dialect::Native);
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
fn native(name: &str) -> Theme {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/native/themes").join(name);
    Theme::from_dir(&std::fs::read_to_string(dir.join("theme.toml")).unwrap(), &dir)
}

/// The native paint test theme: fills, corners, strokes, shadows, see-through panels, text set every way, bars,
/// rings and every picture source, at 1080 and 720 lines; and once at 2160, timed.
#[test]
fn the_native_paint_theme_draws_each_of_its_properties() {
    let t = native("paint");
    assert!(t.own.is_some(), "the paint test theme makes a boot menu");
    for (w, h, name) in [(1920, 1080, "1080"), (1280, 720, "720"), (3840, 2160, "2160")] {
        let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
        let started = std::time::Instant::now();
        let l = draw(&mut c, &mut cache, &t, 1, Some(0.4));
        let first = started.elapsed();
        let again = std::time::Instant::now();
        draw(&mut c, &mut cache, &t, 2, Some(0.3));
        draw(&mut c, &mut cache, &t, 1, Some(0.4));
        eprintln!("paint at {w}x{h}: first frame {first:?}, then {:?} a frame", again.elapsed() / 2);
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

/// A selection move at 3840x2160 timed: the menu drawn by the today test tree, by the built-in tree as the default
/// theme and as `light`, and by `classic`'s own tree:
/// `cargo test --release -p psboot-ui -- --ignored a_4k_selection_move --nocapture`.
#[test]
#[ignore]
fn a_4k_selection_move_timed() {
    let mut items = items();
    items[1].root = "SSD".into();
    let notes = ["Network: eth0: 192.168.7.20".to_string()];
    let mut f = Fonts::new();
    let themes = [
        ("today", native("today")),
        ("built-in", shipped(None)),
        ("light", shipped(Some("light"))),
        ("classic", shipped(Some("classic"))),
    ];
    for (name, t) in themes {
        let (mut c, mut cache) = (Canvas::new(3840, 2160), Cache::default());
        let mut frame = |sel: usize| {
            screens::frame(&mut c, &mut f, &mut cache, &t, "", &items, sel, Some(0.4), &notes, None, bind::COMMANDS);
        };
        frame(0);
        let mut best = std::time::Duration::MAX;
        let started = std::time::Instant::now();
        for i in 0..20 {
            let one = std::time::Instant::now();
            frame(1 + i % 4);
            best = best.min(one.elapsed());
        }
        eprintln!("{name}: {:?} a move, {best:?} at best", started.elapsed() / 20);
    }
}

/// The native test theme with places for psboot's own parts: its tools, notes, title, detail, hints, warning
/// mark, countdown and states drawn where it puts them, nothing of psboot's drawn over it.
#[test]
fn the_native_places_theme_holds_psboots_parts() {
    use super::state::{FOCUS, HOVER};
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
        assert!(m.screen.at(&m.items[7].path).unwrap().run.states & HOVER != 0);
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
        let cd = l.countdown.as_ref().expect("a countdown in the picked item");
        let n = cd.menu.screen.at(&cd.path).unwrap();
        let s = h as f32 / 1080.0;
        assert!(n.laid.shrink > 0.0 && n.laid.shrink < 1.0);
        assert!((cd.area.h as f32) > n.laid.outer.h as f32 * s + 10.0 * s, "the shadow is in the area");
        let again = super::screen::tick(&mut c, &mut f, &mut cache, &t, cd, 0.25).unwrap();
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
            assert!(super::screen::bar_tick(&mut c, &mut f, &mut cache, &t, bd, b).is_some());
            assert!(c.px != before, "{i}: the bar changed");
            let mut whole = Canvas::new(w, h);
            let l = frame(&mut whole, &mut f, &mut Cache::default(), b);
            let off = c.px.iter().zip(&whole.px).filter(|(p, q)| p != q).count();
            assert_eq!(off, 0, "{i}: {off} pixels differ at {w}x{h}");
            keep(&whole, &format!(".n5-bar{i}-{name}"));
            // A bar that stops moving or starts is a whole frame again.
            let other = bar(if a.bar.part.is_some() { None } else { Some(0.5) }, 0.5, "x");
            let bd = l.tree_bar.as_ref().unwrap();
            assert!(super::screen::bar_tick(&mut c, &mut f, &mut cache, &t, bd, &other).is_none());
        }
    }
}

/// A theme with no screen is no BURG theme: psboot's own look.
#[test]
fn a_theme_without_a_menu_is_psboots_own() {
    let dir = super::node::tests::scratch("nomenu");
    super::node::tests::put(&dir, "t/theme", "screen { panel { } }");
    assert!(Theme::burg(&dir, "t").is_none());
}

/// Capitals, digits and a few marks drawn on a grid of 5×7 for the test theme's font, a row a string.
const BLOCKY: &[(char, [&str; 7])] = &[
    ('A', [" ### ", "#   #", "#   #", "#####", "#   #", "#   #", "#   #"]),
    ('B', ["#### ", "#   #", "#   #", "#### ", "#   #", "#   #", "#### "]),
    ('C', [" ####", "#    ", "#    ", "#    ", "#    ", "#    ", " ####"]),
    ('D', ["#### ", "#   #", "#   #", "#   #", "#   #", "#   #", "#### "]),
    ('E', ["#####", "#    ", "#    ", "#### ", "#    ", "#    ", "#####"]),
    ('F', ["#####", "#    ", "#    ", "#### ", "#    ", "#    ", "#    "]),
    ('G', [" ####", "#    ", "#    ", "# ###", "#   #", "#   #", " ####"]),
    ('H', ["#   #", "#   #", "#   #", "#####", "#   #", "#   #", "#   #"]),
    ('I', ["#####", "  #  ", "  #  ", "  #  ", "  #  ", "  #  ", "#####"]),
    ('J', ["  ###", "   # ", "   # ", "   # ", "   # ", "#  # ", " ##  "]),
    ('K', ["#   #", "#  # ", "# #  ", "##   ", "# #  ", "#  # ", "#   #"]),
    ('L', ["#    ", "#    ", "#    ", "#    ", "#    ", "#    ", "#####"]),
    ('M', ["#   #", "## ##", "# # #", "# # #", "#   #", "#   #", "#   #"]),
    ('N', ["#   #", "##  #", "# # #", "#  ##", "#   #", "#   #", "#   #"]),
    ('O', [" ### ", "#   #", "#   #", "#   #", "#   #", "#   #", " ### "]),
    ('P', ["#### ", "#   #", "#   #", "#### ", "#    ", "#    ", "#    "]),
    ('Q', [" ### ", "#   #", "#   #", "#   #", "# # #", "#  # ", " ## #"]),
    ('R', ["#### ", "#   #", "#   #", "#### ", "# #  ", "#  # ", "#   #"]),
    ('S', [" ####", "#    ", "#    ", " ### ", "    #", "    #", "#### "]),
    ('T', ["#####", "  #  ", "  #  ", "  #  ", "  #  ", "  #  ", "  #  "]),
    ('U', ["#   #", "#   #", "#   #", "#   #", "#   #", "#   #", " ### "]),
    ('V', ["#   #", "#   #", "#   #", "#   #", "#   #", " # # ", "  #  "]),
    ('W', ["#   #", "#   #", "#   #", "# # #", "# # #", "## ##", "#   #"]),
    ('X', ["#   #", "#   #", " # # ", "  #  ", " # # ", "#   #", "#   #"]),
    ('Y', ["#   #", "#   #", " # # ", "  #  ", "  #  ", "  #  ", "  #  "]),
    ('Z', ["#####", "    #", "   # ", "  #  ", " #   ", "#    ", "#####"]),
    ('0', [" ### ", "#   #", "#  ##", "# # #", "##  #", "#   #", " ### "]),
    ('1', ["  #  ", " ##  ", "  #  ", "  #  ", "  #  ", "  #  ", " ### "]),
    ('2', [" ### ", "#   #", "    #", "   # ", "  #  ", " #   ", "#####"]),
    ('3', ["#####", "   # ", "  #  ", "   # ", "    #", "#   #", " ### "]),
    ('4', ["   # ", "  ## ", " # # ", "#  # ", "#####", "   # ", "   # "]),
    ('5', ["#####", "#    ", "#### ", "    #", "    #", "#   #", " ### "]),
    ('6', ["  ## ", " #   ", "#    ", "#### ", "#   #", "#   #", " ### "]),
    ('7', ["#####", "    #", "   # ", "  #  ", " #   ", " #   ", " #   "]),
    ('8', [" ### ", "#   #", "#   #", " ### ", "#   #", "#   #", " ### "]),
    ('9', [" ### ", "#   #", "#   #", " ####", "    #", "   # ", " ##  "]),
    ('.', ["     ", "     ", "     ", "     ", "     ", " ##  ", " ##  "]),
    (':', ["     ", " ##  ", " ##  ", "     ", " ##  ", " ##  ", "     "]),
    ('-', ["     ", "     ", "     ", " ### ", "     ", "     ", "     "]),
    ('\'', ["  #  ", "  #  ", "     ", "     ", "     ", "     ", "     "]),
    ('!', ["  #  ", "  #  ", "  #  ", "  #  ", "  #  ", "     ", "  #  "]),
    ('?', [" ### ", "#   #", "    #", "   # ", "  #  ", "     ", "  #  "]),
];

/// The test theme's fonts, made here: "Blocky Regular 21", the grid above at 3 pixels a cell; and "Unifont Regular
/// 16", BURG's graphics font's name, with only the shades U+2591 and U+2592 in cells of 8×16, for glyph fills.
pub(crate) fn test_fonts() -> (Vec<u8>, Vec<u8>) {
    use super::pf2::tests::{draft, write};
    let mut glyphs: Vec<_> = BLOCKY
        .iter()
        .map(|(c, rows)| {
            let big: Vec<String> = rows
                .iter()
                .flat_map(|r| {
                    let wide: String = r.chars().flat_map(|c| [if c == '#' { '#' } else { '.' }; 3]).collect();
                    [wide.clone(), wide.clone(), wide]
                })
                .collect();
            draft(*c as u32, &big, 0, 0, 18)
        })
        .collect();
    glyphs.push(draft::<&str>(' ' as u32, &[], 0, 0, 12));
    let blocky = write("Blocky Regular 21", "Blocky", false, 21, 21, 6, &glyphs);
    let shade = |dense: bool| -> Vec<String> {
        (0..16)
            .map(|y: usize| {
                (0..8)
                    .map(|x: usize| if (x + y).is_multiple_of(4) || dense && (x + y) % 4 == 2 { '#' } else { '.' })
                    .collect()
            })
            .collect()
    };
    let (light, medium) = (shade(false), shade(true));
    let cells = write(
        "Unifont Regular 16",
        "Unifont",
        false,
        16,
        14,
        2,
        &[draft(0x2591, &light, 0, -2, 8), draft(0x2592, &medium, 0, -2, 8)],
    );
    (blocky, cells)
}

/// A TGA of 32 bits, run-length coded, its rows from the bottom as most writers put them.
fn tga(w: u16, h: u16, px: &dyn Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut b = super::tga::tests::head(10, (0, 0, 0, 0), w, h, 32, 8);
    let all: Vec<[u8; 4]> = (0..h as u32)
        .rev()
        .flat_map(|y| (0..w as u32).map(move |x| (x, y)))
        .map(|(x, y)| {
            let [r, g, bl, a] = px(x, y);
            [bl, g, r, a]
        })
        .collect();
    let mut i = 0;
    while i < all.len() {
        let run = all[i..].iter().take(128).take_while(|&&p| p == all[i]).count();
        if run > 1 {
            b.push(0x80 | (run - 1) as u8);
            b.extend(all[i]);
        } else {
            b.push(0);
            b.extend(all[i]);
        }
        i += run.max(1);
    }
    b
}

/// The pictures and fonts of the test theme, written again into tests/burg/themes; tests/burg/themes/plain/back.jpg is
/// made from the back.ppm it writes with `convert back.ppm -quality 88 back.jpg`.
#[test]
#[ignore]
fn make_the_test_themes_pictures() {
    let root = themes();
    let save = |name: &str, w: u32, h: u32, px: &dyn Fn(u32, u32) -> [u8; 4]| {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba);
        let mut wr = e.write_header().unwrap();
        let data: Vec<u8> = (0..w * h).flat_map(|i| px(i % w, i / w)).collect();
        wr.write_image_data(&data).unwrap();
        drop(wr);
        std::fs::write(root.join(name), out).unwrap();
    };
    // How much of the pixel (x, y) a box with round corners covers.
    let rounded = |x: u32, y: u32, size: f32, r: f32, inset: f32| {
        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
        let (lo, hi) = (inset + r, size - inset - r);
        let dx = (lo - cx).max(cx - hi).max(0.0);
        let dy = (lo - cy).max(cy - hi).max(0.0);
        (0.5 - ((dx * dx + dy * dy).sqrt() - r)).clamp(0.0, 1.0)
    };
    let over = |under: [f32; 4], top: [f32; 4]| {
        let a = top[3] + under[3] * (1.0 - top[3]);
        let ch = |i: usize| if a > 0.0 { (top[i] * top[3] + under[i] * under[3] * (1.0 - top[3])) / a } else { 0.0 };
        [ch(0), ch(1), ch(2), a]
    };
    let rgba = |c: [f32; 4]| [c[0], c[1], c[2], c[3]].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let rgb = |hex: u32, a: f32| {
        [(hex >> 16 & 0xff) as f32 / 255.0, (hex >> 8 & 0xff) as f32 / 255.0, (hex & 0xff) as f32 / 255.0, a]
    };

    // A frame of 48 x 48 cut into nine pieces of 16 x 16.
    let frame = |prefix: &str, fill: [f32; 4], line: [f32; 4], width: f32| {
        let px = |x: u32, y: u32| {
            let outer = rounded(x, y, 48.0, 14.0, 1.0);
            let inner = rounded(x, y, 48.0, 14.0 - width, 1.0 + width);
            let f = [fill[0], fill[1], fill[2], fill[3] * inner];
            let l = [line[0], line[1], line[2], line[3] * (outer - inner).max(0.0)];
            rgba(over(f, l))
        };
        for (name, (cx, cy)) in [
            ("tl", (0, 0)),
            ("t", (1, 0)),
            ("tr", (2, 0)),
            ("l", (0, 1)),
            ("bg", (1, 1)),
            ("r", (2, 1)),
            ("bl", (0, 2)),
            ("b", (1, 2)),
            ("br", (2, 2)),
        ] {
            save(&format!("plain/{prefix}-{name}.png"), 16, 16, &|x, y| px(x + 16 * cx, y + 16 * cy));
        }
    };
    frame("box", rgb(0x10141e, 0.78), rgb(0xffffff, 0.16), 1.5);
    frame("sel", rgb(0x5b8def, 0.26), rgb(0x8db4ff, 1.0), 3.0);
    save("plain/stripe.png", 8, 8, &|x, y| {
        rgba(if (x + y) % 8 == 0 { rgb(0x2a3448, 0.9) } else { rgb(0x0c1018, 0.86) })
    });
    save("plain/fg.png", 8, 8, &|_, y| rgba(rgb(if y < 4 { 0x8db4ff } else { 0x6f9cf0 }, 1.0)));
    save("plain/bg.png", 8, 8, &|_, _| rgba(rgb(0xffffff, 0.14)));
    let tick = tga(8, 8, &|x, y| rgba(rgb(0xdfe8ff, rounded(x, y, 8.0, 3.5, 0.5))));
    std::fs::write(root.join("plain/tick.tga"), tick).unwrap();
    let (blocky, cells) = test_fonts();
    std::fs::create_dir_all(root.join("fonts")).unwrap();
    std::fs::write(root.join("fonts/blocky.pf2"), blocky).unwrap();
    std::fs::write(root.join("plain/cells.pf2"), cells).unwrap();

    // Icons: a disc with a letter, grey and small, or in the system's colour and large when picked.
    let mut f = Fonts::new();
    let mut icon = |name: &str, size: u32, color: u32, letter: &str| {
        let mut c = Canvas::new(size as usize, size as usize);
        let fs = size as f32 * 0.56;
        let w = f.width(true, fs, letter);
        f.text(&mut c, true, fs, (size as f32 - w) / 2.0, size as f32 * 0.70, 0xffffff, letter);
        let px = |x: u32, y: u32| {
            let disc = rounded(x, y, size as f32, size as f32 / 2.0 - 2.0, 1.0);
            let shade = 1.0 - 0.25 * y as f32 / size as f32;
            let base = rgb(color, disc);
            let base = [base[0] * shade, base[1] * shade, base[2] * shade, base[3]];
            let ink = (c.px[(y * size + x) as usize] & 0xff) as f32 / 255.0;
            rgba(over(base, [1.0, 1.0, 1.0, ink * disc]))
        };
        save(name, size, size, &px);
    };
    for (os, color, letter) in [
        ("fedora", 0x3c6eb4, "f"),
        ("ubuntu", 0xe95420, "u"),
        ("debian", 0xc70036, "d"),
        ("windows", 0x0078d4, "w"),
        ("unknown", 0x6b7280, "?"),
    ] {
        icon(&format!("icons/grey_{os}.png"), 72, 0x59606c, letter);
        icon(&format!("icons/{os}.png"), 104, color, letter);
    }

    // The background, to be made a JPEG: a dusk gradient with two soft glows.
    let (w, h) = (640u32, 360u32);
    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let t = y as f32 / h as f32;
            let glow = |gx: f32, gy: f32, r: f32| (1.0 - ((x as f32 - gx).hypot(y as f32 - gy) / r)).max(0.0).powi(2);
            let (g1, g2) = (glow(150.0, 90.0, 260.0), glow(520.0, 300.0, 300.0));
            let c = [
                0.05 + 0.10 * t + 0.20 * g2 + 0.05 * g1,
                0.07 + 0.03 * t + 0.10 * g1 + 0.04 * g2,
                0.14 + 0.08 * t + 0.30 * g1 + 0.12 * g2,
            ];
            ppm.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8));
        }
    }
    std::fs::write(root.join("plain/back.ppm"), ppm).unwrap();
}

/// The test theme's keys: its own bindings, one mapped to another, and a command that is not psboot's.
#[test]
fn the_test_themes_keys() {
    use super::keys::{Action, KeyName};
    let t = theme();
    let b = t.own.as_ref().unwrap();
    assert_eq!(b.key(KeyName::F(9)), Some(&Action::Off));
    assert_eq!(b.key(KeyName::F(10)), Some(&Action::Restart));
    assert_eq!(b.key(KeyName::Char('n')), Some(&Action::NextClass(None)));
    assert_eq!(b.key(KeyName::Char('q')), Some(&Action::Back));
    // Tab is not bound: BURG's own meaning, the next anchor, comes from psboot's screen; F6 is Tab.
    assert_eq!(b.key(KeyName::Tab), None);
    assert_eq!(b.key(KeyName::F(6)), Some(&Action::NextAnchor));
    assert_eq!(b.key(KeyName::F(7)), Some(&Action::PrevAnchor));
    assert_eq!(b.key(KeyName::Char('x')), None);
    // The next of the same class: the only Fedora is itself; Windows from Fedora; none of a class not there or
    // from an item with no class.
    let items = items();
    let next = |from, class| super::screen::next_class(b, &items, from, class);
    assert_eq!((next(0, None), next(0, Some("windows")), next(1, Some("fedora"))), (Some(0), Some(3), Some(0)));
    assert_eq!((next(0, Some("haiku")), next(4, None)), (None, None));
}

/// psboot's screens in the test theme's dialogs over its boot menu: a message, a question, a line typed, a
/// passphrase and an entry; and each one's picture.
#[test]
fn dialogs_in_the_test_theme() {
    use super::screen::{Shown, dialog};
    use crate::osk::Osk;
    let t = theme();
    let b = t.own.as_ref().unwrap();
    let (mut c, mut f, mut cache) = (Canvas::new(1920, 1080), Fonts::new(), Cache::default());
    draw(&mut c, &mut cache, &t, 1, None);
    let mut show =
        |cache: &mut Cache, label: &str, note: &str, typed: Shown, osk: Option<&Osk>, keys: &[bind::Shown]| {
            dialog(&mut c, &mut f, cache, &t, b, "psboot", label, note, typed, osk, keys).map(|k| (k, c.px.clone()))
        };
    let why = "Nothing checks what comes from tftp://192.168.7.1: anyone on this network can have put it there.";
    let (_, px) = show(
        &mut cache,
        "Network boot has no signature.",
        why,
        Shown::Message { answer: true },
        None,
        &bind::TELL.hints(0),
    )
    .expect("the theme's message");
    // Its OK button is a hint to click, as Enter.
    assert!(cache.hints.iter().filter(|h| h.0 == 0).count() == 2);
    keep(&Canvas { px, ..Canvas::new(1920, 1080) }, ".r2c-message");
    let (_, px) =
        show(&mut cache, "Boot Fedora Linux 43?", why, Shown::Message { answer: true }, None, &bind::confirm("boot"))
            .unwrap();
    keep(&Canvas { px, ..Canvas::new(1920, 1080) }, ".r2c-question");
    // While something takes a while, no button.
    let (_, busy) = show(&mut cache, "Starting Wi-Fi", "", Shown::Message { answer: false }, None, &[]).unwrap();
    assert!(cache.hints.is_empty());
    keep(&Canvas { px: busy, ..Canvas::new(1920, 1080) }, ".r2c-busy");

    let osk = Osk::default();
    let line = Shown::Line { text: "Home network 5G", at: 6, secret: false };
    let (keys, px) = show(&mut cache, "Wi-Fi name", "", line, Some(&osk), &bind::LINE.screen.hints(0)).unwrap();
    assert!(!keys.is_empty());
    keep(&Canvas { px, ..Canvas::new(1920, 1080) }, ".r2c-line");

    // A passphrase shows as stars: two of the same length look the same, whatever they are.
    cache.caps = true;
    let secret = |text: &'static str| Shown::Line { text, at: 8, secret: true };
    let hints = bind::LINE.screen.hints(0);
    let (_, one) = show(&mut cache, "Passphrase for SSD", "", secret("••••••••"), Some(&osk), &hints).unwrap();
    let (_, two) = show(&mut cache, "Passphrase for SSD", "", secret("********"), Some(&osk), &hints).unwrap();
    assert!(one == two);
    keep(&Canvas { px: one, ..Canvas::new(1920, 1080) }, ".r2c-secret");
    cache.caps = false;

    let lines: Vec<String> = [
        "load_video",
        "insmod gzio",
        "search --no-floppy --fs-uuid --set=root 1b2c3d4e",
        "linux /vmlinuz-6.12 root=UUID=1b2c3d4e ro quiet splash",
        "initrd /initrd.img-6.12",
    ]
    .map(String::from)
    .to_vec();
    let entry = Shown::Lines { lines: &lines, at: (3, 26) };
    let note = "Ctrl-x boots these lines once; nothing is saved.";
    let (_, px) =
        show(&mut cache, "Fedora Linux 43", note, entry, None, &bind::ENTRY.screen.hints(bind::SHELL)).unwrap();
    keep(&Canvas { px, ..Canvas::new(1920, 1080) }, ".r2c-entry");
    // More lines than its editor takes: psboot's own screen.
    let many = vec![String::new(); 101];
    let entry = Shown::Lines { lines: &many, at: (0, 0) };
    assert!(show(&mut cache, "Fedora Linux 43", "", entry, None, &[]).is_none());
}

/// A dialog that comes up during the countdown, which stops then, does not show it.
#[test]
fn a_dialog_comes_up_over_no_countdown() {
    use super::screen::{Shown, dialog};
    let t = theme();
    let b = t.own.as_ref().unwrap();
    let mut f = Fonts::new();
    let mut shown = |left: Option<f32>| {
        let (mut c, mut cache) = (Canvas::new(1920, 1080), Cache::default());
        let l = draw(&mut c, &mut cache, &t, 1, left);
        let area = l.countdown.as_ref().map(|cd| cd.area);
        let ask = Shown::Message { answer: true };
        dialog(&mut c, &mut f, &mut cache, &t, b, "psboot", "Boot?", "", ask, None, &bind::confirm("boot")).unwrap();
        (c, area)
    };
    let (counting, area) = shown(Some(0.6));
    let (still, _) = shown(None);
    let a = area.expect("a countdown");
    let part = |c: &Canvas| cells_px(c, Rect { x: a.x as f32, y: a.y as f32, w: a.w as f32, h: a.h as f32 });
    assert!(part(&counting) == part(&still));
}

/// A submenu pops up by the picked item; Tab's anchors take the focus to the theme's buttons, whose actions Enter
/// does.
#[test]
fn a_popup_and_the_focus_in_the_test_theme() {
    use super::keys::Action;
    use super::screen::Stop;
    let t = theme();
    let b = t.own.as_ref().unwrap();
    let (mut c, mut f, mut cache) = (Canvas::new(1920, 1080), Fonts::new(), Cache::default());
    let menu = draw(&mut c, &mut cache, &t, 1, None);
    let picked = menu.cells[1].unwrap();
    let items = items();
    let sub =
        screens::frame(&mut c, &mut f, &mut cache, &t, "Ubuntu 24.04", &items[..4], 2, None, &[], None, bind::BACK);
    keep(&c, ".r2c-submenu");
    // Under the item that opened it, from its left edge.
    let first = sub.cells[0].unwrap();
    assert_eq!(sub.cells.iter().flatten().count(), 4);
    assert!(first.y >= picked.y + picked.h && first.x >= picked.x && first.x < picked.x + 40.0);

    // Tab from the picked item to the bar's first button, Help; Right to Restart and Power off, and round to the
    // menu; Tab from the bar back to the menu.
    let drawn = menu.drawn.as_ref().unwrap();
    let Some(Stop::Node(help)) = drawn.step(None, 1, true, true) else { panic!("no button") };
    assert_eq!(drawn.action(b, &help), Some(Action::Help));
    let Some(Stop::Node(restart)) = drawn.step(Some(&help), 1, true, false) else { panic!("no second button") };
    assert_eq!(drawn.action(b, &restart), Some(Action::Restart));
    let Some(Stop::Node(off)) = drawn.step(Some(&restart), 1, true, false) else { panic!("no third button") };
    assert_eq!(drawn.action(b, &off), Some(Action::Off));
    assert!(matches!(drawn.step(Some(&off), 1, true, false), Some(Stop::Item(_))));
    assert!(matches!(drawn.step(Some(&restart), 1, true, true), Some(Stop::Item(_))));
    assert!(matches!(drawn.step(Some(&help), 1, false, true), Some(Stop::Item(_))));
    cache.focus = Some(restart);
    let focused = draw(&mut c, &mut cache, &t, 1, None);
    keep(&c, ".r2c-focus");
    // The focus on a button: the picked item no longer looks picked.
    let was = cells_px(&c, focused.cells[1].unwrap());
    cache.focus = None;
    draw(&mut c, &mut cache, &t, 1, None);
    assert!(cells_px(&c, focused.cells[1].unwrap()) != was);
}

/// A theme without dialogs, or whose dialog cannot hold psboot's text, leaves psboot's own screens.
#[test]
fn a_theme_without_dialogs_keeps_psboots_screens() {
    use super::screen::{Loaded, Shown, dialog};
    let dir = super::node::tests::scratch("nodialog");
    let menu = "screen { panel { id = __menu__ } } template_menuitem { panel { width = 10 height = 10 } }";
    super::node::tests::put(&dir, "a/theme", menu);
    super::node::tests::put(
        &dir,
        "b/theme",
        &format!(
            "{menu} dialog_message {{ panel {{ direction = left_to_right text {{ }} panel {{ command = true }} }} }}"
        ),
    );
    super::node::tests::put(&dir, "c/theme", &format!("{menu} dialog_line {{ panel {{ text {{ }} }} }}"));
    let (mut c, mut f, mut cache) = (Canvas::new(640, 480), Fonts::new(), Cache::default());
    let t = Theme::default();
    let mut try_one = |name: &str, label: &str, typed: Shown| {
        let b = Loaded::get(&dir, name).unwrap();
        dialog(&mut c, &mut f, &mut cache, &t, &b, "psboot", label, "", typed, None, &[]).is_some()
    };
    assert!(!try_one("a", "One\ntwo", Shown::Message { answer: true }));
    // Rows across: two rows cannot go there; one can.
    assert!(!try_one("b", "One\ntwo", Shown::Message { answer: true }));
    assert!(try_one("b", "One", Shown::Message { answer: true }));
    // No edit widget for the line.
    assert!(!try_one("c", "One", Shown::Line { text: "x", at: 1, secret: false }));
}

/// A typed line's or an entry's dialog with its edit widget and no place for text, as the stock themes have it, is
/// used: psboot's label goes just above its box.
#[test]
fn a_dialog_with_only_its_edit_is_used_with_psboots_label_above_it() {
    use super::screen::{Loaded, Shown, dialog};
    let dir = super::node::tests::scratch("editonly");
    let theme = "screen { panel { id = __menu__ } } template_menuitem { panel { width = 10 height = 10 } }
        dialog_line { panel { parameters = \"text=edit.text\" attach_hcenter = 0 attach_vcenter = 0
            background = \",,#203040,#0\" edit { columns = 30 } } }
        dialog_edit { panel { attach_hcenter = 0 attach_top = 0 background = \",,#203040,#0\" edit { lines = 4 } } }";
    super::node::tests::put(&dir, "t/theme", theme);
    let b = Loaded::get(&dir, "t").unwrap();
    let mut t = Theme::default();
    t.text = 0xffffff;
    let (mut f, mut cache) = (Fonts::new(), Cache::default());
    let mut drawn = |label: &str, typed: Shown| {
        let mut c = Canvas::new(640, 480);
        dialog(&mut c, &mut f, &mut cache, &t, &b, "", label, "", typed, None, &[]).map(|_| c)
    };
    let lit = |c: &Canvas, y0: usize, y1: usize| (y0..y1).any(|y| c.px[y * c.w..(y + 1) * c.w].contains(&0xffffff));
    let line = Shown::Line { text: "", at: 0, secret: false };
    let blank = drawn("", line).expect("the theme's dialog");
    let c = drawn("Wi-Fi name", Shown::Line { text: "", at: 0, secret: false }).expect("the theme's dialog");
    // The box is 16 px high in the middle; the label's white is above it and nowhere below it.
    assert!(!lit(&blank, 0, 480));
    assert!(lit(&c, 180, 232));
    assert!(!lit(&c, 232, 480));
    // A box at the top leaves no room above: the label goes under it.
    let lines = ["linux /vmlinuz".to_string()];
    let c = drawn("Fedora", Shown::Lines { lines: &lines, at: (0, 0) }).expect("the theme's dialog");
    assert!(lit(&c, 64, 140));
}

/// The QEMU test with `classic` (psboot-test's `click_next`) looks for the pixels of exactly classic's selection
/// colour, `#2f6fed`, and clicks beside their box at its middle height, to the side with more room: that has to
/// be another entry. The box is the picked entry's tile and start button: the cell's width, from its top down to
/// under the button.
#[test]
fn classics_picked_tile_is_where_the_qemu_test_looks_for_it() {
    let t = shipped(Some("classic"));
    assert_eq!(t.selection, 0x2f6fed);
    let mut f = Fonts::new();
    let notes = ["Network: eth0: 10.0.2.15".to_string()];
    for (w, h) in [(640, 480), (1024, 768), (1280, 800), (1920, 1080)] {
        for sel in [0, 1, 4] {
            let mut c = Canvas::new(w, h);
            let l = screens::frame(
                &mut c,
                &mut f,
                &mut Cache::default(),
                &t,
                "psboot",
                &items(),
                sel,
                Some(0.8),
                &notes,
                None,
                bind::COMMANDS,
            );
            let at: Vec<(usize, usize)> =
                (0..c.px.len()).filter(|&i| c.px[i] == 0x2f6fed).map(|i| (i % w, i / w)).collect();
            let (x0, x1) = (at.iter().map(|p| p.0).min().unwrap(), at.iter().map(|p| p.0).max().unwrap());
            let (y0, y1) = (at.iter().map(|p| p.1).min().unwrap(), at.iter().map(|p| p.1).max().unwrap());
            let cell = l.cells[sel].unwrap();
            // Every such pixel is the picked entry's: its tile and its start button.
            assert!(at.iter().all(|&(x, y)| cell.contains(x as f32 + 0.5, y as f32 + 0.5)), "{w}x{h} {sel}");
            let near = |p: usize, q: f32| (p as f32 - q).abs() <= 3.0;
            let bottom = cell.y + cell.h * 2.16 / 2.26;
            assert!(near(x0, cell.x) && near(x1, cell.x + cell.w - 1.0), "{w}x{h} {sel}: {x0} {x1} {cell:?}");
            assert!(near(y0, cell.y) && near(y1, bottom), "{w}x{h} {sel}: {y0} {y1} {cell:?}");
            let step = (x1 - x0) / 2 + 10;
            let x = if (x0 + x1) / 2 < w / 2 { x1 + step } else { x0 - step };
            let hit = l.hit(x as f32, ((y0 + y1) / 2) as f32);
            assert!(hit.is_some_and(|i| i != sel && !items()[i].tool), "{w}x{h} {sel}: {hit:?}");
        }
    }
}

/// Entries as systems name themselves: names, os-release ids and ANSI colours, the network boot warned of. `n` is
/// 2, 6 or 14; three corner tools follow, Wi-Fi not connected.
fn named_items(n: usize) -> Vec<Item> {
    let entry = |title: &str, id: &str, color: Option<u32>, root: &str| Item {
        title: title.into(),
        root: root.into(),
        look: Look { name: title.into(), ids: vec![id.into()], color, ..Default::default() },
        edit: true,
        ..Default::default()
    };
    let all = [
        entry("Fedora Linux 43", "fedora", Some(0x3c6eb4), "Samsung 990 PRO"),
        entry("Ubuntu 24.04.3 LTS", "ubuntu", Some(0xe95420), "Samsung 990 PRO"),
        entry("Debian GNU/Linux 13", "debian", Some(0xc70036), "WD Blue SN580"),
        entry("Windows 11", "windows", None, "WD Blue SN580"),
        entry("Arch Linux", "arch", Some(0x1793d1), "USB drive"),
        entry("openSUSE Tumbleweed", "opensuse-tumbleweed", Some(0x73ba25), "Samsung 990 PRO"),
        entry("NixOS 25.11", "nixos", Some(0x7ebae4), "Crucial P3"),
        entry("Linux Mint 22.2", "linuxmint", Some(0x6fb53b), "Crucial P3"),
        entry("Pop!_OS 24.04", "pop", Some(0x48b9c7), "Crucial P3"),
        entry("Fedora Silverblue 43", "fedora", Some(0x3c6eb4), "Samsung 990 PRO"),
        entry("elementary OS 8", "elementary", Some(0x64baff), "USB drive"),
        entry("Alpine Linux 3.22", "alpine", Some(0x0d597f), "USB drive"),
        entry("macOS Sequoia", "macos", None, "Macintosh HD"),
    ];
    let net = Item {
        warn: true,
        look: Look::system("network", "Network", crate::accent::NETWORK),
        ..entry("Network boot", "network", None, "tftp 192.168.7.1")
    };
    let mut v: Vec<Item> = match n {
        2 => vec![all[0].clone(), all[3].clone()],
        6 => all[..5].iter().cloned().chain([net]).collect(),
        _ => all.iter().cloned().chain([net]).collect(),
    };
    for (t, id, state) in [("Wi-Fi", "wifi", "Not connected"), ("Bluetooth", "bluetooth", "On"), ("Power", "power", "")]
    {
        v.push(Item {
            title: t.into(),
            root: state.into(),
            off: id == "wifi",
            look: Look::system(id, t, crate::accent::DEVICE),
            tool: true,
            ..Default::default()
        });
    }
    v
}

/// An Advanced submenu of five items.
fn advanced() -> Vec<Item> {
    let fedora = |title: &str| Item {
        title: title.into(),
        root: "Samsung 990 PRO".into(),
        look: Look {
            name: "Fedora Linux 43".into(),
            ids: vec!["fedora".into()],
            color: Some(0x3c6eb4),
            ..Default::default()
        },
        edit: true,
        ..Default::default()
    };
    let system = |title: &str, id: &str| Item {
        title: title.into(),
        look: Look::system(id, title, crate::accent::DEVICE),
        ..Default::default()
    };
    vec![
        fedora("Fedora Linux 43 (6.17.7)"),
        fedora("Fedora Linux 43 (6.17.4)"),
        system("Boot from a file", "folder"),
        system("Firmware settings", "advanced"),
        system("Restart", "refresh"),
    ]
}

/// `-list { }` in a theme.ui: its other menus are drawn as its boot menu.
#[test]
fn a_theme_without_a_list_draws_every_menu_as_the_boot_menu() {
    let dir = std::env::temp_dir().join(format!("psboot-no-list-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("plain")).unwrap();
    std::fs::write(dir.join("plain/theme.ui"), "-list { }\n").unwrap();
    let (plain, own) = (Theme::from_dir("", &dir.join("plain")), shipped(None));
    let draw = |t: &Theme, keys| {
        let (mut c, mut f, mut cache) = (Canvas::new(1280, 720), Fonts::new(), Cache::default());
        screens::frame(&mut c, &mut f, &mut cache, t, "Advanced", &advanced(), 0, None, &[], None, keys);
        c.px
    };
    // The boot menu's hints say other keys.
    let above = |px: Vec<u32>| px[..1280 * 600].to_vec();
    assert!(above(draw(&plain, bind::BACK | bind::LIST)) == above(draw(&own, bind::BACK)));
    assert!(above(draw(&own, bind::BACK | bind::LIST)) != above(draw(&own, bind::BACK)));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What a scan found: one in use, one with no passphrase, one with a name longer than its row.
fn networks() -> Vec<Item> {
    let one =
        |title: &str, marks: &[&'static str]| Item { title: title.into(), marks: marks.to_vec(), ..Default::default() };
    let long = "A name as long as a network can have ".repeat(4);
    vec![
        Item { on: true, value: "Connected".into(), ..one("Home 5G", &["locked", "signal-3"]) },
        one("Home", &["locked", "signal-3"]),
        one("Cafe", &["signal-2"]),
        one(&long, &["locked", "signal-1"]),
        Item { root: "One that does not show its name".into(), ..one("Other network", &[]) },
    ]
}

/// A directory with more than a screen holds, in two sections.
fn files() -> Vec<Item> {
    let file = |n: usize| Item {
        title: format!("vmlinuz-6.17.{n}"),
        value: format!("{} MB", n + 9),
        section: if n < 3 { "Kernels" } else { "More" }.into(),
        off: n % 4 == 3,
        warn: n == 9,
        look: Look::system("file", "vmlinuz", crate::accent::DEVICE),
        ..Default::default()
    };
    (0..20).map(file).collect()
}

/// The boot menu of the default theme, `light` and `classic` in every scene the owner looks at, kept as
/// `.n10-<theme>-<scene>-<w>x<h>`: every entry and tool on the screen, the tools at the top, the picked entry
/// shown; a passphrase and a question drawn by psboot over it. Each picture of the menu is pinned by its sum in
/// [`SHIPPED`] (without the `svg` feature [`SHIPPED_PLAIN`]): a change of the look fails here, and its message
/// gives the sums to pin once the new pictures are approved.
#[test]
fn the_shipped_themes_in_every_scene() {
    use crate::menu::{Bar, BarAt};
    let themes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../themes");
    let (_, w) = super::native::load(&themes, Some(Path::new("classic/theme.ui")), &[]);
    assert!(w.is_empty(), "classic: {w:?}");
    let pad = crate::pad::parse(
        "id *\nsouth cross\neast circle\nnorth triangle\nwest square\nselect Create\nstart Options\n",
    );
    let notes = ["Network: eth0 192.168.7.20".to_string()];
    let three: Vec<String> = ["Bluetooth: connected to Wireless Controller", "Network: eth0 192.168.7.20", "Typed: 3"]
        .map(String::from)
        .into();
    let bar = BarAt {
        bar: Bar { step: "Copying the system".into(), part: Some(0.4), detail: "1.2 of 2.9 GB".into() },
        at: 0.4,
    };
    let moving = BarAt { bar: Bar { step: "Reading the image".into(), part: None, detail: String::new() }, at: 1.3 };
    let gone = "Fedora Linux 43 on it and everything else it holds are gone, and nothing brings them back. ".repeat(3);
    let question: Vec<Item> = [("Back", ""), ("Delete it", gone.trim_end())]
        .map(|(title, root)| Item {
            title: title.into(),
            root: root.into(),
            look: Look::system("disk", title, crate::accent::DEVICE),
            ..Default::default()
        })
        .into();
    let all = [(1920, 1080), (1280, 720), (3840, 2160), (3024, 1964)];
    let two = [(1920, 1080), (1280, 720)];
    let one = [(1920, 1080)];
    let mut f = Fonts::new();
    let mut sums = String::new();
    type Scene<'a> = (&'a str, Vec<Item>, &'a str, usize, Option<f32>, &'a [String], Option<&'a BarAt>, u8, bool);
    // Name, items, title, picked, countdown, notes, bar, keys, pad.
    let mut versions = named_items(6);
    (versions[0].more, versions[1].more, versions[4].more) = (true, true, true);
    let scenes: Vec<(Scene, &[(usize, usize)])> = vec![
        (("versions", versions, "", 1, Some(0.4), &notes, None, bind::COMMANDS, false), &two),
        (("main", named_items(6), "", 1, Some(0.4), &notes, None, bind::COMMANDS, false), &all),
        (("two", named_items(2), "", 0, Some(0.7), &notes, None, bind::COMMANDS, false), &all),
        (("many", named_items(14), "", 9, Some(0.4), &notes, None, bind::COMMANDS, false), &all),
        (("warned", named_items(6), "", 5, Some(0.9), &[], None, bind::COMMANDS, false), &two),
        (("notes", named_items(6), "", 0, None, &three, None, bind::COMMANDS, false), &two),
        (("pad", named_items(6), "", 2, Some(0.4), &notes, None, bind::COMMANDS, true), &two),
        (("submenu", advanced(), "Advanced", 0, None, &[], None, bind::BACK | bind::LIST, true), &all),
        (("bar", named_items(6), "Installing Fedora Linux 43", 1, None, &notes, Some(&bar), bind::LIST, false), &all),
        (
            ("moving", named_items(6), "Installing Fedora Linux 43", 1, None, &[], Some(&moving), bind::LIST, false),
            &one,
        ),
        (("hover", named_items(6), "", 1, None, &notes, None, bind::COMMANDS, false), &two),
        (
            (
                "question",
                question,
                "Delete partition 5 of nvme0n1 for good?",
                1,
                None,
                &[],
                None,
                bind::BACK | bind::LIST,
                false,
            ),
            &two,
        ),
        (("networks", networks(), "Wi-Fi", 1, None, &[], None, bind::BACK | bind::LIST, false), &all),
        (("counted", advanced(), "Network", 0, Some(0.7), &notes, None, bind::BACK | bind::LIST, false), &one),
        (("long", files(), "ESP", 12, None, &[], None, bind::BACK | bind::LIST, false), &two),
    ];
    for theme in [None, Some("light"), Some("classic")] {
        let t = shipped(theme);
        let name = theme.unwrap_or("default");
        for ((scene, items, title, sel, left, notes, bar, keys, pad_on), sizes) in &scenes {
            for &(w, h) in sizes.iter() {
                let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
                cache.seconds = left.map(|_| 4);
                cache.pad = if *pad_on { pad.clone() } else { None };
                let s = h as f32 / 1080.0;
                let mut frame = |c: &mut Canvas, cache: &mut Cache| {
                    screens::frame(c, &mut f, cache, &t, title, items, *sel, *left, notes, *bar, *keys)
                };
                if *scene == "hover" {
                    let l = frame(&mut c, &mut cache);
                    let r = l.cells[3].unwrap();
                    cache.pointer = Some((r.x + r.w / 2.0, r.y + r.h / 2.0));
                }
                let l = frame(&mut c, &mut cache);
                keep(&c, &format!(".n10-{name}-{scene}-{w}x{h}"));
                sums.push_str(&format!("{name} {scene} {w}x{h} {:016x}\n", sum(&c)));
                assert!(l.cells[*sel].is_some_and(|r| inside(&r, &c)), "{name} {scene} {w}x{h}");
                assert!(l.cells.iter().flatten().all(|r| inside(r, &c)), "{name} {scene} {w}x{h}");
                if items.last().is_some_and(|i| i.tool) {
                    let tools = &l.cells[l.cells.len() - 3..];
                    assert!(tools.iter().all(|r| r.is_some_and(|r| r.y < 120.0 * s)), "{name} {scene} {w}x{h}");
                }
                if *scene == "hover" {
                    assert!(l.hovered.is_some());
                }
                if *scene == "main" && (w, h) == (1920, 1080) {
                    let why = "Nothing checks what comes from tftp://192.168.7.1:\nanyone on this network can have put it \
                               there.";
                    let mut d = Canvas::new(w, h);
                    d.px.copy_from_slice(&c.px);
                    let hints = bind::CONFIRM.hints(0);
                    crate::out::screens::prompt(
                        &mut d,
                        &mut f,
                        &mut cache,
                        &t,
                        "psboot",
                        "Boot Network boot?",
                        None,
                        why,
                        None,
                        &hints,
                    );
                    keep(&d, &format!(".n10-{name}-confirm-{w}x{h}"));
                    let (osk, keys) = (crate::osk::Osk::default(), bind::LINE.screen.hints(0));
                    cache.caps = true;
                    let label = "Unlock Samsung 990 PRO";
                    let typed = Some(("••••••••", 8));
                    let note = "Fedora Linux 43 is encrypted.";
                    crate::out::screens::prompt(
                        &mut c,
                        &mut f,
                        &mut cache,
                        &t,
                        "psboot",
                        label,
                        typed,
                        note,
                        Some(&osk),
                        &keys,
                    );
                    keep(&c, &format!(".n10-{name}-passphrase-{w}x{h}"));
                }
            }
        }
    }
    let pinned = if cfg!(feature = "svg") { SHIPPED } else { SHIPPED_PLAIN };
    let changed: Vec<&str> = sums.lines().filter(|l| !pinned.lines().any(|p| p == *l)).collect();
    assert!(
        changed.is_empty() && sums.lines().count() == pinned.lines().count(),
        "the boot menu's pictures changed: {changed:?}\nAfter looking at them, pin them as they are now:\n{sums}"
    );
}

/// Each released theme.toml key changes the boot menu that the built-in tree draws with it, and an empty theme.toml
/// draws the default theme.
#[test]
fn every_theme_toml_key_changes_the_built_in_look() {
    let root = super::node::tests::scratch("keys");
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts");
    let png = |rgb: [u8; 3]| {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, 16, 16);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(&rgb.repeat(256)).unwrap();
        out
    };
    let notes = ["Network: eth0 192.168.7.20".to_string()];
    let items = named_items(6);
    let draw = |t: &Theme| {
        let mut c = Canvas::new(960, 540);
        let mut f = Fonts::with(t.fonts.as_ref());
        screens::frame(
            &mut c,
            &mut f,
            &mut Cache::default(),
            t,
            "psboot",
            &items,
            1,
            Some(0.4),
            &notes,
            None,
            bind::COMMANDS,
        );
        c
    };
    let theme = |n: usize, toml: &str, files: &[(&str, Vec<u8>)]| {
        let dir = root.join(format!("t{n}"));
        std::fs::create_dir_all(dir.join("icons")).unwrap();
        for (f, b) in files {
            std::fs::write(dir.join(f), b).unwrap();
        }
        let t = Theme::from_dir(toml, &dir);
        assert!(t.builtin.is_some() && t.own.is_none(), "{toml}");
        t
    };
    let base = draw(&theme(0, "", &[]));
    assert!(base.px == draw(&shipped(None)).px, "an empty theme.toml");
    let otf = |name: &str| std::fs::read(fonts.join(name)).unwrap();
    type Files<'a> = Vec<(&'a str, Vec<u8>)>;
    let cases: Vec<(&str, Files)> = vec![
        ("[background]\ncolor = \"#203040\"", vec![]),
        ("[background]\ntop = \"#405060\"", vec![]),
        ("[background]\nbottom = \"#402010\"", vec![]),
        ("[background]\nvignette = 0.9", vec![]),
        ("[background]\nimage = \"bg.png\"", vec![("bg.png", png([0xa0, 0x30, 0x30]))]),
        ("[colors]\ntext = \"#ff8000\"", vec![]),
        ("[colors]\ndim = \"#00ff00\"", vec![]),
        ("[colors]\nselection = \"#ff0000\"", vec![]),
        ("[colors]\nselection_alpha = 0.6", vec![]),
        ("[layout]\nselection = \"ring\"", vec![]),
        ("[layout]\nselection = \"underline\"", vec![]),
        ("[layout]\nicon = 100", vec![]),
        ("[layout]\ntitle = true", vec![]),
        ("[fonts]\nregular = \"r.otf\"", vec![("r.otf", otf("Inter-SemiBold.otf"))]),
        (
            "[fonts]\nregular = \"r.otf\"\nbold = \"b.otf\"",
            vec![("r.otf", otf("Inter-Regular.otf")), ("b.otf", otf("Inter-Regular.otf"))],
        ),
        ("", vec![("icons/ubuntu.png", png([0x30, 0xa0, 0x30]))]),
        ("[vars]\naccent = \"#ff00ff\"", vec![]),
    ];
    for (n, (toml, files)) in cases.iter().enumerate() {
        let c = draw(&theme(n + 1, toml, files));
        keep(&c, &format!(".n10-key-{n}"));
        let changed = (0..c.px.len()).filter(|&i| c.px[i] != base.px[i]).count();
        assert!(changed > 50, "{toml} {:?}: {changed} pixels changed", files.iter().map(|f| f.0).collect::<Vec<_>>());
    }
    // A picture that does not read leaves the tree's background.
    let bad = theme(99, "[background]\nimage = \"bad.png\"", &[("bad.png", b"not a picture".to_vec())]);
    assert!(draw(&bad).px == base.px);
    let _ = std::fs::remove_dir_all(root);
}

/// FNV-1a of a picture's pixels.
fn sum(c: &Canvas) -> u64 {
    c.px.iter()
        .flat_map(|p| p.to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// The sums of [`the_shipped_themes_in_every_scene`]'s pictures of the boot menu: theme, scene, size, sum.
const SHIPPED: &str = "\
default versions 1920x1080 3f6fb13b90dfc83f
default versions 1280x720 4743e3eb75aa275b
default main 1920x1080 70c914412d594243
default main 1280x720 ed160a8d8c5cfc4d
default main 3840x2160 33bdbee2a7dae4f5
default main 3024x1964 ee1faa4364660243
default two 1920x1080 1471e7802e0f4471
default two 1280x720 7dbac13c28cbb43f
default two 3840x2160 7f4d878b6026aa08
default two 3024x1964 75bc7444e3aee0a6
default many 1920x1080 8eb7fe8df47348e6
default many 1280x720 6baf562c89b899c2
default many 3840x2160 fe11a3fdaa95ac12
default many 3024x1964 cd0ccde2e29b47fa
default warned 1920x1080 492f83243064057b
default warned 1280x720 dfdd766c6d20bb7d
default notes 1920x1080 3959e1995a47660c
default notes 1280x720 f5674d7515ace431
default pad 1920x1080 2c8aa7b26007cc07
default pad 1280x720 229bc2740abba97d
default submenu 1920x1080 6db367ffb4c80ca9
default submenu 1280x720 0d912184789ad441
default submenu 3840x2160 d22b82a900acc50d
default submenu 3024x1964 c73f14de9e7b4d5a
default bar 1920x1080 0db321a4057ae467
default bar 1280x720 08a022129f485669
default bar 3840x2160 eb306be6e4b3ab93
default bar 3024x1964 f371badb71a7bd39
default moving 1920x1080 590413eb52b9e758
default hover 1920x1080 79ee62b1ab791909
default hover 1280x720 b30d70726644dd9e
default question 1920x1080 272d64f1d2a963eb
default question 1280x720 260544cd651bd92d
default networks 1920x1080 b2ca1815080bfdb8
default networks 1280x720 f9dfef3862ef1168
default networks 3840x2160 b516930b15213a88
default networks 3024x1964 4b06ac7f073a175e
default counted 1920x1080 6394865a3c707f36
default long 1920x1080 592af6603ee87674
default long 1280x720 cf6f40343ba63586
light versions 1920x1080 f8b830ac7049f63c
light versions 1280x720 9f4e1227a0c76157
light main 1920x1080 7935fbf5f172c9c1
light main 1280x720 faf87a3d164cefae
light main 3840x2160 6e092cacf2d5f8bc
light main 3024x1964 589ee409ddc2ce4f
light two 1920x1080 1c268261a08bccbe
light two 1280x720 a4230520450661f7
light two 3840x2160 032d5a0af0d2a517
light two 3024x1964 f39dfaab6d6b3b31
light many 1920x1080 957d40061292b0ba
light many 1280x720 3865e9ad885d96cd
light many 3840x2160 49f0a54cedccb457
light many 3024x1964 956ab4ded63f73a0
light warned 1920x1080 414dbffcba9c3935
light warned 1280x720 ab11320cef2c3fcf
light notes 1920x1080 eb8e487ac1601f53
light notes 1280x720 1a4b608fdbc2bf59
light pad 1920x1080 306893abb5872d11
light pad 1280x720 4655ea2159b59ae4
light submenu 1920x1080 ab1de35753bdb235
light submenu 1280x720 df65ee23732549a1
light submenu 3840x2160 e6c53d7b205d3bec
light submenu 3024x1964 cb4b337ef38e8acc
light bar 1920x1080 7bbe4cc29fe2adfa
light bar 1280x720 df6ac529a6a6bf1b
light bar 3840x2160 d2b5a974d668aaa2
light bar 3024x1964 beb1e7acd3526b39
light moving 1920x1080 2083143b701164ec
light hover 1920x1080 b4e61896d1fc9dbe
light hover 1280x720 c5c6fb98721cd916
light question 1920x1080 e44e4f9aa41fa295
light question 1280x720 b3654c89b778aed6
light networks 1920x1080 05b68323d5bf94b0
light networks 1280x720 32a7ec2fa30e892b
light networks 3840x2160 fc059b000950f6cd
light networks 3024x1964 3e633d7d2b21cb34
light counted 1920x1080 fa7952409c75fad0
light long 1920x1080 438c48075d481db5
light long 1280x720 9f7de0b2e4e0852d
classic versions 1920x1080 d198a27f70b1adab
classic versions 1280x720 2c3d7a1e75bcd887
classic main 1920x1080 4ddf2adda4ba93f7
classic main 1280x720 8f07e8ee7724d547
classic main 3840x2160 2a0ebc202280e8f8
classic main 3024x1964 6252109b2c129f47
classic two 1920x1080 dcbbd31d545c4662
classic two 1280x720 bc039d6de31adb4f
classic two 3840x2160 bec59272e87b79b3
classic two 3024x1964 0a4e85029f1ad881
classic many 1920x1080 4767aa56f8fc3492
classic many 1280x720 d52e88605ebda566
classic many 3840x2160 bb8f426695f00227
classic many 3024x1964 e4b184a65f6939c8
classic warned 1920x1080 a03eee69af28aeff
classic warned 1280x720 ce3b9e3e5b3bc9d4
classic notes 1920x1080 108b684b827d54d4
classic notes 1280x720 e2736b5e704c6e44
classic pad 1920x1080 5ee06ae295aa616c
classic pad 1280x720 8149f915596602c6
classic submenu 1920x1080 5c9c8d5f7a740c97
classic submenu 1280x720 18337df3998f8353
classic submenu 3840x2160 190c1cd8e6d28ed7
classic submenu 3024x1964 3474cf9d1cfacab3
classic bar 1920x1080 414a0cbb5973e9c5
classic bar 1280x720 e675cfd5bd3951fe
classic bar 3840x2160 71780fbfe28f7a22
classic bar 3024x1964 d6b28cb81d2f7b7a
classic moving 1920x1080 76c5c263840ce6eb
classic hover 1920x1080 1841673a5dc28539
classic hover 1280x720 7eb28fc112b345e6
classic question 1920x1080 a9d8e5e7a1ba6aef
classic question 1280x720 0c5d9f7efd5433ee
classic networks 1920x1080 2d6007d58c5e4e45
classic networks 1280x720 820bf7ed1a4b4a34
classic networks 3840x2160 3ba566bef1e0acef
classic networks 3024x1964 32fbffc81e264899
classic counted 1920x1080 3b115633c8041f49
classic long 1920x1080 c5b2754801af8359
classic long 1280x720 7097fa241d025c7f
";

/// The same without the `svg` feature, where icons that are SVG are not drawn.
const SHIPPED_PLAIN: &str = "\
default versions 1920x1080 f8a65a05fa157348
default versions 1280x720 8e299438894c03e7
default main 1920x1080 6f636b78c326fed8
default main 1280x720 8149230fe1281319
default main 3840x2160 0d05784bcbd3a65d
default main 3024x1964 b021aacadfaead25
default two 1920x1080 811e39884c7ee3ab
default two 1280x720 efe6dde58bc56767
default two 3840x2160 9eb3d45d1c2a75a1
default two 3024x1964 52ddae124e880d3e
default many 1920x1080 500dac2bbc1de6fd
default many 1280x720 500f42234b729ed1
default many 3840x2160 a745df8cff2e96b7
default many 3024x1964 c158efa099ee82ed
default warned 1920x1080 8825601a6a1c1dff
default warned 1280x720 714fb0757ffa15ce
default notes 1920x1080 1471618d5cea0c9b
default notes 1280x720 0ff0938f947be8cd
default pad 1920x1080 846150833bf69ff7
default pad 1280x720 063c1794f263c3ae
default submenu 1920x1080 e243157609d48e6f
default submenu 1280x720 46b4fa05ef7185b0
default submenu 3840x2160 f355626a2dcc3fb6
default submenu 3024x1964 ca0da7bb79b247e4
default bar 1920x1080 c5f742f6f72439e0
default bar 1280x720 56d7c87c5ddad751
default bar 3840x2160 129ab243d82cdae5
default bar 3024x1964 8ff8aad13086fcca
default moving 1920x1080 49ebfc8f69c86339
default hover 1920x1080 776e0d193ce8c570
default hover 1280x720 cc26cbcd4d9b639e
default question 1920x1080 bdf79c795cecfc67
default question 1280x720 a1cf410056867e6b
default networks 1920x1080 a70dc017fe529451
default networks 1280x720 968dc5867f3e8985
default networks 3840x2160 67f917d70c684ade
default networks 3024x1964 53ae07e9b3658c4b
default counted 1920x1080 db6b8c58701fc5cf
default long 1920x1080 4d834e35bcf7c0f2
default long 1280x720 c8c2dfcd04ed3a82
light versions 1920x1080 1574223e47fbc76f
light versions 1280x720 ffdeb2627947b801
light main 1920x1080 5607e56e312ff44e
light main 1280x720 45d6c961c11f3954
light main 3840x2160 c025e098b20e5ecf
light main 3024x1964 7d7f641590ddcffa
light two 1920x1080 b5c56eed803c2f77
light two 1280x720 ae24f5ea0675903a
light two 3840x2160 9956fb05ef15a87d
light two 3024x1964 1d64a9d37577efb5
light many 1920x1080 042af3fbf3e24cb4
light many 1280x720 c2cbd527631d0f02
light many 3840x2160 9c0a87ff5069e4bb
light many 3024x1964 35fe62f4bc9b3c24
light warned 1920x1080 60e107d949295e8d
light warned 1280x720 7c60428deb5356e0
light notes 1920x1080 c8622a815b1974b9
light notes 1280x720 c7b339d71894af34
light pad 1920x1080 d0047eb3e047441d
light pad 1280x720 13f45d1b4d0aa0c6
light submenu 1920x1080 25cda2d15ff9b94d
light submenu 1280x720 47ea867883406ecb
light submenu 3840x2160 aca4eb52aa50e747
light submenu 3024x1964 81879d37195b5ec4
light bar 1920x1080 910b45ea4c6bf8a1
light bar 1280x720 57d7b2a390d8c195
light bar 3840x2160 8525a1206dd827b8
light bar 3024x1964 94d39c3b4296c0f0
light moving 1920x1080 cc767426b15d3e98
light hover 1920x1080 82d11a12788793c0
light hover 1280x720 b57b69149d000f9c
light question 1920x1080 43e05fcf02d6b668
light question 1280x720 493382f6afd9f532
light networks 1920x1080 46eaa94c639696f2
light networks 1280x720 fabfccf3fa6e7caa
light networks 3840x2160 b2363479811de6f0
light networks 3024x1964 c61e33f2408a2eca
light counted 1920x1080 54ae25b07839bfb5
light long 1920x1080 b18e170b071e7e03
light long 1280x720 2364a1101e074056
classic versions 1920x1080 e2adf7ea18ca5838
classic versions 1280x720 f83dac9baac04f8a
classic main 1920x1080 e0e0591362443fe8
classic main 1280x720 9d19f13791b2f21e
classic main 3840x2160 859dde4ed9ce6516
classic main 3024x1964 28ca04ab8f82d84e
classic two 1920x1080 0ac89e927fa3986c
classic two 1280x720 1cf417b69cc710b8
classic two 3840x2160 059206fc1b1fa803
classic two 3024x1964 d03371c47e7b8828
classic many 1920x1080 d4276018e0b8a401
classic many 1280x720 32f60a8d45bb2761
classic many 3840x2160 61fae48c3bce0c08
classic many 3024x1964 3dc7232344b5d52d
classic warned 1920x1080 46b1175a4933773c
classic warned 1280x720 db425025c2e48662
classic notes 1920x1080 6c1ddb9944134a17
classic notes 1280x720 f080cb06463e0ccb
classic pad 1920x1080 0840db85e1d1ca36
classic pad 1280x720 5589de5b7941f567
classic submenu 1920x1080 f5322d75b0be6608
classic submenu 1280x720 7529f282b990f46e
classic submenu 3840x2160 f1fde01bd347d6cf
classic submenu 3024x1964 d6b270aef8d11788
classic bar 1920x1080 3f104e3ee1376c22
classic bar 1280x720 ce6d1b15d06d3eea
classic bar 3840x2160 4a912ed6003ed64d
classic bar 3024x1964 5319bb6252b777a1
classic moving 1920x1080 2e06361aad11f050
classic hover 1920x1080 2ae7a9aa9fd1c7ca
classic hover 1280x720 d4fe44f2e7c215bf
classic question 1920x1080 ababec8ea03b90aa
classic question 1280x720 0649b1b4f0cdc8a3
classic networks 1920x1080 5aedb9f4c6de7580
classic networks 1280x720 6c144b370eb979d4
classic networks 3840x2160 6b626b375daf7f97
classic networks 3024x1964 56527f84352ada31
classic counted 1920x1080 c53e6ead474f9bae
classic long 1920x1080 f7026d47dfbc6ead
classic long 1280x720 61f5d16220a2d847
";

/// The arrow of an entry with versions points down and, once it is picked, turns until it points right, and the one
/// picked before turns back: in steps drawn alone, which end as the picture drawn at once.
#[test]
fn the_arrow_turns_right_in_the_picked_entry() {
    for theme in [None, Some("light"), Some("classic")] {
        let t = shipped(theme);
        let mut f = Fonts::new();
        let mut items = named_items(6);
        (items[0].more, items[1].more) = (true, true);
        let mut frame = |c: &mut Canvas, cache: &mut Cache, sel: usize| {
            screens::frame(c, &mut f, cache, &t, "", &items, sel, None, &[], None, bind::COMMANDS)
        };
        let (mut once, mut c, mut cache) = (Canvas::new(1280, 720), Canvas::new(1280, 720), Cache::default());
        frame(&mut once, &mut Cache::default(), 1);
        frame(&mut c, &mut cache, 0);
        assert_eq!(cache.turns[..3], [1.0, 0.0, 0.0]);
        let l = frame(&mut c, &mut cache, 1);
        assert_eq!(l.arrows.iter().map(|a| a.item).collect::<Vec<_>>(), [0, 1]);
        assert!(c.px != once.px);
        let mut f = Fonts::new();
        let mut turn = |c: &mut Canvas, a| super::screen::arrow_tick(c, &mut f, &mut cache, &t, a, 0.05);
        for a in &l.arrows {
            assert_eq!((0..9).filter(|_| turn(&mut c, a).is_some()).count(), 4);
        }
        assert!(c.px == once.px);
    }
}
