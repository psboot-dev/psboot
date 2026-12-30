//! The entries of a Limine configuration, `limine.conf`, as Limine 12 has them on UEFI: its macros, `if_fw_type` and
//! `if_arch`, directories and `default_entry`. A file's BLAKE2B hash is dropped, not checked; `remember_last_entry` and
//! `global_dtb` are not read.
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Where Limine has its configuration, on the partition it starts from or a /boot of a root's: beside itself first.
pub const PATHS: [&str; 4] = ["EFI/limine/limine.conf", "EFI/BOOT/limine.conf", "limine/limine.conf", "limine.conf"];

/// The protocols, as [`Entry::protocol`] has them, of kernels that Limine boots and psboot does not.
pub const KERNELS: &[&str] =
    if cfg!(target_arch = "x86_64") { &["limine", "multiboot1", "multiboot2"] } else { &["limine"] };

/// Where a Limine that reads the configuration at `conf`, one of [`PATHS`], may be: beside it, else, for one that is
/// beside none, where it is installed by hand and by tools.
pub fn programs(conf: &str) -> Vec<String> {
    let arch = match ARCH {
        "x86-64" => "x64",
        "aarch64" => "aa64",
        _ => return vec![],
    };
    let dirs = match conf.rsplit_once('/') {
        Some((dir, _)) if dir.starts_with("EFI/") => vec![dir],
        _ => vec!["EFI/limine", "EFI/arch-limine", "EFI/BOOT"],
    };
    let of = |dir: &str| [format!("{dir}/limine_{arch}.efi"), format!("{dir}/BOOT{arch}.efi")];
    dirs.into_iter().flat_map(of).collect()
}

/// Whether Limine takes `at` as LoaderEntryOneShot, of 255 ASCII characters at most.
pub fn takes(at: &str) -> bool {
    at.is_ascii() && at.len() < 256
}

/// The most of a configuration that is read, its macros expanded or not, and the most that the names of directories take
/// in the titles and ids of what is in them.
pub const MAX: u64 = 1 << 20;
const COPIES_MAX: usize = 1 << 20;
/// The most of an id, as Limine cuts it.
const ID_MAX: usize = 232;

/// This machine's architecture as Limine names it.
const ARCH: &str = if cfg!(target_arch = "x86_64") {
    "x86-64"
} else if cfg!(target_arch = "x86") {
    "ia-32"
} else {
    // Those it knows besides are named as Rust names them; it runs on no other.
    match () {
        _ if cfg!(target_arch = "aarch64") => "aarch64",
        _ if cfg!(target_arch = "riscv64") => "riscv64",
        _ if cfg!(target_arch = "loongarch64") => "loongarch64",
        _ => "",
    }
};

/// A file that an entry names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct File {
    /// Where it is when not on the configuration's own partition: a GUID or file system's UUID, or as it is written
    /// (`hdd(1:2)`), which is no UUID.
    pub device: Option<String>,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// After the names of the directories it is in.
    pub title: String,
    /// The one Limine gives the Boot Loader Interface, lowercase.
    pub id: String,
    /// What names it to Limine itself, as LoaderEntryOneShot: its path, never the id of another.
    pub at: String,
    /// `linux`, `efi` (by any of its names), `limine`, …
    pub protocol: String,
    pub path: File,
    pub modules: Vec<File>,
    pub cmdline: String,
    pub dtb: Option<File>,
    /// It boots when nothing is picked: of a directory that is to, the first entry.
    pub default: bool,
}

/// `text` without its macros' definitions, with their values in place of them; None where one is not closed or they make
/// it longer than [`MAX`].
fn expanded(text: &str) -> Option<String> {
    let mut macros: BTreeMap<&str, &str> = [("ARCH", ARCH), ("LOADER_ARCH", ARCH), ("FW_TYPE", "UEFI")].into();
    let defined = |line: &'_ str| line.starts_with("${") && line.split_once('}').is_some_and(|l| l.1.starts_with('='));
    for l in text.lines().map(str::trim).filter(|l| defined(l)) {
        macros.extend(l[2..].split_once("}="));
    }
    let mut out = String::new();
    for l in text.lines().map(str::trim).filter(|l| !defined(l)) {
        let mut rest = l;
        while let Some((before, after)) = rest.split_once("${") {
            let (name, after) = after.split_once('}')?;
            out += before;
            out += macros.get(name).unwrap_or(&"");
            if out.len() as u64 > MAX {
                return None;
            }
            rest = after;
        }
        out += rest;
        out.push('\n');
    }
    (out.len() as u64 <= MAX).then_some(out)
}

