//! The Linux entries of a SYSLINUX/PXELINUX configuration: LABEL, KERNEL or LINUX, INITRD, APPEND, MENU LABEL,
//! DEFAULT, IPAPPEND and INCLUDE. What SYSLINUX boots as no Linux kernel (COM32 modules such as menu.c32, memdisk,
//! boot sectors, .com programs) and LOCALBOOT are left out.
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// The ends of the file names SYSLINUX boots as something other than a Linux kernel.
const NOT_LINUX: [&str; 6] = [".c32", ".cbt", ".com", ".bin", ".bs", ".bss"];
/// The end PXELINUX alone reads as a network boot program: elsewhere `vmlinuz-6.8.0` is a kernel.
const PXE: &str = ".0";

/// The most bytes that the APPEND before the first LABEL takes in all the entries it goes to.
const COPIES_MAX: usize = 1 << 20;
/// The most bytes of all the files INCLUDE names.
const INCLUDED_MAX: usize = 1 << 20;

#[derive(Debug, Default, PartialEq)]
pub struct Entry {
    pub label: String,
    pub title: String,
    pub kernel: String,
    pub initrd: Vec<String>,
    pub append: String,
    /// IPAPPEND 2: BOOTIF=, the booting interface's MAC address.
    pub bootif: bool,
}

/// An APPEND line: its words but `-`, and the initrds an `initrd=` among them names.
fn appended(v: &str) -> (String, Option<Vec<String>>) {
    let (mut words, mut initrd): (Vec<&str>, _) = (vec![], None);
    for w in v.split_whitespace().filter(|&w| w != "-") {
        match w.strip_prefix("initrd=") {
            Some(i) => initrd = Some(i.split(',').map(Into::into).collect()),
            None => words.push(w),
        }
    }
    (words.join(" "), initrd)
}

/// PXELINUX's entries in order, the default one first; `include` reads a file INCLUDE names.
pub fn entries(cfg: &str, include: &mut dyn FnMut(&str) -> Option<String>) -> Vec<Entry> {
    read(cfg, true, include)
}

/// [`entries`] of a configuration on a disk or an image, ISOLINUX's or SYSLINUX's.
pub fn disk_entries(cfg: &str, include: &mut dyn FnMut(&str) -> Option<String>) -> Vec<Entry> {
    read(cfg, false, include)
}

