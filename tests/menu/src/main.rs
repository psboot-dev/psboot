//! psboot's menu as a program of the firmware, for tests/menu.sh: it says what is on the screen, then what was picked.
#![feature(uefi_std)]
use psboot_ui::{Choice, Item, Look, Menu, Typed};
use std::cell::Cell;
use std::ptr::{null, null_mut};
use uefi_raw::protocol::console::{GraphicsOutputBltOperation, GraphicsOutputProtocol};
use uefi_raw::table::system::SystemTable;

include!("entries.rs");

/// `news`: asked each second.
fn choose(entries: &[Item], news: &dyn Fn() -> bool) -> Choice {
    psboot_ui::choose(Menu {
        title: "psboot",
        about: "",
        entries,
        row: true,
        tools: &Vec::new,
        default: 0,
        secs: None,
        notes: &Vec::new,
        bar: &|| None,
        back: false,
        shell: false,
        news,
        hot: &|_, _| Typed::Note(String::new()),
    })
}

/// The screen's size and what is on it.
fn screen() -> (usize, usize, Vec<u32>) {
    unsafe {
        let st = std::os::uefi::env::system_table().cast::<SystemTable>().as_ref();
        let mut gop = null_mut();
        let _ = ((*st.boot_services).locate_protocol)(&GraphicsOutputProtocol::GUID, null(), &mut gop);
        let gop = gop.cast::<GraphicsOutputProtocol>();
        let info = &*(*(*gop).mode).info;
        let (w, h) = (info.horizontal_resolution as usize, info.vertical_resolution as usize);
        let mut px = vec![0u32; w * h];
        let op = GraphicsOutputBltOperation::BLT_VIDEO_TO_BLT_BUFFER;
        let _ = ((*gop).blt)(gop, px.as_mut_ptr().cast(), op, 0, 0, 0, 0, w, h, w * 4);
        (w, h, px)
    }
}

/// Says whether the menu of `entries` is `on_linux`, by its sum.
fn shown(name: &str, entries: &[Item], on_linux: u64) {
    // Drawn, then away for news a second later: the picture stays.
    let asked = Cell::new(0);
    choose(entries, &|| asked.replace(asked.get() + 1) == 1);
    let (w, h, px) = screen();
    let same = (w, h) == SIZE && sum(&px) == on_linux;
    println!("\nFOUND {w}x{h} {name} {}", if same { "as on Linux" } else { "ANOTHER picture" });
    println!("sum {:#x}", sum(&px));
}

fn main() {
    psboot_ui::seed();
    psboot_rt::set_kernel_cmdline("");
    psboot_rt::hush_by_default();
    let entries = entries();
    for (theme, sum_on_linux) in THEMES {
        psboot_ui::themes::pick(theme);
        shown(theme.unwrap_or("default"), &entries, sum_on_linux);
    }
    psboot_ui::themes::pick(None);
    shown("disks", &disks(true), if cfg!(target_arch = "x86_64") { DISKS.0 } else { DISKS.1 });
    // The key that brought it, again and again before its first picture: none of its keys.
    psboot_ui::typed_before(0, 13);
    let asked = Cell::new(0);
    let held = choose(&entries, &|| {
        if asked.replace(asked.get() + 1) == 0 {
            println!("\nFOUND a key held");
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        asked.get() == 4
    });
    println!("\nFOUND the menu {}", if matches!(held, Choice::News(..)) { "stays" } else { "is LEFT" });
    let ready = Cell::new(false);
    let picked = choose(&entries, &|| {
        if !ready.replace(true) {
            println!("\nFOUND ready");
        }
        false
    });
    println!(
        "\nFOUND {}",
        match picked {
            Choice::Boot(i) => format!("picked {}", entries[i].title),
            _ => "something else".into(),
        }
    );
}