/// The values of `key` among the options `body`.
fn values<'a>(body: &'a str, key: &str) -> impl Iterator<Item = &'a str> {
    let of = move |l: &'a str| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.trim());
    body.lines().filter_map(of)
}

/// The first value of the first of `keys` that is there.
fn value<'a>(body: &'a str, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| values(body, k).next())
}

/// `resource(argument):/path#hash`; a `$` before it, for what is to be decompressed, is left to who reads the file.
fn file(uri: &str) -> Option<File> {
    let (resource, rest) = uri.trim_start_matches('$').split_once('(')?;
    let (arg, path) = rest.split_once("):/")?;
    let is_hash = |h: &str| h.len() == 128 && h.bytes().all(|b| b.is_ascii_hexdigit());
    let path = match path.rsplit_once('#') {
        Some((path, hash)) => Some(path).filter(|_| is_hash(hash))?,
        None => path,
    };
    let device = match (resource, arg) {
        ("boot", "") => None,
        ("guid" | "uuid", id) => Some(id.into()),
        _ => Some(format!("{resource}({arg})")),
    };
    (!path.is_empty()).then(|| File { device, path: format!("/{path}") })
}

/// An item of the menu, an entry or a directory of them.
struct Item<'a> {
    name: &'a str,
    /// Its options, a line each.
    body: &'a str,
    parent: Option<usize>,
    /// It has others in it, and shows them.
    dir: bool,
    open: bool,
    /// Limine leaves it out here.
    hidden: bool,
}

/// The items of the configuration `text`, each directory before what is in it.
fn items(text: &str) -> Vec<Item<'_>> {
    // Where each item's line starts.
    let starts = |l: &&str| l.starts_with('/');
    let line_at = |l: &str| l.as_ptr() as usize - text.as_ptr() as usize;
    let at: Vec<usize> = text.lines().filter(starts).map(line_at).collect();
    let (mut v, mut above): (Vec<Item>, Vec<(usize, usize)>) = (vec![], vec![]);
    for (i, &from) in at.iter().enumerate() {
        let all = &text[from..at.get(i + 1).copied().unwrap_or(text.len())];
        let (line, body) = all.split_once('\n').unwrap_or((all, ""));
        let name = line.trim_start_matches('/');
        let depth = line.len() - name.len();
        while above.last().is_some_and(|(d, _)| *d >= depth) {
            above.pop();
        }
        let parent = above.last().map(|(_, i)| *i);
        if let Some(p) = parent {
            (v[p].dir, v[p].hidden) = (true, false);
        }
        above.push((depth, i));
        let is = |key, here: &str| value(body, &[key]).is_none_or(|v| v.eq_ignore_ascii_case(here));
        let has = |key| value(body, &[key]).is_none_or(|v| v.split_whitespace().any(|a| a.eq_ignore_ascii_case(ARCH)));
        let bios = value(body, &["protocol"]).is_some_and(|p| ["bios", "bios_chainload"].contains(&p));
        let hidden = bios || !is("if_fw_type", "UEFI") || !has("if_arch") || !has("if_loader_arch");
        let (open, name) = name.strip_prefix('+').map_or((false, name), |n| (true, n));
        v.push(Item { name: name.trim_start(), body, parent, dir: false, open, hidden });
    }
    v
}

