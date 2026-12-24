//! A plugin made for 6.0 under a psboot of a later minor: each way a minor grows, none of which it knows.
use psboot_plugin::{
    Answer, Disk, FromPlugin, Host, Item, Picked, Place, Plugin, ToPlugin, call, fits, minor, version,
};
use std::alloc::{Layout, alloc, dealloc};

struct First;

impl Plugin for First {
    fn items(&self, place: Place) -> Vec<Item> {
        match place {
            Place::Entries => vec![Item { id: "a".into(), title: "A".into(), ..Default::default() }],
            _ => vec![],
        }
    }

    fn picked(&self, _place: Place, id: &str) -> Picked {
        assert_eq!(id, "a");
        Picked::Rescan
    }
}

psboot_plugin::plugin!(First, needs = 0);

unsafe extern "C" fn host_alloc(n: usize, align: usize) -> *mut u8 {
    unsafe { alloc(Layout::from_size_align(n.max(1), align).unwrap()) }
}

unsafe extern "C" fn host_free(p: *mut u8, n: usize, align: usize) {
    unsafe { dealloc(p, Layout::from_size_align(n.max(1), align).unwrap()) }
}

/// Answers every call with a disk that has a key 6.0 does not know.
unsafe extern "C" fn host_call(_: *const u8, _: usize, len: *mut usize) -> *mut u8 {
    let answer = r#"{"disks":[{"dev":"/dev/a","fs":"ext4","later":{"b":[1]}}]}"#;
    unsafe {
        let out = host_alloc(answer.len(), 1);
        out.copy_from_nonoverlapping(answer.as_ptr(), answer.len());
        *len = answer.len();
        out
    }
}

/// [`Host`] with what a minor put at its end.
#[repr(C)]
struct Later {
    host: Host,
    more: unsafe extern "C" fn(),
}

unsafe extern "C" fn more() {}

const NOW: u32 = version(6, 9);

static LATER: Later = Later {
    host: Host { version: NOW, size: size_of::<Later>() as u32, alloc: host_alloc, free: host_free, call: host_call },
    more,
};

fn said(line: &str) -> String {
    let mut n = 0;
    unsafe {
        let p = psboot_plugin_hook(line.as_ptr(), line.len(), &mut n);
        let s = String::from_utf8(std::slice::from_raw_parts(p, n).to_vec()).unwrap();
        host_free(p, n, 1);
        s
    }
}

#[test]
fn what_a_minor_adds_breaks_no_plugin() {
    assert!(fits(NOW, psboot_plugin_version));
    unsafe { psboot_plugin_start(&LATER.host) };
    assert_eq!((minor(), LATER.host.size as usize), (9, size_of::<Host>() + size_of_val(&LATER.more)));
    // A hook, as `variants` for a system would be; a place, a menu's or a new one; a key.
    assert_eq!(said(r#"{"variants":{"root":"/dev/a","var":"/ostree/deploy/a/var"}}"#), r#"{"none":true}"#);
    assert_eq!(said(r#"{"items":"system"}"#), r#"{"items":[]}"#);
    assert_eq!(said(r#"{"items":"entries"}"#), r#"{"items":[{"id":"a","title":"A"}]}"#);
    assert_eq!(said(r#"{"picked":{"place":"entries","id":"a","later":{"b":[1]}}}"#), r#"{"rescan":true}"#);
    let disk = Disk { dev: "/dev/a".into(), fs: "ext4".into(), ..Default::default() };
    assert_eq!(call(&FromPlugin::Disks), Some(ToPlugin::Disks(vec![disk])));
    // The other way round, a plugin of a later minor that needs only 6.0: its keys are passed over, a kernel psboot
    // does not know is not another one in its place.
    let boot = |kernel: &str| FromPlugin::parse(&format!(r#"{{"boot":{{"title":"a","kernel":{kernel},"later":1}}}}"#));
    let item = Answer::parse(r#"{"items":[{"id":"a","title":"A","role":"later","os":"later","later":1}]}"#);
    assert_eq!(item, Some(Answer::Items(First.items(Place::Entries))));
    assert!(matches!(boot(r#"{"file":"/a","later":1}"#), Some(FromPlugin::Boot(_))));
    assert_eq!((boot(r#""later""#), boot(r#"{"later":"/a"}"#)), (None, None));
    assert_eq!(ToPlugin::parse(r#"{"unknown":true}"#), Some(ToPlugin::Unknown));
}