fn read(cfg: &str, pxe: bool, include: &mut dyn FnMut(&str) -> Option<String>) -> Vec<Entry> {
    let mut list: Vec<Entry> = vec![];
    let mut default = String::new();
    // The files being read, an included one after what includes it, and how far each is.
    let mut files = vec![(String::from(cfg), 0)];
    let (mut text, mut included, mut room) = (false, 0, INCLUDED_MAX);
    // APPEND and IPAPPEND before the first LABEL are for every entry that has none of its own.
    let (mut all, mut all_bootif) = ((String::new(), None), false);
    // The entries with an APPEND of their own.
    let mut own: Vec<bool> = vec![];
    // The entries whose kernel LINUX names, which SYSLINUX boots as Linux whatever its name.
    let mut forced: Vec<bool> = vec![];
    while let Some((file, at)) = files.last_mut() {
        let Some(line) = file[*at..].split_inclusive('\n').next() else {
            files.pop();
            continue;
        };
        *at += line.len();
        let line = line.trim().to_string();
        let line = line.as_str();
        let (k, v) = line.split_once(char::is_whitespace).map_or((line, ""), |(k, v)| (k, v.trim()));
        let k = k.to_ascii_lowercase();
        if text || k == "text" {
            text = k != "endtext";
            continue;
        }
        let mut more = |f: &str| {
            included += 1;
            if included <= 32
                && let Some(t) = include(f)
                && let Some(left) = room.checked_sub(t.len())
            {
                room = left;
                files.push((t, 0));
            }
        };
        let e = list.last_mut();
        match (k.as_str(), e) {
            ("include", _) => more(v.split_whitespace().next().unwrap_or_default()),
            ("label", _) => {
                list.push(Entry { label: v.into(), bootif: all_bootif, ..Default::default() });
                own.push(false);
                forced.push(false);
            }
            ("default", _) => default = v.split_whitespace().next().unwrap_or_default().into(),
            ("menu", e) => {
                let (w, rest) = v.split_once(char::is_whitespace).map_or((v, ""), |(w, r)| (w, r.trim()));
                match (w.to_ascii_lowercase().as_str(), e) {
                    ("include", _) => more(rest.split_whitespace().next().unwrap_or_default()),
                    ("label", Some(e)) => e.title = rest.replace('^', ""),
                    ("default", Some(e)) => default = e.label.clone(),
                    _ => {}
                }
            }
            ("kernel" | "linux", Some(e)) => {
                e.kernel = v.into();
                if let Some(f) = forced.last_mut() {
                    *f = k == "linux";
                }
            }
            ("initrd", Some(e)) => e.initrd = v.split(',').map(Into::into).collect(),
            ("append", Some(e)) => {
                let (words, initrd) = appended(v);
                e.append = words;
                if let Some(i) = initrd {
                    e.initrd = i;
                }
                if let Some(o) = own.last_mut() {
                    *o = true;
                }
            }
            ("append", None) => all = appended(v),
            ("ipappend" | "sysappend", Some(e)) => e.bootif = v.parse::<u32>().is_ok_and(|n| n & 2 != 0),
            ("ipappend" | "sysappend", None) => all_bootif = v.parse::<u32>().is_ok_and(|n| n & 2 != 0),
            _ => {}
        }
    }
    let linux = |kernel: &str, forced: bool| {
        let file = kernel.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
        let other = NOT_LINUX.iter().any(|x| file.ends_with(x)) || pxe && file.ends_with(PXE);
        !file.is_empty() && file != "memdisk" && (forced || !other)
    };
    let (append, initrd) = (all.0, all.1.unwrap_or_default());
    let copy = append.len() + initrd.iter().map(|i| size_of::<String>() + i.len()).sum::<usize>();
    let mut room = COPIES_MAX;
    let mut all: Vec<Entry> = vec![];
    for ((mut e, own), forced) in list.into_iter().zip(own).zip(forced) {
        let line = core::mem::take(&mut e.kernel);
        let (kernel, args) = line.split_once(char::is_whitespace).unwrap_or((&line, ""));
        if !linux(kernel, forced) {
            continue;
        }
        if !own {
            let Some(left) = room.checked_sub(copy) else { break };
            room = left;
            e.append = append.clone();
            if e.initrd.is_empty() {
                e.initrd = initrd.clone();
            }
        }
        // What follows the kernel's name on its line goes to it, before what APPEND adds.
        if !args.is_empty() {
            e.append = format!("{} {}", args.trim(), e.append).trim().into();
        }
        e.kernel = kernel.into();
        if e.title.is_empty() {
            e.title = e.label.clone();
        }
        all.push(e);
    }
    let mut list = all;
    if let Some(i) = list.iter().position(|e| e.label.eq_ignore_ascii_case(&default)) {
        let d = list.remove(i);
        list.insert(0, d);
    }
    list
}