/// The item that `default_entry` names, by its number among those shown or by its path.
fn default(items: &[Item], want: &str) -> Option<usize> {
    if want.bytes().all(|b| b.is_ascii_digit()) {
        let n = want.parse::<usize>().ok()?.checked_sub(1)?;
        let mut shown = vec![false; items.len()];
        for (i, item) in items.iter().enumerate() {
            shown[i] = !item.hidden && item.parent.is_none_or(|p| shown[p] && items[p].open);
        }
        return (0..items.len()).filter(|&i| shown[i]).nth(n);
    }
    let mut at = None;
    for (name, n) in components(want) {
        if at.is_some_and(|i: usize| !items[i].dir) {
            return None;
        }
        let is = |(_, item): &(usize, &Item)| item.parent == at && !item.hidden && item.name == name;
        at = Some(items.iter().enumerate().filter(is).nth(n)?.0);
    }
    at
}

/// The names in an entry's path, and which of several with one name each is (`#1` the second). A backslash is before a
/// `/`, `\` or `#` of a name.
fn components(path: &str) -> Vec<(String, usize)> {
    let mut v = vec![(String::new(), 0)];
    let mut rest = path.chars();
    while let Some(c) = rest.next() {
        let (name, n) = v.last_mut().unwrap();
        match c {
            '\\' => name.push(rest.next().unwrap_or('\\')),
            '/' if rest.as_str().is_empty() => {}
            '/' => v.push((String::new(), 0)),
            '#' => {
                let end = rest.as_str().find('/').unwrap_or(rest.as_str().len());
                match rest.as_str()[..end].parse() {
                    Ok(i) => (*n, rest) = (i, rest.as_str()[end..].chars()),
                    Err(_) => name.push('#'),
                }
            }
            c => name.push(c),
        }
    }
    v
}

/// The path that [`components`] takes apart, each name after a backslash, which no id has.
fn path_to<'a>(path: impl Iterator<Item = (&'a str, usize)>) -> String {
    let mut out = String::new();
    for (k, (name, n)) in path.enumerate() {
        out.push_str(if k > 0 { "/\\" } else { "\\" });
        for (i, c) in name.chars().enumerate() {
            if i > 0 && matches!(c, '\\' | '/' | '#') {
                out.push('\\');
            }
            out.push(c);
        }
        if n > 0 {
            out += &format!("#{n}");
        }
    }
    out
}

/// The entries of the configuration `text` that name a file, in its order.
pub fn entries(text: &str) -> Vec<Entry> {
    let Some(text) = expanded(text) else { return vec![] };
    let items = items(&text);
    let global = &text[..text.lines().take_while(|l| !l.starts_with('/')).map(|l| l.len() + 1).sum::<usize>()];
    let is_entry = |i: &usize| !items[*i].dir && !items[*i].hidden;
    let within = |mut i: usize, dir: usize| {
        while i != dir {
            let Some(p) = items[i].parent else { return false };
            i = p;
        }
        true
    };
    let want = default(&items, value(global, &["default_entry"]).unwrap_or("1"));
    let default = want.and_then(|d| (d..items.len()).take_while(|&i| within(i, d)).find(is_entry));

    // How many items of a name a directory has had, and entries an id.
    let mut names = BTreeMap::<(Option<usize>, &str), usize>::new();
    let mut ids = BTreeMap::<String, usize>::new();
    let mut nth = vec![0; items.len()];
    let (mut v, mut room) = (vec![], COPIES_MAX);
    for (i, item) in items.iter().enumerate().filter(|(_, item)| !item.hidden) {
        let n = names.entry((item.parent, item.name)).or_default();
        nth[i] = *n;
        *n += 1;
        if item.dir {
            continue;
        }
        let mut path: Vec<usize> = core::iter::successors(Some(i), |&i| items[i].parent).collect();
        path.reverse();
        let at = path_to(path.iter().map(|&i| (items[i].name, nth[i])));
        let len = path.iter().map(|&i| items[i].name.len() + 2).sum::<usize>();
        let Some(left) = room.checked_sub(len) else { break };
        room = left;
        let id = id(path.iter().map(|&i| (items[i].name, nth[i])));
        let same = ids.entry(id.clone()).or_default();
        *same += 1;
        let id = if *same == 1 { id } else { format!("{id}-{same}") };
        let Some(path_of) = value(item.body, &["path", "kernel_path", "image_path"]).and_then(file) else { continue };
        let protocol = match value(item.body, &["protocol"]).unwrap_or_default() {
            "uefi" | "efi_chainload" => "efi",
            "multiboot" => "multiboot1",
            p => p,
        };
        // One that is named wrongly is not to be missed at the start.
        let named = |key| values(item.body, key).map(file).collect::<Option<Vec<File>>>();
        let (Some(modules), Some(dtb)) = (named("module_path"), named("dtb_path")) else { continue };
        v.push(Entry {
            title: path.iter().map(|&i| items[i].name).collect::<Vec<_>>().join(", "),
            id,
            at,
            protocol: protocol.into(),
            path: path_of,
            modules,
            cmdline: value(item.body, &["kernel_cmdline", "cmdline"]).unwrap_or_default().to_string(),
            dtb: dtb.into_iter().next(),
            default: default == Some(i),
        });
    }
    v
}

