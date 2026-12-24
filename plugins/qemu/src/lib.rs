//! tests/qemu.sh's plugin, in no release: with psboot-test.own on psboot's command line, it offers an item that
//! logs every whole disk and boots the running psboot again, with an archive of its own after psboot's initrd whose
//! file the runs' /init names on the serial port. Picked by psboot.entry=, there is no menu and no start hook.
#![cfg_attr(not(test), no_std)]
extern crate alloc;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use psboot_formats::cpio;
use psboot_plugin::{self as host, Item, Kernel, Launch, Picked, Place};
use rustix::fs::{Mode, OFlags};

struct Qemu;

psboot_plugin::plugin!(Qemu);

const ASKED: &str = "psboot-test.own";
const ID: &str = "auto-psboot-test-own";
const MORE: &str = "/tmp/psboot-qemu.cpio";

fn asked() -> bool {
    let own = host::read_file("/proc/cmdline", 1 << 16).unwrap_or_default();
    String::from_utf8_lossy(&own).split_whitespace().any(|w| w == ASKED)
}

impl host::Plugin for Qemu {
    fn items(&self, place: Place) -> Vec<Item> {
        if place != Place::Entries || !asked() {
            return vec![];
        }
        vec![Item { id: ID.into(), title: "psboot again".into(), ..Default::default() }]
    }

    fn picked(&self, _place: Place, id: &str) -> Picked {
        if id == ID {
            host::drives().iter().for_each(|d| host::log(&drive(d)));
            host::log(&format!("psboot-qemu: {}", again()));
        }
        Picked::Nothing
    }
}

/// `psboot-qemu: <name> <size> <sector> <table> <psboot> <fs>:<label> <n>:<start>:<size>:<fs>:<label>...`
fn drive(d: &host::Drive) -> String {
    let table = if d.table.is_empty() { "none" } else { &d.table };
    let mut line =
        format!("psboot-qemu: {} {} {} {table} {}", d.name, d.size, d.sector, if d.psboot { "psboot" } else { "-" });
    line += &format!(" {}:{}", d.fs, d.label);
    for p in &d.parts {
        line += &format!(" {}:{}:{}:{}:{}", p.n, p.start, p.size, p.fs, p.label);
    }
    line
}

/// Boots the running psboot with [`MORE`], to boot the entry `test`; why it did not.
fn again() -> String {
    let own = match host::uki(None) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let kept = own.split_whitespace().filter(|w| !w.starts_with("psboot.entry=") && *w != ASKED);
    let options = Some(kept.chain(["psboot.entry=test"]).map(String::from).collect());
    let more = cpio::write([cpio::Entry::new("psboot-test-more-plugin", cpio::FILE | 0o644, b"plugin\n")]);
    if let Err(e) = more.map_err(|e| format!("{e}")).and_then(|b| write(MORE, &b)) {
        return e;
    }
    host::boot(Launch { initrd: vec![MORE.into()], options, ..Launch::new("psboot again", Kernel::Own) })
}

fn write(path: &str, mut b: &[u8]) -> Result<(), String> {
    let err = |e: rustix::io::Errno| format!("{path}: {e}");
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::CLOEXEC;
    let fd = rustix::fs::open(path, flags, Mode::from_raw_mode(0o600)).map_err(err)?;
    while !b.is_empty() {
        b = &b[rustix::io::write(&fd, b).map_err(err)?..];
    }
    Ok(())
}
