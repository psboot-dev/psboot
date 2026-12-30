//! The default theme, `light` and `classic` in every scene, pinned by the sums under tests/pins.
use super::native::native;
use super::{inside, items};
use crate::Look;
use crate::bind;
use crate::frame::Cache;
use crate::gfx::{Canvas, Fonts, Rect};
use crate::menu::Item;
use crate::out::screens;
use crate::render::widgets::tests::keep;
use crate::theme::Theme;
use crate::tree::prompt::tests::shipped;
use crate::tree::{ask, prompt};
use std::path::Path;

/// A selection move at 3840x2160 timed: the menu drawn by the paint test tree, by the built-in tree as the default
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
        ("paint", native("paint")),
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
    let dir = crate::tree::node::tests::scratch("no-list");
    crate::tree::node::tests::put(&dir, "plain/theme.ui", "-list { }\n");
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
/// shown; a passphrase and a question drawn by psboot over it. Each picture of the menu's theme, scene, size and sum,
/// a line each.
fn scenes() -> String {
    use crate::menu::{Bar, BarAt};
    let themes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../themes");
    let (_, w) = crate::tree::native::load(&themes, Some(Path::new("classic/theme.ui")), &[]);
    assert!(w.is_empty(), "classic: {w:?}");
    let pad = prompt::tests::pad();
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
    let asked: Vec<Item> = question.iter().map(|i| Item { root: String::new(), ..i.clone() }).collect();
    let destroys = "All on it is erased: EFI system partition, Microsoft reserved partition, Windows, Windows RE, Data, \
                    Fedora Linux 43 (Workstation Edition), Fedora Silverblue 43. Then bluefin is installed.";
    let all = [(1920, 1080), (1280, 720), (3840, 2160), (3024, 1964)];
    let two = [(1920, 1080), (1280, 720)];
    let one = [(1920, 1080)];
    let mut f = Fonts::new();
    let mut sums = String::new();
    type Scene<'a> = (&'a str, Vec<Item>, &'a str, usize, Option<f32>, &'a [String], Option<&'a BarAt>, u8, bool);
    // Name, items, title, picked, countdown, notes, bar, keys, pad. `opening`: the menu as it ends.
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
        (("opening", named_items(6), "", 1, None, &notes, None, bind::COMMANDS, false), &two),
        (("opening-list", advanced(), "Advanced", 0, None, &[], None, bind::BACK | bind::LIST, false), &one),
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
        (
            (
                "asked",
                asked,
                "Erase Samsung SSD 990 PRO 2TB (nvme0n1)?",
                0,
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
                cache.leaving = scene.starts_with("opening").then(|| "Opening Advanced".into());
                cache.pad = if *pad_on { pad.clone() } else { None };
                cache.about = if *scene == "asked" { destroys.into() } else { String::new() };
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
    sums
}

/// On a portrait screen every row, question, key and hint is on the screen, kept as `.n12-<scene>-<w>x<h>`.
#[test]
fn a_portrait_screen_holds_every_screen() {
    let pad = prompt::tests::pad();
    let (t, mut f, mut off) = (shipped(None), Fonts::new(), vec![]);
    let mut versions = named_items(6);
    versions[1].more = true;
    let remove = "Remove psboot:fedora-workstation on Samsung SSD 990 PRO 2TB (nvme0n1)?";
    let list = bind::BACK | bind::LIST;
    let menus: Vec<(&str, Vec<Item>, &str, u8)> = vec![
        ("main", versions, "", bind::COMMANDS),
        ("networks", networks(), "Wi-Fi", list),
        ("long", files(), "ESP", list),
        ("remove", advanced(), remove, list),
    ];
    // What is past an edge is cut to it.
    let clear = |r: &Rect, c: &Canvas| inside(r, c) && r.x > 0.0 && r.x + r.w < c.w as f32;
    for (w, h) in [(1080, 1920), (800, 1280), (768, 1024)] {
        let mut on = |scene: &str, c: &Canvas, boxes: Vec<Rect>| {
            keep(c, &format!(".n12-{scene}-{w}x{h}"));
            off.extend(boxes.into_iter().filter(|r| !clear(r, c)).map(|r| format!("{scene} {w}x{h} {r:?}")));
        };
        for (scene, items, title, keys) in &menus {
            let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
            cache.pad = pad.clone();
            let l = screens::frame(&mut c, &mut f, &mut cache, &t, title, items, 1, None, &[], None, *keys);
            on(scene, &c, l.cells.into_iter().flatten().chain(cache.hints.iter().map(|h| h.1)).collect());
        }
        let (mut c, mut cache, b) = (Canvas::new(w, h), Cache::default(), t.menu_tree().unwrap());
        let a = ask::Asked {
            title: "Boot Network boot?",
            text: "Nothing checks what comes from tftp://192.168.7.1:\nanyone on this network can have put it there.",
            warn: true,
            choices: ask::answers(&bind::answers("boot", false), None),
            picked: Some(1),
            hints: ask::lines(&bind::CONFIRM.hints(0), None),
            pad: false,
            pointer: None,
        };
        let shown = ask::draw(&mut c, &mut f, &mut cache, &t, b, &a).unwrap();
        on("question", &c, shown.hover);
        let osk = Some(crate::osk::Osk { seen: Some(false), ..Default::default() });
        let hints = bind::LINE.screen.hints(bind::SKIP | bind::SECRET);
        cache.pad = pad.clone();
        let (label, field) = ("Passphrase for Samsung 990 PRO", prompt::Field::Secret(9, 9));
        let note = "Fedora Linux 43 is encrypted.";
        let mut c = Canvas::new(w, h);
        let keys = prompt::draw(&mut c, &mut f, &mut cache, &t, b, "psboot", label, note, field, osk.as_ref(), &hints);
        on("passphrase", &c, keys.unwrap());
    }
    assert!(off.is_empty(), "{off:#?}");
}

/// The pinned sums of [`scenes`]; without the `svg` feature icons that are SVG are not drawn.
const PINS: &str = if cfg!(feature = "svg") { "tests/pins/shipped.txt" } else { "tests/pins/shipped-plain.txt" };

/// A change of the look fails here until [`pin_the_scenes`] has pinned it.
#[test]
fn the_shipped_themes_in_every_scene() {
    let sums = scenes();
    let pinned = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(PINS)).unwrap();
    let changed: Vec<&str> = sums.lines().filter(|l| !pinned.lines().any(|p| p == *l)).collect();
    assert!(
        changed.is_empty() && sums.lines().count() == pinned.lines().count(),
        "the boot menu's pictures changed: {changed:?}\nAfter looking at them, pin them with pin_the_scenes"
    );
}

/// Pins the pictures as they are now, once they are approved: run it as it is and with `--no-default-features`.
/// `cargo test -p psboot-ui -- --ignored pin_the_scenes`
#[test]
#[ignore]
fn pin_the_scenes() {
    std::fs::write(Path::new(env!("CARGO_MANIFEST_DIR")).join(PINS), scenes()).unwrap();
}

/// Each released theme.toml key changes the boot menu that the built-in tree draws with it, and an empty theme.toml
/// draws the default theme.
#[test]
fn every_theme_toml_key_changes_the_built_in_look() {
    let root = crate::tree::node::tests::scratch("keys");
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

/// The mark of an entry with versions is a chevron down where Down opens them, picked or not, and three dots with more
/// rows of tiles; a click finds it.
#[test]
fn the_mark_of_versions_says_what_down_does() {
    let (t, mut f) = (shipped(None), Fonts::new());
    // How high the bright part of each mark is, of the mark.
    let mut marks = |n: usize, sel: usize| {
        let mut items = named_items(n);
        (items[0].more, items[1].more) = (true, true);
        let mut c = Canvas::new(1920, 1080);
        let l = screens::frame(&mut c, &mut f, &mut Cache::default(), &t, "", &items, sel, None, &[], None, 0);
        assert_eq!((l.marks.iter().map(|m| m.0).collect::<Vec<_>>(), l.one_row(n)), (vec![0, 1], n == 6));
        [0, 1].map(|i| {
            let r = &l.marks[i].1;
            let (x, y, side) = (r.x as usize, r.y as usize, r.h as usize);
            let bright = |y: usize| (x..x + side).any(|x| c.px[y * c.w + x] & 0xff > 0xe0);
            (y..y + side).filter(|&y| bright(y)).count() as f32 / side as f32
        })
    };
    assert!([marks(6, 0), marks(6, 1)].concat().iter().all(|h| *h > 0.2));
    assert!(marks(14, 0).iter().all(|h| *h < 0.12));
}

/// The systems an installer has, as tiles.
fn systems() -> Vec<Item> {
    let one = |name: &str, color: u32, value: &str| Item {
        title: name.into(),
        value: value.into(),
        look: Look { name: name.into(), ids: vec![name.to_lowercase()], color: Some(color), ..Default::default() },
        ..Default::default()
    };
    let another = Look::system("edit", "Another image", crate::accent::DEVICE);
    vec![
        one("Bazzite", 0x7b3fe4, "3 desktops"),
        one("Aurora", 0x2f7de1, "Stored"),
        one("Bluefin", 0x2457d0, ""),
        Item { root: "GNOME, KDE Plasma or no desktop".into(), ..one("Fedora", 0x3c6eb4, "3 desktops") },
        one("CentOS Stream", 0x7a3a92, ""),
        one("AlmaLinux", 0x0f4266, ""),
        Item { off: true, look: another, ..one("Another image", 0, "") },
    ]
}

/// Two drives, the ways to install on each, and one that is left out.
fn drives(sel: usize) -> Vec<Item> {
    use crate::menu::{Drive, Part, PartKind, Pick};
    let part = |name: &str, size, kind| Part { name: name.into(), size, kind };
    let beside = |gb: u64| {
        vec![
            part("", 1, PartKind::Kept),
            part("Windows 1.5 TB", 1500, PartKind::Kept),
            part(&format!("Fedora {gb} GB"), gb, PartKind::New),
            part("", 499 - gb, PartKind::Free),
        ]
    };
    let ssd = || Some(Drive { name: "WD_BLACK SN7100 (nvme0n1)".into(), value: "2.0 TB".into(), parts: beside(0) });
    let usb = Drive {
        name: "Samsung T7 (sda)".into(),
        value: "1.0 TB".into(),
        parts: vec![part("Data 900 GB", 900, PartKind::Kept), part("Free 100 GB", 100, PartKind::Free)],
    };
    let pick = |gb| Pick { value: format!("{gb} GB"), root: "Nothing is erased".into(), parts: beside(gb) };
    let one = |title: &str, drive| Item { title: title.into(), drive, ..Default::default() };
    vec![
        Item { picks: vec![pick(120), pick(480)], parts: beside(480), ..one("In its free space", ssd()) },
        Item { parts: vec![part("Fedora 2.0 TB", 1, PartKind::New)], ..one("Erase the whole drive", ssd()) },
        one("Partition by hand", ssd()),
        one("In its free space", Some(usb)),
        Item { off: true, value: "128 GB".into(), root: "Too small".into(), ..one("SD card (sdb)", None) },
    ]
    .into_iter()
    .enumerate()
    .map(|(i, it)| Item { value: if i == 0 { "480 GB".into() } else { it.value }, pick: usize::from(sel == 0), ..it })
    .collect()
}

/// A theme whose `steps` has no tiles shows a step of tiles as rows.
#[test]
fn steps_without_tiles_are_rows() {
    let dir = crate::tree::node::tests::scratch("no-tiles");
    crate::tree::node::tests::put(&dir, "plain/theme.ui", "+steps { -template_tile { } }\n");
    let t = Theme::from_dir("", &dir.join("plain"));
    let (mut c, mut f, mut cache) = (Canvas::new(1280, 720), Fonts::new(), Cache::default());
    let names = vec![("System".to_string(), String::new())];
    cache.steps = Some(crate::menu::Steps { title: "Install".into(), names, at: 0, tiles: true });
    let l = screens::frame(&mut c, &mut f, &mut cache, &t, "Which system?", &systems(), 3, None, &[], None, bind::BACK);
    assert!(l.cells.len() == 7 && l.cells.iter().all(|r| r.is_some_and(|r| inside(&r, &c))), "{:?}", l.cells);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The Check of an install that erases a drive: what was chosen, the drive as it will be, and the row that does it.
fn check() -> Vec<Item> {
    use crate::menu::{Drive, Part, PartKind, Pick};
    let row = |title: &str, value: &str| Item { title: title.into(), value: value.into(), ..Default::default() };
    let new = vec![Part { name: "Fedora 2.0 TB".into(), size: 1, kind: PartKind::New }];
    let drive = Drive { name: "WD_BLACK SN7100 (nvme0n1)".into(), value: "Drive, 2.0 TB".into(), parts: new };
    let systems = ["ext4", "btrfs", "xfs"].map(|v| Pick { value: v.into(), root: String::new(), parts: vec![] });
    let sub = "Enter goes back to pick another drive, or another way to install on it";
    vec![
        row("System", "Fedora"),
        row("Desktop", "GNOME"),
        Item { picks: systems.into(), ..row("File system", "ext4") },
        Item { drive: Some(drive), root: sub.into(), ..row("Drive", "The whole drive") },
        Item { warn: true, root: "This cannot be undone".into(), ..row("Erase the drive and install", "") },
    ]
}

/// Each step's screen: its rows, keys and arrows on the screen beside the steps, kept as
/// `.steps-<theme>-<scene>-<w>x<h>`. The row that erases has its warning at its end, and what it erases is said
/// past the 512th character where the rows hold as much.
#[test]
fn the_steps_of_an_install() {
    use crate::menu::{Bar, BarAt, Steps};
    let steps = |at: usize, tiles| {
        let chosen = ["Fedora", "GNOME", "WD_BLACK SN7100", ""];
        let names = ["System", "Desktop", "Drive", "Check", "Install"];
        let names = names.iter().enumerate();
        let names =
            names.map(|(i, n)| (n.to_string(), if i < at { chosen.get(i).unwrap_or(&"") } else { "" }.to_string()));
        Steps { title: "Install".into(), names: names.collect(), at, tiles }
    };
    let row = |title: &str, value: &str| Item { title: title.into(), value: value.into(), ..Default::default() };
    let of = |icon: &str, title: &str| Item { look: Look::system(icon, title, 0), ..row(title, "") };
    let bar = BarAt {
        bar: Bar { step: "Copying the system".into(), part: Some(0.4), detail: "1.2 of 2.9 GB".into() },
        at: 0.4,
    };
    let desktops = [("GNOME", "Stored"), ("KDE Plasma", ""), ("No desktop", "")].map(|(t, v)| row(t, v)).to_vec();
    let picked = Item { root: "The new system is picked there".into(), ..of("back", "Back to the menu") };
    let end = vec![picked, of("power", "Restart")];
    let goes = "Nothing has been written yet. All on WD_BLACK SN7100 (nvme0n1) is erased: EFI system partition, \
                Microsoft reserved partition, Windows, Windows RE. Then Fedora is installed on it.";
    let doing = vec![of("warning", "Cancel"), of("file", "Log")];
    let (back, list) = (bind::BACK, bind::BACK | bind::LIST);
    let scenes: Vec<(&str, Steps, &str, &str, Vec<Item>, usize, Option<&BarAt>, u8)> = vec![
        ("system", steps(0, true), "Which system?", "", systems(), 3, None, back),
        ("desktop", steps(1, false), "Which desktop?", "", desktops, 0, None, list),
        ("drive", steps(2, false), "Where to install it?", "", drives(0), 0, None, list),
        ("erase", steps(2, false), "Where to install it?", "", drives(1), 1, None, list),
        ("check", steps(3, false), "Check before it starts", goes, check(), 3, None, list),
        ("install", steps(4, false), "Installing Fedora", "", doing, 1, Some(&bar), list | bind::CANCEL),
        ("done", steps(5, false), "Fedora is installed", "", end, 0, None, list),
    ];
    let mut f = Fonts::new();
    for theme in [None, Some("light"), Some("classic")] {
        let (t, name) = (shipped(theme), theme.unwrap_or("default"));
        for (scene, steps, title, about, items, sel, bar, keys) in &scenes {
            let sizes: &[(usize, usize)] = if theme.is_none() { &[(1280, 720), (768, 1024)] } else { &[(1280, 720)] };
            for &(w, h) in sizes {
                let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
                (cache.steps, cache.about) = (Some(steps.clone()), about.to_string());
                let l = screens::frame(&mut c, &mut f, &mut cache, &t, title, items, *sel, None, &[], *bar, *keys);
                keep(&c, &format!(".steps-{name}-{scene}-{w}x{h}"));
                let hints = cache.hints.iter().map(|h| h.1);
                let boxes: Vec<Rect> = l.cells.iter().flatten().copied().chain(hints).collect();
                assert!(boxes.iter().all(|r| inside(r, &c)), "{name} {scene} {w}x{h}: {boxes:?}");
                assert!(l.cells[*sel].is_some(), "{name} {scene} {w}x{h}");
                assert_eq!(l.turns.len(), 2 * items.iter().filter(|i| !i.picks.is_empty()).count());
                if *scene != "check" {
                    continue;
                }
                let mut other = |about: &str, items: &[Item]| {
                    let (mut d, mut cache) = (Canvas::new(w, h), Cache::default());
                    (cache.steps, cache.about) = (Some(steps.clone()), about.to_string());
                    screens::frame(&mut d, &mut f, &mut cache, &t, title, items, *sel, None, &[], *bar, *keys);
                    (0..d.px.len()).filter(|&i| d.px[i] != c.px[i]).map(|i| ((i % w) as f32, (i / w) as f32)).collect()
                };
                let unmarked: Vec<Item> = items.iter().map(|i| Item { warn: false, ..i.clone() }).collect();
                let mark: Vec<(f32, f32)> = other(about, &unmarked);
                let row = l.cells[items.len() - 1].unwrap();
                let at_end = |&(x, y): &(f32, f32)| row.contains(x, y) && x > row.x + row.w / 2.0;
                // The marks are SVGs.
                let drawn = mark.is_empty() != cfg!(feature = "svg");
                assert!(drawn && mark.iter().all(at_end), "{name} {w}x{h}: {row:?} {mark:?}");
                let parts: Vec<String> = (1..=24).map(|n| format!("Basic data partition {n}")).collect();
                let long = format!("Nothing has been written yet. All on it is erased: {}.", parts.join(", "));
                let cut: String = long.chars().take(512).collect();
                // The portrait screen's rows end before that, in `…`.
                assert!(w < h || other(&long, items) != other(&cut, items), "{name} {w}x{h}");
            }
        }
    }
    // A step of tiles goes by place, one of rows does not.
    let mut go = |i: usize, key| {
        let (_, steps, title, _, items, sel, bar, keys) = &scenes[i];
        let (mut c, mut cache) = (Canvas::new(640, 360), Cache::default());
        cache.steps = Some(steps.clone());
        let t = shipped(None);
        let l = screens::frame(&mut c, &mut f, &mut cache, &t, title, items, *sel, None, &[], *bar, *keys);
        l.step(0, items.len(), key, true)
    };
    use crate::input::Key;
    assert_eq!((go(0, Key::Down), go(0, Key::Right), go(1, Key::Down)), (5, 1, 1));
}