/// The id of the entry whose directories and itself have these names, each the so-manieth with it there.
fn id<'a>(path: impl Iterator<Item = (&'a str, usize)>) -> String {
    let mut id = String::new();
    for (k, (name, n)) in path.enumerate() {
        if k > 0 {
            id.push('.');
        }
        for c in name.bytes() {
            match c {
                // Escaped in a path, where neither of the two is one for an id.
                b'\\' | b'/' | b'#' => id.push_str("--"),
                c if c.is_ascii_alphanumeric() || b"+_.@-".contains(&c) => id.push(c.to_ascii_lowercase().into()),
                _ => id.push('-'),
            }
        }
        if n > 0 {
            id += &format!("-{n}");
        }
    }
    id.truncate(ID_MAX);
    if ["", ".", ".."].contains(&&id[..]) { "-".into() } else { id }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As limine-entry-tool and limine-snapper-sync write one.
    const CONF: &str = "\
timeout: 5
default_entry: 2
${ROOT}=root=UUID=aaaa rw
\t# a comment

/+Arch Linux
    comment: machine-id=d647 order-priority=50
    //linux
    \tcomment: 7.1.2
        protocol: linux
        path: boot():/d647/linux/vmlinuz-linux#HASH
        cmdline: ${ROOT} rootflags=subvol=/@
        module_path: boot():/amd-ucode.img
        MODULE_PATH: boot():/d647/linux/initramfs-linux#HASH

    //Snapshots
    ///2026-12-01 10:00:00
    ////linux
        protocol: linux
        kernel_path: boot():/d647/limine_history/vmlinuz
        kernel_cmdline: ${ROOT} rootflags=subvol=/@/.snapshots/1/snapshot

/EFI: a UKI
    protocol: efi_chainload
    image_path: guid(1234-ABCD):/EFI/x.efi

/Old
    protocol: bios
    path: boot():/x
/Fallback
    protocol: linux
    if_arch: mips
    path: boot():/x
";

    fn conf() -> String {
        CONF.replace("HASH", &"0f".repeat(64)).replace('\n', "\r\n")
    }

    #[test]
    fn what_the_tools_write() {
        let v = entries(&conf());
        let here = |p: &str| File { device: None, path: p.into() };
        assert_eq!(
            v[0],
            Entry {
                title: "Arch Linux, linux".into(),
                id: "arch-linux.linux".into(),
                at: "\\Arch Linux/\\linux".into(),
                protocol: "linux".into(),
                path: here("/d647/linux/vmlinuz-linux"),
                modules: vec![here("/amd-ucode.img"), here("/d647/linux/initramfs-linux")],
                cmdline: "root=UUID=aaaa rw rootflags=subvol=/@".into(),
                dtb: None,
                default: true,
            }
        );
        let got: Vec<_> = v[1..].iter().map(|e| (&e.title[..], &e.id[..], &e.protocol[..], e.default)).collect();
        assert_eq!(
            got,
            [
                (
                    "Arch Linux, Snapshots, 2026-12-01 10:00:00, linux",
                    "arch-linux.snapshots.2026-12-01-10-00-00.linux",
                    "linux",
                    false
                ),
                ("EFI: a UKI", "efi--a-uki", "efi", false),
            ]
        );
        assert_eq!(v[1].cmdline, "root=UUID=aaaa rw rootflags=subvol=/@/.snapshots/1/snapshot");
        assert_eq!(v[2].path, File { device: Some("1234-ABCD".into()), path: "/EFI/x.efi".into() });
    }

    #[test]
    fn the_default() {
        let at = |want: &str| {
            let v = entries(&conf().replace("default_entry: 2", want));
            v.iter().position(|e| e.default)
        };
        // Limine's own is the first, here a directory.
        assert_eq!([at("timeout: 1"), at("default_entry: 1")], [Some(0); 2]);
        // What is in a closed one has no number, and what is hidden neither.
        assert_eq!([at("default_entry: 3"), at("default_entry: 4")], [Some(1), Some(2)]);
        assert_eq!([at("default_entry: 5"), at("default_entry: 0"), at("default_entry: no")], [None; 3]);
        assert_eq!(at("default_entry: Arch Linux/Snapshots/2026-12-01 10:00:00/linux"), Some(1));
        assert_eq!([at("default_entry: EFI: a UKI"), at("default_entry: EFI: a UKI/x")], [Some(2), None]);
    }

    #[test]
    fn names_alike() {
        let text =
            "/a/b#1\npath: boot():/1\n/x\n//y\npath: boot():/2\n//y\npath: boot():/3\n/X\n//Y\npath: boot():/4\n";
        let at = |want: &str| {
            let v = entries(&format!("default_entry: {want}\n{text}"));
            v.iter().find(|e| e.default).map(|e| e.path.path.clone())
        };
        assert_eq!(
            [at("a\\/b\\#1"), at("x/y"), at("x/y#1")],
            [Some("/1".into()), Some("/2".into()), Some("/3".into())]
        );
        assert_eq!([at("a/b#1"), at("x/y#2")], [None, None]);
        let ids: Vec<_> = entries(text).into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["a--b--1", "x.y", "x.y-1", "x.y-2"]);
        let paths: Vec<_> = entries(text).into_iter().map(|e| e.at).collect();
        assert_eq!(paths, ["\\a\\/b\\#1", "\\x/\\y", "\\x/\\y#1", "\\X/\\Y"]);
        assert_eq!(components(&paths[0]), [("a/b#1".into(), 0)]);
        assert_eq!(components(&paths[2]), [("x".into(), 0), ("y".into(), 1)]);
    }

    #[test]
    fn files() {
        let at = |uri: &str| file(uri).map(|f| (f.device, f.path));
        assert_eq!(at("$boot():/a"), Some((None, "/a".into())));
        assert_eq!(at("uuid(x):/a/b"), Some((Some("x".into()), "/a/b".into())));
        assert_eq!(at("boot(2):/a"), Some((Some("boot(2)".into()), "/a".into())));
        assert_eq!([at("/a"), at("boot():/"), at("boot():a"), at("boot():/a#12")], [None, None, None, None]);
    }

    #[test]
    fn macros() {
        assert_eq!(expanded("${A}=1\n${A} ${B}${FW_TYPE}\n${B}=${A}\n${A}x"), Some("1 ${A}UEFI\n1x\n".into()));
        assert_eq!(expanded("a ${A"), None);
        let bomb = format!("${{A}}={}\n{}", "x".repeat(4000), "${A}".repeat(4000));
        assert_eq!(expanded(&bomb), None);
    }

    /// Deep directories with long names, whose entries would each have them all.
    #[test]
    fn many_copies() {
        let dirs: String = (1..60).map(|d| format!("{}{}\n", "/".repeat(d), "x".repeat(4000))).collect();
        let v = entries(&(dirs + &format!("{}y\npath: boot():/k\n", "/".repeat(60)).repeat(2000)));
        assert!(!v.is_empty() && v.len() < 10, "{}", v.len());
        assert!(entries("").is_empty() && entries("/").is_empty() && entries("/\n//\n/").is_empty());
    }
}
