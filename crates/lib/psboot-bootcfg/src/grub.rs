//! The Linux entries of a GRUB configuration: menuentry (in submenus too) with linux and initrd, set and
//! `name=value`, probe --fs-uuid, search --fs-uuid, variables and GRUB's quoting. Of an `if`, the commands of its
//! first branch are read and those of `elif` and `else` skipped, without testing the condition. Everything else is
//! skipped: `source` and `configfile` are not followed, a menuentry on one line is no entry, and the device of a
//! path, `(hd0,gpt3)/vmlinuz`, is dropped.
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Default, PartialEq)]
pub struct Entry {
    pub title: String,
    pub kernel: String,
    pub initrd: Vec<String>,
    pub options: String,
    /// The file system its files are on, when a `search --fs-uuid` in it sets GRUB's root to one: its UUID.
    pub device: Option<String>,
    /// How GRUB's `default` names it: the submenus it is in, then itself.
    place: Vec<Name>,
}

/// What GRUB knows an item of a menu by: its number there, from 0, its title and its `--id`.
#[derive(Clone, Debug, Default, PartialEq)]
struct Name {
    n: usize,
    title: String,
    id: Option<String>,
}

impl Name {
    /// Of the menuentry or submenu `w`.
    fn of(w: &[String], n: usize) -> Name {
        let id = w.iter().position(|a| a == "--id").and_then(|i| w.get(i + 1));
        let id = id.map(String::as_str).or_else(|| w.iter().find_map(|a| a.strip_prefix("--id=")));
        Name { n, title: w.get(1).filter(|t| *t != "{").cloned().unwrap_or_default(), id: id.map(String::from) }
    }

    fn is(&self, want: &str) -> bool {
        match want.parse::<usize>() {
            Ok(n) => self.n == n,
            Err(_) => self.title == want || self.id.as_deref() == Some(want),
        }
    }
}

impl Entry {
    /// Whether GRUB's `default` of `want` is this entry, `a>b` being b in the submenu a, or in a submenu that is.
    pub fn is(&self, want: &str) -> bool {
        // In a title a `>` is `>>`.
        let mut parts = vec![String::new()];
        let mut c = want.chars().peekable();
        while let Some(x) = c.next() {
            if x == '>' && c.next_if_eq(&'>').is_none() {
                parts.push(String::new());
            } else if let Some(p) = parts.last_mut() {
                p.push(x);
            }
        }
        parts.len() <= self.place.len() && self.place.iter().zip(&parts).all(|(n, p)| n.is(p))
    }
}

/// Where a root has GRUB's directory, with its `grub.cfg` and `grubenv`: in its /boot, or at the top of a /boot of its
/// own.
pub const DIRS: [&str; 4] = ["boot/grub2", "grub2", "boot/grub", "grub"];

/// The path on the ESP of a file of [`DIRS`] that is a link to it by where the ESP is mounted, as EL 8's grubenv with
/// UEFI: `../efi/EFI/redhat/grubenv`.
pub fn on_esp(link: &str) -> Option<&str> {
    let path = ["../efi/", "/boot/efi/"].iter().find_map(|efi| link.strip_prefix(efi))?;
    (!path.split('/').any(|part| part == "..")).then_some(path)
}

/// The most of a `grub.cfg` or `grubenv` that is read.
pub const MAX: u64 = 1 << 20;

/// The variables of a grubenv's `text`.
pub fn env(text: &str) -> Vec<(String, String)> {
    let vars = text.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('='));
    vars.map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The variables of a root's grubenv, the first of [`DIRS`]; None without one. `read` as for [`bls_default`].
pub fn grubenv<E>(read: impl Fn(&str) -> Result<Option<String>, E>) -> Result<Option<Vec<(String, String)>>, E> {
    for d in DIRS {
        if let Some(text) = read(&format!("{d}/grubenv"))? {
            return Ok(Some(env(&text)));
        }
    }
    Ok(None)
}