/// Where PXELINUX looks for its configuration, in order: by MAC address, by the address in hex with fewer and
/// fewer digits, then `default`.
pub fn pxe_names(mac: [u8; 6], ip: [u8; 4]) -> Vec<String> {
    let mac: Vec<String> = mac.iter().map(|b| format!("{b:02x}")).collect();
    let hex: String = ip.iter().map(|b| format!("{b:02X}")).collect();
    let mut v = vec![format!("01-{}", mac.join("-"))];
    v.extend((1..=8).rev().map(|n| hex[..n].to_string()));
    v.push("default".into());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pxelinux() {
        let cfg = "DEFAULT vesamenu.c32\nPROMPT 0\nMENU TITLE Boot\n\
            LABEL local\n  MENU LABEL Boot from ^disk\n  LOCALBOOT 0\n\
            label linux\n  menu label ^Install\n  kernel images/vmlinuz\n  append initrd=images/initrd.img,extra.img ip=dhcp -\n  ipappend 2\n\
            LABEL rescue\n  MENU DEFAULT\n  LINUX /rescue/vmlinuz\n  INITRD /rescue/initrd\n  APPEND rescue\n\
            LABEL menu\n  KERNEL menu.c32\n";
        let e = entries(cfg, &mut |_| None);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].label, "rescue");
        assert_eq!(
            (e[0].kernel.as_str(), e[0].initrd.clone(), e[0].append.as_str()),
            ("/rescue/vmlinuz", vec!["/rescue/initrd".to_string()], "rescue")
        );
        assert_eq!(e[0].title, "rescue");
        assert_eq!(e[1].title, "Install");
        assert_eq!(e[1].initrd, ["images/initrd.img", "extra.img"]);
        assert_eq!(e[1].append, "ip=dhcp");
        assert!(e[1].bootif && !e[0].bootif);
        assert_eq!(entries("default b\nlabel a\nkernel a\nlabel b\nkernel b\n", &mut |_| None)[0].label, "b");
        // APPEND and IPAPPEND before the first LABEL, and what follows a kernel's name; a menu of another file
        // is no kernel.
        let cfg = "ipappend 2\nappend initrd=all.img console=ttyS0\nlabel a\n kernel a quiet\n\
            label b\n kernel b\n append -\n ipappend 0\nlabel c\n kernel c single\n append rw\n initrd c.img\n\
            label more\n kernel vesamenu.c32 more.cfg\n";
        let e = entries(cfg, &mut |_| None);
        let got: Vec<_> =
            e.iter().map(|e| (e.kernel.as_str(), e.append.as_str(), e.initrd.join(","), e.bootif)).collect();
        let want =
            [("a", "quiet console=ttyS0", "all.img", true), ("b", "", "", false), ("c", "single rw", "c.img", true)];
        assert_eq!(got, want.map(|(k, a, i, b)| (k, a, i.to_string(), b)));
        // Debian's: menu.cfg includes live.cfg; help text is no keywords.
        let read = &mut |f: &str| {
            (f == "live.cfg")
                .then(|| "label live\n linux /live/vmlinuz\n initrd /live/initrd.img\n append boot=live\n".to_string())
        };
        let e = entries("menu include live.cfg Live\nlabel x\n text help\n kernel no\n endtext\n", read);
        assert_eq!(e.len(), 1);
        assert_eq!((e[0].kernel.as_str(), e[0].append.as_str()), ("/live/vmlinuz", "boot=live"));
        // memdisk, a boot sector and a DOS program are no Linux; what LINUX names is, whatever its name.
        let cfg = "label fd\n kernel /boot/MEMDISK\n append initrd=fd.img\nlabel pxe\n kernel pxelinux.0\n\
            label dos\n kernel /tools/memtest.com\nlabel bs\n kernel boot.bss\nlabel l\n linux /boot/vmlinuz-6.8.0\n";
        let e = entries(cfg, &mut |_| None);
        assert_eq!(e.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["l"]);
        let cfg = "label k\n kernel /boot/vmlinuz-6.8.0\nlabel m\n kernel menu.c32\n";
        assert_eq!(entries(cfg, &mut |_| None), []);
        let e = disk_entries(cfg, &mut |_| None);
        assert_eq!(e.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["k"]);
    }

    #[test]
    fn a_global_append_copied_only_so_often() {
        let all = "x".repeat(64 << 10);
        let labels =
            |n: usize, kernel: &str| format!("append initrd=i {all}\n") + &format!("label a\n{kernel}").repeat(n);
        let count = |cfg: &str| entries(cfg, &mut |_| None).len();
        assert_eq!(count(&labels(10, "kernel k\n")), 10);
        assert_eq!(count(&labels(1000, "kernel k\n")), COPIES_MAX / (64 << 10) - 1);
        // One of its own takes none, nor does what is no Linux.
        assert_eq!(count(&labels(1000, "kernel k\nappend ro\n")), 1000);
        let cfg = labels(1000, "kernel menu.c32\n") + "label b\nkernel k\n";
        assert_eq!(count(&cfg), 1);
        let initrds = format!("append initrd={}\n", "a,".repeat(32 << 10));
        assert_eq!(count(&(initrds + &"label a\nkernel k\n".repeat(1000))), 1);
    }

    #[test]
    fn included_files_come_to_only_so_much() {
        let label = "label a\nkernel k\n";
        let count = |cfg: &str, file: &str| entries(cfg, &mut |_| Some(file.to_string())).len();
        // Read where they are named, one that names itself too, to the 32nd.
        let mut include = |f: &str| Some(format!("label {f}\nkernel {f}\n{}", if f == "b" { "include c" } else { "" }));
        let e = entries("label a\nkernel a\ninclude b\nlabel d\nkernel d", &mut include);
        assert_eq!(e.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d"]);
        assert_eq!(count("include x\n", &format!("{label}include x\n{label}")), 64);
        // Files past the limit are left out, what names them is read on.
        let big = label.repeat((INCLUDED_MAX / 2) / label.len());
        let each = big.len() / label.len();
        assert_eq!(count(&("include x\n".repeat(5) + label), &big), 2 * each + 1);
    }

    #[test]
    fn names() {
        let n = pxe_names([0x52, 0x54, 0, 0x12, 0x34, 0x56], [10, 0, 2, 15]);
        assert_eq!(n[0], "01-52-54-00-12-34-56");
        assert_eq!(&n[1..3], ["0A00020F", "0A00020"]);
        assert_eq!(n[8], "0");
        assert_eq!(n[9], "default");
    }
}
