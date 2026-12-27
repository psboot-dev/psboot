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
}

/// The most bytes that variables' values add to one configuration: lines of `set a=$a$a` double a value each.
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
/// ends where the variables' values come to more than [`VALUES_MAX`].
pub fn entries(cfg: &str, vars: &[(&str, &str)], uuid: &str) -> Vec<Entry> {
    let mut vars: BTreeMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let mut room = VALUES_MAX;
    let mut list = vec![];
    let mut entry: Option<Entry> = None;
    // The menuentry's depth of braces, and how deep they are now.
    let (mut at, mut depth) = (0, 0);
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
            continue;
        }
        match cmd.as_str() {
            "menuentry" if entry.is_none() => {
                let title = w.get(1).filter(|t| *t != "{").cloned().unwrap_or_default();
                entry = Some(Entry { title, ..Default::default() });
                at = depth;
            }
            "}" => {
                depth -= 1;
                if depth == at
                    && let Some(e) = entry.take().filter(|e| !e.kernel.is_empty())
                {
                    list.push(e);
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