/// What `cfg` sets `default` to with the grubenv's variables `env`; None where it does not. One set under a condition
/// is none, as no condition is tested, but for the one grub-mkconfig sets where there is no entry for one boot
/// (`next_entry`), which GRUB takes out of the grubenv as it boots it.
pub fn default(cfg: &str, env: &[(String, String)]) -> Option<String> {
    let vars: BTreeMap<String, String> = env.iter().cloned().collect();
    let (mut set, mut room) = (None, VALUES_MAX);
    // The open ifs: whether the branch read is for next_entry, and whether it is run; and how many of them are not.
    let (mut ifs, mut skipping): (Vec<(bool, bool)>, usize) = (vec![], 0);
    let mut depth = 0usize;
    for line in cfg.lines().map(str::trim) {
        let (cmd, rest) = line.split_once([' ', '\t', ';']).unwrap_or((line, ""));
        match cmd {
            "if" if line.rsplit([' ', '\t', ';']).next() != Some("fi") => {
                ifs.push((rest.contains("next_entry"), false));
                skipping += 1;
            }
            "elif" | "else" => {
                if let Some((next, run)) = ifs.last_mut() {
                    skipping -= usize::from(!*run);
                    *run = *next && cmd == "else";
                    *next = cmd == "elif" && rest.contains("next_entry");
                    skipping += usize::from(!*run);
                }
            }
            "fi" => skipping -= usize::from(ifs.pop().is_some_and(|(_, run)| !run)),
            "}" => depth = depth.saturating_sub(1),
            _ if line.ends_with('{') => depth += 1,
            _ => {}
        }
        let a = if cmd == "set" { rest.trim_start() } else { line };
        if skipping > 0 || depth > 0 || !a.starts_with("default=") || a.contains("next_entry") {
            continue;
        }
        let Some(w) = words(a, &vars, &mut room) else { break };
        set = w.first().and_then(|w| w.split_once('=')).map(|(_, v)| v.into());
    }
    set
}

/// The entry GRUB boots of a root's Boot Loader Specification entries, by its id, its title or its number, where its
/// configuration shows them (`blscfg`), or as a grubenv without a grub.cfg beside it has it saved. None where GRUB names
/// none, or its first. `read` gives the text of a file of the root, None where it is not there.
pub fn bls_default<E>(read: impl Fn(&str) -> Result<Option<String>, E>) -> Result<Option<String>, E> {
    let named = |v: &String| !v.is_empty() && v != "0";
    let mut alone = None;
    for d in DIRS {
        let cfg = read(&format!("{d}/grub.cfg"))?;
        let env = read(&format!("{d}/grubenv"))?.map(|t| env(&t)).unwrap_or_default();
        match cfg {
            Some(c) if c.lines().any(|l| l.split_whitespace().next() == Some("blscfg")) => {
                return Ok(default(&c, &env).filter(named));
            }
            Some(_) => {}
            None => alone = alone.or_else(|| env.into_iter().find(|(k, _)| k == "saved_entry").map(|(_, v)| v)),
        }
    }
    Ok(alone.filter(named))
}

/// The most bytes that variables' values, and the names of the submenus entries are in, add to one configuration: lines
/// of `set a=$a$a` double a value each.
const VALUES_MAX: usize = 1 << 20;

/// Its words as GRUB splits them: quotes, `\`, `$name` and `${name}` (a value is not split again, and an empty
/// one outside quotes is no word); a `#` starting a word starts a comment. `room` is what values may still add; None
/// when they add more.
fn words(line: &str, vars: &BTreeMap<String, String>, room: &mut usize) -> Option<Vec<String>> {
    let mut out = vec![];
    let mut w = String::new();
    let mut started = false;
    let mut c = line.chars().peekable();
    let mut var = |c: &mut core::iter::Peekable<core::str::Chars>, w: &mut String| -> Option<()> {
        let mut name = String::new();
        if c.peek() == Some(&'{') {
            c.next();
            for x in c.by_ref() {
                if x == '}' {
                    break;
                }
                name.push(x);
            }
        } else {
            while let Some(&x) = c.peek().filter(|x| x.is_ascii_alphanumeric() || **x == '_') {
                name.push(x);
                c.next();
            }
        }
        let value = vars.get(&name).map_or("", String::as_str);
        *room = room.checked_sub(value.len())?;
        w.push_str(value);
        Some(())
    };
    while let Some(x) = c.next() {
        match x {
            ' ' | '\t' => {
                if started {
                    out.push(core::mem::take(&mut w));
                }
                started = false;
                continue;
            }
            '#' if !started => break,
            '\\' => w.extend(c.next()),
            '\'' => {
                for x in c.by_ref() {
                    if x == '\'' {
                        break;
                    }
                    w.push(x);
                }
            }
            '"' => {
                while let Some(x) = c.next() {
                    match x {
                        '"' => break,
                        '\\' if matches!(c.peek(), Some('"' | '\\' | '$')) => w.extend(c.next()),
                        '$' => var(&mut c, &mut w)?,
                        x => w.push(x),
                    }
                }
            }
            '$' => {
                var(&mut c, &mut w)?;
                if !started && w.is_empty() {
                    continue;
                }
            }
            x => w.push(x),
        }
        started = true;
    }
    if started {
        out.push(w);
    }
    Some(out)
}

