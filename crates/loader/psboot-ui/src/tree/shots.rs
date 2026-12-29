//! The boot menu and psboot's screens drawn in the test themes and the shipped ones, their pictures kept with
//! `PSBOOT_UI_PPM` as the other pictures are.
use crate::Look;
use crate::bind;
use crate::frame::{Cache, Layout};
use crate::gfx::{Canvas, Fonts, Rect};
use crate::menu::Item;
use crate::out::screens;
use crate::theme::Theme;

pub(crate) mod burg;
mod native;
mod shipped;

/// The picture that tests/menu.sh finds on the firmware's screen, with its icons.
#[cfg(feature = "svg")]
mod firmware {
    use crate::{Item, Look};
    include!("../../../../../tests/menu/src/entries.rs");

    #[test]
    fn the_pictures_on_the_firmware_are_linux_s() {
        use crate::{frame::Cache, gfx, out::screens};
        let themes = THEMES.map(|(name, _)| {
            let t = match name {
                Some("plain") => super::burg::theme(),
                Some("paint") => super::native::native("paint"),
                name => crate::tree::prompt::tests::shipped(name),
            };
            let (mut c, mut f) = (gfx::Canvas::new(SIZE.0, SIZE.1), gfx::Fonts::new());
            screens::frame(&mut c, &mut f, &mut Cache::default(), &t, "psboot", &entries(), 0, None, &[], None, 0);
            (name, sum(&c.px))
        });
        assert!(themes == THEMES, "{themes:#x?}");
        let t = crate::tree::prompt::tests::shipped(None);
        let disks = [true, false].map(|drawn| {
            let (mut c, mut f) = (gfx::Canvas::new(SIZE.0, SIZE.1), gfx::Fonts::new());
            screens::frame(&mut c, &mut f, &mut Cache::default(), &t, "psboot", &disks(drawn), 0, None, &[], None, 0);
            sum(&c.px)
        });
        assert!(disks == [DISKS.0, DISKS.1], "{disks:#x?}");
    }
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

fn draw(c: &mut Canvas, cache: &mut Cache, t: &Theme, sel: usize, left: Option<f32>) -> Layout {
    let mut f = Fonts::new();
    let notes = ["Network: eth0: 192.168.7.20".to_string()];
    screens::frame(c, &mut f, cache, t, "psboot", &items(), sel, left, &notes, None, bind::COMMANDS)
}

fn inside(r: &Rect, c: &Canvas) -> bool {
    r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= c.w as f32 && r.y + r.h <= c.h as f32 && r.w > 0.0 && r.h > 0.0
}
