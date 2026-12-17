//! The test theme under tests/burg/themes drawn as the boot menu and as a message, its pictures kept with
//! `PSBOOT_UI_PPM` as the other pictures are; and the program that made its pictures.
use crate::bind;
use crate::gfx::{Canvas, Fonts, Rect};
use crate::look::tests::keep;
use crate::look::{self, Cache};
use crate::menu::Item;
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

fn draw(c: &mut Canvas, cache: &mut Cache, t: &Theme, sel: usize, left: Option<f32>) -> look::Layout {
    let mut f = Fonts::new();
    let notes = ["Network: eth0: 192.168.7.20".to_string()];
    look::frame(c, &mut f, cache, t, "psboot", &items(), sel, left, &notes, None, bind::COMMANDS)
}

fn inside(r: &Rect, c: &Canvas) -> bool {
    r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= c.w as f32 && r.y + r.h <= c.h as f32 && r.w > 0.0 && r.h > 0.0
}

#[test]
fn the_test_theme_draws_the_boot_menu() {
    let t = theme();
    assert_eq!(t.vignette, 0.0);
    // Its fonts: one by its family, BURG's graphics font by name; none for a family not there.
    let faces = &t.burg.as_ref().unwrap().faces;
    assert_eq!(faces.find("Blocky Bold 26").map(|f| f.name.as_str()), Some("Blocky Regular 21"));
    assert_eq!(faces.find(super::pf2::DEFAULT).map(|f| f.family.as_deref()), Some(Some("Unifont")));
    assert!(faces.find("Sans Bold 20").is_none());
    let mut cells = vec![];
    for (w, h, name) in [(1920, 1080, "1080"), (3840, 2160, "2160")] {
        let (mut c, mut cache) = (Canvas::new(w, h), Cache::default());
        let first = draw(&mut c, &mut cache, &t, 0, Some(0.6));
        keep(&c, &format!(".burg-{name}-first"));
        // The countdown drawn again alone is the frame's own; with less left, only its place changes.
        let was = c.px.clone();
        let mut f = Fonts::new();
        let cd = first.burg.as_ref().expect("a countdown");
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
        assert_eq!(first.buttons.len(), 1);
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
        assert!(last.burg.is_none());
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
    look::prompt(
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
    look::frame(&mut d, &mut f, &mut Cache::default(), &Theme::default(), "", &[], 0, None, &[], None, 0);
    assert!(c.px[0] != d.px[0]);
    // A menu to go back from has its title, in the theme's text colour.
    let items = items();
    let back =
        look::frame(&mut c, &mut f, &mut cache, &t, "Fedora Linux 43", &items[..3], 0, None, &[], None, bind::BACK);
    keep(&c, ".burg-submenu");
    assert_eq!(back.cells.iter().flatten().count(), 3);
}

/// A theme with no screen is no BURG theme: psboot's own look.
#[test]
fn a_theme_without_a_menu_is_psboots_own() {
    let dir = super::tree::tests::scratch("nomenu");
    super::tree::tests::put(&dir, "t/theme", "screen { panel { } }");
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
    let b = t.burg.as_ref().unwrap();
    assert_eq!(b.key(KeyName::F(9)), Some(&Action::Off));
    assert_eq!(b.key(KeyName::F(10)), Some(&Action::Restart));
    assert_eq!(b.key(KeyName::Char('n')), Some(&Action::NextClass(None)));
    assert_eq!(b.key(KeyName::Char('q')), Some(&Action::Back));
    assert_eq!(b.key(KeyName::Tab), Some(&Action::Next));
    assert_eq!(b.key(KeyName::F(6)), Some(&Action::Next));
    assert_eq!(b.key(KeyName::Char('x')), None);
    // The next of the same class: the only Fedora is itself; Windows from Fedora; none of a class not there or
    // from an item with no class.
    let items = items();
    let next = |from, class| super::screen::next_class(b, &items, from, class);
    assert_eq!((next(0, None), next(0, Some("windows")), next(1, Some("fedora"))), (Some(0), Some(3), Some(0)));
    assert_eq!((next(0, Some("haiku")), next(4, None)), (None, None));
}