/// The kernel's command line of `words`: a word with a space in double quotes, after the `=` of `key=value`, so that
/// the kernel reads it as one argument.
fn cmdline(words: &[String]) -> String {
    let quoted = |w: &String| match (w.contains(' '), w.split_once('=')) {
        (false, _) => w.clone(),
        (true, Some((k, v))) if !k.contains(' ') => format!("{k}=\"{v}\""),
        (true, _) => format!("\"{w}\""),
    };
    words.iter().map(quoted).collect::<Vec<_>>().join(" ")
}

/// A path without GRUB's device, `($root)/casper/vmlinuz` as `/casper/vmlinuz`.
fn path(p: &str) -> String {
    match p.strip_prefix('(').and_then(|r| r.split_once(')')) {
        Some((_, rest)) => rest.to_string(),
        None => p.to_string(),
    }
}

/// The UUID a `search --fs-uuid` sets GRUB's root to; `--set` alone names root.
fn searched(w: &[String]) -> Option<String> {
    if !w.iter().any(|a| a == "--fs-uuid" || a == "-u") {
        return None;
    }
    let set = w.iter().position(|a| a == "--set" || a.starts_with("--set="))?;
    let var = match w[set].strip_prefix("--set=") {
        Some(v) => v,
        // `--set <variable> <UUID>`, else `--set <UUID>`.
        None => w.get(set + 1).filter(|v| !v.starts_with('-') && set + 2 < w.len()).map_or("root", String::as_str),
    };
    let uuid = w[1..].iter().rfind(|a| !a.starts_with('-'))?;
    (var == "root").then(|| uuid.clone())
}

/// The variable and value of `name=value`, a command that sets it as `set` does.
fn assigned(cmd: &str) -> Option<(&str, &str)> {
    let name = |k: &str| !k.is_empty() && k.chars().all(|x| x.is_ascii_alphanumeric() || x == '_');
    cmd.split_once('=').filter(|(k, _)| name(k))
}

/// The entries in order; `vars` are set beforehand (iso_path), `uuid` is what `probe --fs-uuid` finds. Reading
/// ends where what is copied comes to more than [`VALUES_MAX`].
pub fn entries(cfg: &str, vars: &[(&str, &str)], uuid: &str) -> Vec<Entry> {
    let mut vars: BTreeMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let mut room = VALUES_MAX;
    let mut list = vec![];
    let mut entry: Option<Entry> = None;
    vars.entry("menuentry_id_option".into()).or_insert_with(|| "--id".into());
    // How many items the menu has so far; and the open submenus, inner last: the depth of each, its name, and how
    // many the menu it is in has.
    let mut items = 0;
    let mut subs: Vec<(i32, Name, usize)> = vec![];
    // The menuentry's depth of braces, and how deep they are now.
    let (mut at, mut depth) = (0, 0i32);
    // The open ifs, inner last: whether a branch after the first is being read; and how many of them are in one.
    let (mut ifs, mut skipping): (Vec<bool>, usize) = (vec![], 0);
    for line in cfg.lines() {
        let Some(w) = words(line.trim(), &vars, &mut room) else { break };
        let Some(cmd) = w.first() else { continue };
        match cmd.as_str() {
            // One on a single line, `if ...; then insmod xzio; fi`, is skipped whole.
            "if" if w.last().is_none_or(|l| l != "fi") => ifs.push(false),
            "elif" | "else" => {
                if let Some(later) = ifs.last_mut() {
                    skipping += usize::from(!core::mem::replace(later, true));
                }
            }
            "fi" => skipping -= usize::from(ifs.pop() == Some(true)),
            _ => {}
        }
        if skipping > 0 {
            continue;
        }
        let opens = w.last().is_some_and(|l| l == "{");
        // One on a single line, `menuentry "Shell" { chainloader ... }`, has no Linux.
        if w.len() > 1 && w.last().is_some_and(|l| l == "}") {
            items += usize::from(entry.is_none() && matches!(cmd.as_str(), "menuentry" | "submenu"));
            continue;
        }
        match cmd.as_str() {
            "menuentry" if entry.is_none() => {
                let name = Name::of(&w, items);
                items += 1;
                // Every entry has a copy of the names of the submenus around it.
                let size = |n: &Name| size_of::<Name>() + n.title.len() + n.id.as_ref().map_or(0, String::len);
                let Some(left) = room.checked_sub(subs.iter().map(|s| size(&s.1)).sum()) else { break };
                room = left;
                let place: Vec<Name> = subs.iter().map(|s| &s.1).chain([&name]).cloned().collect();
                entry = Some(Entry { title: name.title, place, ..Default::default() });
                at = depth;
            }
            "submenu" if entry.is_none() => {
                subs.push((depth, Name::of(&w, items), items + 1));
                items = 0;
            }
            "}" => {
                depth -= 1;
                if depth == at
                    && let Some(e) = entry.take().filter(|e| !e.kernel.is_empty())
                {
                    list.push(e);
                }
                if let Some((.., n)) = subs.pop_if(|s| s.0 == depth) {
                    items = n;
                }
                continue;
            }
            "set" => {
                for a in &w[1..] {
                    if let Some((k, v)) = a.split_once('=') {
                        vars.insert(k.into(), v.into());
                    }
                }
            }
            "probe" if w.iter().any(|a| a == "--fs-uuid") => {
                let set = w.iter().position(|a| a == "--set").and_then(|i| w.get(i + 1)).map(String::as_str);
                let set = set.or(w.iter().find_map(|a| a.strip_prefix("--set=")));
                if let Some(k) = set {
                    vars.insert(k.into(), uuid.into());
                }
            }
            "search" => {
                if let (Some(e), Some(d)) = (&mut entry, searched(&w)) {
                    e.device = Some(d);
                }
            }
            "linux" | "linuxefi" | "linux16" => {
                if let (Some(e), Some(k)) = (&mut entry, w.get(1)) {
                    e.kernel = path(k);
                    e.options = cmdline(&w[2..]);
                }
            }
            "initrd" | "initrdefi" | "initrd16" => {
                if let Some(e) = &mut entry {
                    e.initrd = w[1..].iter().map(|i| path(i)).collect();
                }
            }
            c => {
                if let Some((k, v)) = assigned(c) {
                    vars.insert(k.into(), v.into());
                }
            }
        }
        if opens {
            depth += 1;
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_to_the_esp() {
        assert_eq!(on_esp("../efi/EFI/redhat/grubenv"), Some("EFI/redhat/grubenv"));
        assert_eq!(on_esp("/boot/efi/EFI/rocky/grubenv"), Some("EFI/rocky/grubenv"));
        assert_eq!([on_esp("../efi/../grubenv"), on_esp("../grub/grubenv"), on_esp("/efi/x")], [None; 3]);
    }

    fn words(line: &str, vars: &BTreeMap<String, String>) -> Vec<String> {
        super::words(line, vars, &mut VALUES_MAX.clone()).unwrap()
    }

    #[test]
    fn quoting() {
        let v: BTreeMap<String, String> = [("iso_path".into(), "/iso/a b.iso".into())].into();
        assert_eq!(
            words(r#"linux /k a="${iso_path}" b=$iso_path 'c $x' d\ e # no"#, &v),
            ["linux", "/k", "a=/iso/a b.iso", "b=/iso/a b.iso", "c $x", "d e"]
        );
        assert_eq!(words(r#"initrd $none /i ${none} "$none" x$none"#, &v), ["initrd", "/i", "", "x"]);
        let w = words(r#"linux /k a="${iso_path}" 'c d' e"#, &v);
        assert_eq!(cmdline(&w[2..]), r#"a="/iso/a b.iso" "c d" e"#);
    }

    #[test]
    fn loopback() {
        // Arch's, cut down.
        let arch = r#"search --no-floppy --set=archiso_img_dev --file "${iso_path}"
probe --set archiso_img_dev_uuid --fs-uuid "${archiso_img_dev}"
if [ "${grub_platform}" == "efi" ]; then
    menuentry "UEFI Shell" { chainloader /shellx64.efi }
fi
menuentry "Arch Linux install medium (x86_64, UEFI)" --class arch --id 'archlinux' {
    set gfxpayload=keep
    linux /arch/boot/x86_64/vmlinuz-linux archisobasedir=arch img_dev=UUID=${archiso_img_dev_uuid} img_loop="${iso_path}"
    initrd /arch/boot/x86_64/initramfs-linux.img
}
submenu 'More' {
    menuentry 'Ubuntu' {
        linux ($root)/casper/vmlinuz iso-scan/filename=${iso_path} --- quiet
        initrd ($root)/casper/initrd (loop)/casper/extra
    }
}
"#;
        let e = entries(arch, &[("iso_path", "/isos/arch.iso")], "1234-ABCD");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].title, "Arch Linux install medium (x86_64, UEFI)");
        assert_eq!(e[0].kernel, "/arch/boot/x86_64/vmlinuz-linux");
        assert_eq!(e[0].options, "archisobasedir=arch img_dev=UUID=1234-ABCD img_loop=/isos/arch.iso");
        assert_eq!(e[0].initrd, ["/arch/boot/x86_64/initramfs-linux.img"]);
        assert_eq!(e[1].options, "iso-scan/filename=/isos/arch.iso --- quiet");
        assert_eq!(e[1].initrd, ["/casper/initrd", "/casper/extra"]);
        assert_eq!((&e[0].device, &e[1].device), (&None, &None));
    }

    #[test]
    fn grub_mkconfig() {
        // Debian's and Ubuntu's, cut down: the header's search is not an entry's.
        let cfg =
            "if loadfont unicode ; then\n  set gfxmode=auto\nelse\n  search --no-floppy --fs-uuid --set=root 0000\nfi
if [ \"${recordfail}\" != 1 ]; then\n  set vt_handoff=vt.handoff=7\nfi
menuentry 'Debian GNU/Linux' --class debian $menuentry_id_option 'gnulinux-simple-aaaa' {
\tload_video
\tif [ x$grub_platform = xxen ]; then insmod xzio; insmod lzopio; fi
\tif [ x$feature_platform_search_hint = xy ]; then
\t  search --no-floppy --fs-uuid --set=root --hint-bios=hd0,gpt2 --hint-efi=hd0,gpt2  aaaa
\telse
\t  search --no-floppy --fs-uuid --set=root aaaa
\tfi
\techo\t'Loading Linux 6.1.0-18-amd64 ...'
\tlinux\t/boot/vmlinuz-6.1.0-18-amd64 root=UUID=aaaa ro  quiet $vt_handoff
\tinitrd\t/boot/initrd.img-6.1.0-18-amd64
}
submenu 'Advanced options for Debian GNU/Linux' $menuentry_id_option 'gnulinux-advanced-aaaa' {
\tmenuentry 'Debian GNU/Linux, with Linux 6.1.0-18-amd64 (recovery mode)' --class debian {
\t\tsearch --no-floppy --fs-uuid --set root aaaa
\t\tlinux16\t/boot/vmlinuz-6.1.0-18-amd64 root=UUID=aaaa ro single
\t\tinitrd16\t/boot/initrd.img-6.1.0-18-amd64
\t}
}
menuentry 'Ubuntu 24.04 (on /dev/sda5)' --class ubuntu {
\tsearch --no-floppy --fs-uuid --set bbbb
\tlinux /boot/vmlinuz-6.8.0-31-generic root=UUID=bbbb ro
\tinitrd /boot/initrd.img-6.8.0-31-generic
}
menuentry 'Windows' {\n\tsearch --fs-uuid --set=root cccc\n\tchainloader /EFI/Microsoft/Boot/bootmgfw.efi\n}
";
        let e = entries(cfg, &[], "aaaa");
        let got: Vec<_> = e.iter().map(|e| (e.title.as_str(), e.options.as_str(), e.device.as_deref())).collect();
        assert_eq!(
            got,
            [
                ("Debian GNU/Linux", "root=UUID=aaaa ro quiet vt.handoff=7", Some("aaaa")),
                (
                    "Debian GNU/Linux, with Linux 6.1.0-18-amd64 (recovery mode)",
                    "root=UUID=aaaa ro single",
                    Some("aaaa")
                ),
                ("Ubuntu 24.04 (on /dev/sda5)", "root=UUID=bbbb ro", Some("bbbb")),
            ]
        );
        assert_eq!(
            (e[1].kernel.as_str(), &e[1].initrd[..]),
            ("/boot/vmlinuz-6.1.0-18-amd64", &["/boot/initrd.img-6.1.0-18-amd64".to_string()][..])
        );
        // A search for another variable, or for a file, names no file system of the entry.
        let other = "menuentry a {\n search --fs-uuid --set=dev dddd\n search --file --set=root /x\n linux /k\n}\n";
        assert_eq!(entries(other, &[], "")[0].device, None);
    }

    #[test]
    fn the_names_of_an_entry() {
        let cfg = "menuentry 'Shell' { chainloader /shell.efi }
menuentry 'Debian' --class debian $menuentry_id_option 'simple' {\n\tlinux /a\n}
submenu 'Advanced > all' $menuentry_id_option 'advanced' {
\tmenuentry 'Debian, 6.1' --class debian --id=k61 {\n\t\tlinux /b\n\t}
\tsubmenu 'Old' {\n\t\tmenuentry '5.10' {\n\t\t\tlinux /c\n\t\t}\n\t}
}
menuentry 'Windows' --id win {\n\tchainloader /w.efi\n}
menuentry 'Last' {\n\tlinux /d\n}
";
        let all = entries(cfg, &[], "");
        let at = |want: &str| all.iter().find(|e| e.is(want)).map(|e| e.kernel.as_str());
        for (want, kernel) in [
            ("simple", "/a"),
            ("Debian", "/a"),
            ("1", "/a"),
            ("advanced>k61", "/b"),
            ("Advanced >> all>Debian, 6.1", "/b"),
            ("2>0", "/b"),
            ("advanced", "/b"),
            ("2>1>0", "/c"),
            ("advanced>Old>5.10", "/c"),
            ("4", "/d"),
        ] {
            assert_eq!(at(want), Some(kernel), "{want}");
        }
        // One without Linux, one that needs its submenu named, none.
        assert_eq!(["win", "0", "3", "k61", "advanced>k62", "4>0", ""].map(at), [None; 7]);
    }

    #[test]
    fn the_default_set() {
        let env = env("# GRUB Environment Block\nsaved_entry=old\nnext_entry=once\n####");
        let of = |cfg: &str| default(cfg, &env);
        // grub-mkconfig's, with GRUB_DEFAULT=saved and with 0; and what greenboot sets once it gave up.
        let header = |value: &str| {
            "if [ -s $prefix/grubenv ]; then\n  load_env\nfi\nif [ \"${next_entry}\" ] ; then\n   \
                 set default=\"${next_entry}\"\n   set next_entry=\nelse\n   set default=\"VALUE\"\nfi\n\
                 if [ -n \"${boot_counter}\" ]; then\n  if [ \"${boot_counter}\" = \"0\" ]; then\n    \
                 set default=1\n  fi\nfi\nmenuentry a {\n  set default=5\n}\n"
                .replace("VALUE", value)
        };
        assert_eq!(of(&header("${saved_entry}")).as_deref(), Some("old"));
        assert_eq!(of(&header("0")).as_deref(), Some("0"));
        assert_eq!(default(&header("${saved_entry}"), &[]).as_deref(), Some(""));
        // With GRUB_BUTTON_CMOS_ADDRESS.
        let button = "if cmostest 1:2 ; then\n set default=3\nelif [ \"${next_entry}\" ] ; then\n \
            set default=\"${next_entry}\"\nelse\n set default=\"${saved_entry}\"\nfi\n";
        assert_eq!(of(button).as_deref(), Some("old"));
        // By hand: the last, and none under another condition.
        assert_eq!(of("set default=0\ndefault='a b'\n").as_deref(), Some("a b"));
        assert_eq!(of("if x; then\n set default=$saved_entry\nelse\n set default=2\nfi\n"), None);
        assert_eq!(of("fi\nif x; then\nelif y; then\nfi\nset default=2\n").as_deref(), Some("2"));
        assert_eq!([of("set timeout=5\n"), of("if a; then set default=1; fi\n")], [None, None]);
        let efi = "set default=0\nif test \"$grub_platform\" = efi\nthen\n set default=5\nfi\n";
        assert_eq!(of(efi).as_deref(), Some("0"));
    }

    /// bootupd's static configuration with greenboot's part, cut down: the rollback is the default only once the tries
    /// are used up, which psboot does not tell.
    #[test]
    fn greenboot_with_bootupds_configuration() {
        let greenboot = r#"insmod increment
if [ -n "${boot_counter}" -a "${boot_success}" = "0" ]; then
  if  [ "${boot_counter}" = "0" -o "${boot_counter}" = "-1" ]; then
    set default=1
    set boot_counter=-1
  else
    decrement boot_counter
  fi
  save_env boot_counter
fi
set boot_success=0
save_env boot_success
"#;
        let cfg = |greenboot: &str| {
            let pre = r#"if [ -d (md/md-boot)/grub2 ]; then
  set boot=md/md-boot
else
  if [ -n "${BOOT_UUID}" ]; then
    search --fs-uuid "${BOOT_UUID}" --set boot --no-floppy
  else
    search --label boot --set boot --no-floppy
  fi
fi
set root=$boot
if [ -f ${config_directory}/grubenv ]; then
  load_env -f ${config_directory}/grubenv
elif [ -s $prefix/grubenv ]; then
  load_env
fi
menuentry_id_option="--id"
function load_video {
  insmod all_video
}
set timeout=1
"#;
            format!("{pre}{greenboot}blscfg\n")
        };
        for env in ["", "boot_success=1\n", "saved_entry=ostree-2\n", "boot_counter=2\nboot_success=0\n"] {
            for cfg in [cfg(""), cfg(greenboot)] {
                let read = |p: &str| {
                    Ok::<_, ()>(match p {
                        "grub2/grub.cfg" => Some(cfg.clone()),
                        "grub2/grubenv" => Some(env.to_string()),
                        _ => None,
                    })
                };
                assert_eq!(bls_default(read), Ok(None), "{env}");
            }
        }
    }

    #[test]
    fn the_default_of_bls_entries() {
        let of = |files: &[(&str, &str)]| {
            let read = |p: &str| Ok::<_, ()>(files.iter().find(|f| f.0 == p).map(|f| f.1.to_string()));
            bls_default(read).unwrap()
        };
        let env = ("grub2/grubenv", "saved_entry=f-1\n");
        let saved = Some("f-1".to_string());
        assert_eq!(of(&[("grub2/grub.cfg", "set default=\"${saved_entry}\"\nblscfg\n"), env]), saved);
        // One that sets none, as GRUB has it: its first, whatever is saved.
        assert_eq!(of(&[("grub2/grub.cfg", "insmod blscfg\nblscfg\n"), env]), None);
        assert_eq!(of(&[env]), saved);
        assert_eq!(of(&[("grub2/grub.cfg", "set default=2\nblscfg\n"), env]), Some("2".into()));
        // Its first; a menu of its own, not these entries; nothing.
        assert_eq!(of(&[("grub2/grub.cfg", "set default=0\nblscfg\n"), env]), None);
        assert_eq!(of(&[("grub2/grub.cfg", "set default=\"${saved_entry}\"\n"), env]), None);
        assert_eq!(of(&[]), None);
        assert_eq!(bls_default(|_| Err::<Option<String>, _>(())), Err(()));
    }

    #[test]
    fn values_without_end() {
        let entry = |t: &str| format!("menuentry {t} {{\n linux /k\n}}\n");
        let titles = |cfg: &str| entries(cfg, &[], "").into_iter().map(|e| e.title).collect::<Vec<_>>();
        for double in ["set a=$a$a\n", "a=\"${a}$a\"\n"] {
            for lines in [24, 64] {
                let cfg = entry("b") + "set a=xxxxxxxxxxxxxxxx\n" + &double.repeat(lines) + &entry("c");
                assert_eq!(titles(&cfg), ["b"], "{lines} of {double}");
            }
        }
        // One long line, and a value of some length that many lines name.
        let set = format!("set a={}\n", "x".repeat(64 << 10));
        assert_eq!(titles(&(entry("b") + &set + &"$a".repeat(1000) + "\n" + &entry("c"))), ["b"]);
        assert_eq!(titles(&(entry("b") + &set + &"echo $a\n".repeat(1000) + &entry("c"))), ["b"]);
        assert_eq!(titles(&(entry("b") + &set + &"echo $a\n".repeat(10) + &entry("c"))), ["b", "c"]);
    }

    #[test]
    fn a_default_without_end() {
        let env = [("a".to_string(), "x".repeat(64 << 10))];
        let of = |lines: usize| default(&("set default=b\n".to_string() + &"set default=$a\n".repeat(lines)), &env);
        assert_eq!(of(15).map(|d| d.len()), Some(64 << 10));
        // The time is that of the values it takes, not of the lines.
        assert!(of(1 << 16).is_some());
    }

    #[test]
    fn submenus_without_end() {
        let size = |e: &Entry| e.place.iter().map(|n| size_of::<Name>() + n.title.len()).sum::<usize>();
        let deep = "submenu s {\nmenuentry a {\nlinux /k\n}\n".repeat(8000);
        let long = format!("submenu {} {{\n", "s".repeat(64 << 10)) + &"menuentry a {\nlinux /k\n}\n".repeat(1000);
        for cfg in [deep, long] {
            let e = entries(&cfg, &[], "");
            assert!(e.len() > 10 && e.iter().map(size).sum::<usize>() < 2 * VALUES_MAX, "{}", e.len());
        }
    }

    #[test]
    fn assignment() {
        let cfg = "initrd_img=\"/boot/initrd.img\"\nmenuentry a {\n opts='ro quiet'\n linux /k $opts x=1\n initrd $initrd_img\n}\n";
        let e = &entries(cfg, &[], "")[0];
        assert_eq!((e.options.as_str(), &e.initrd[..]), ("\"ro quiet\" x=1", &["/boot/initrd.img".to_string()][..]));
    }

    #[test]
    fn first_branch() {
        let cfg = "if [ \"${grub_platform}\" == \"efi\" ]; then\n set con=efifb\nelif true; then\n set con=vga\n\
            else\n set con=serial\n if a; then\n  set con=x\n fi\n menuentry b {\n  linux /b\n }\nfi
if a; then set con=y; fi
menuentry a {\n if b; then\n  search --fs-uuid --set=root aaaa\n else\n  search --fs-uuid --set=root bbbb\n fi
 linux /a console=$con\n}\n";
        let e = entries(cfg, &[], "");
        let got: Vec<_> = e.iter().map(|e| (e.title.as_str(), e.options.as_str(), e.device.as_deref())).collect();
        assert_eq!(got, [("a", "console=efifb", Some("aaaa"))]);
        // An if with several later branches, one inside a later branch, and more fi than if.
        let entry = |t: &str| format!("menuentry {t} {{\n linux /k\n}}\n");
        let nested = "if a\nelif b\nelse\nif c\nelse\nfi\n".to_string() + &entry("no") + "fi\n" + &entry("b") + "fi\n";
        let e = entries(&(nested + &entry("c")), &[], "");
        assert_eq!(e.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["b", "c"]);
    }
}
