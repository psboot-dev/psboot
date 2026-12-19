//! The firmware boot manager's load options (Boot####) for a file on the ESP, and BootOrder.
use psboot_blk::gpt::{self, Entry};
use psboot_core::efivar::{self, GLOBAL, NV_BS_RT};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// LOAD_OPTION_ACTIVE.
const ACTIVE: u32 = 1;

fn var(name: &str) -> std::path::PathBuf {
    efivar::path(&efivar::name(name, GLOBAL))
}

fn set(name: &str, data: &[u8]) -> Result<(), String> {
    efivar::set(&var(name), &[&NV_BS_RT.to_le_bytes()[..], data].concat()).map_err(|e| format!("{name}: {e}"))
}

fn utf16(s: &str) -> Vec<u8> {
    efivar::utf16([s])
}

/// The text up to its NUL, and the bytes after it.
fn text(b: &[u8]) -> Option<(String, &[u8])> {
    let n = b.chunks_exact(2).position(|c| c == [0, 0])?;
    let w: Vec<u16> = b[..n * 2].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some((String::from_utf16_lossy(&w), &b[n * 2 + 2..]))
}

/// A load option: its description and device path.
pub fn option(label: &str, path: &[u8]) -> Vec<u8> {
    let mut v = ACTIVE.to_le_bytes().to_vec();
    v.extend((path.len() as u16).to_le_bytes());
    v.extend(utf16(label));
    v.extend(path);
    v
}

/// An option's description, the file its device path ends in, and the GUID of the GPT partition it names.
pub fn parse(v: &[u8]) -> Option<(String, Option<String>, Option<[u8; 16]>)> {
    let len = u16::from_le_bytes([*v.get(4)?, *v.get(5)?]) as usize;
    let (label, rest) = text(v.get(6..)?)?;
    let mut p = rest.get(..len)?;
    let (mut file, mut part) = (None, None);
    while p.len() >= 4 {
        let n = (u16::from_le_bytes([p[2], p[3]]) as usize).max(4);
        if p[..2] == [4, 4] {
            file = text(p.get(4..n)?).map(|t| t.0);
        }
        if p[..2] == [4, 1] && n == 42 && p.get(41) == Some(&2) {
            part = p.get(24..40)?.try_into().ok();
        }
        p = p.get(n..)?;
    }
    Some((label, file, part))
}

/// A device path to `file` on the GPT partition `part` (from 1), `start` and `size` in its disk's blocks.
pub fn path(part: u32, start: u64, size: u64, guid: [u8; 16], file: &str) -> Vec<u8> {
    let mut p = vec![4, 1, 42, 0];
    p.extend(part.to_le_bytes());
    p.extend(start.to_le_bytes());
    p.extend(size.to_le_bytes());
    p.extend(guid);
    p.extend([2, 2]);
    let f = utf16(file);
    p.extend([4, 4]);
    p.extend(((f.len() + 4) as u16).to_le_bytes());
    p.extend(f);
    p.extend([0x7f, 0xff, 4, 0]);
    p
}

/// The device path to `file` on the partition `esp` is mounted from, as sysfs and its disk's GPT say; with `only_esp`,
/// from a partition whose type is an ESP's.
fn esp_path(esp: &Path, file: &str, only_esp: bool) -> Result<Vec<u8>, String> {
    let dev = fs::metadata(esp).map_err(|e| e.to_string())?.dev();
    let sys = format!("/sys/dev/block/{}:{}", libc::major(dev), libc::minor(dev));
    let sys = fs::canonicalize(&sys).map_err(|e| format!("{sys}: {e}"))?;
    let num = |f: &str| fs::read_to_string(sys.join(f)).ok()?.trim().parse::<u64>().ok();
    let (Some(part), Some(start), Some(size)) = (num("partition"), num("start"), num("size")) else {
        return Err(format!("{} is not on a partition", esp.display()));
    };
    let disk = sys.parent().and_then(|d| d.file_name()).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let lbs = fs::read_to_string(format!("/sys/class/block/{disk}/queue/logical_block_size"));
    let lbs = lbs.ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(512);
    let table = gpt::table(&Path::new("/dev").join(&disk), lbs);
    let e = entry(&table, part, only_esp).map_err(|e| format!("/dev/{disk}: {e}"))?;
    let guid = gpt::parse_guid(&e.uuid).ok_or("a bad partition GUID")?;
    Ok(path(part as u32, start * 512 / lbs, size * 512 / lbs, guid, file))
}

/// The GPT entry `part`; with `only_esp`, when its type is an ESP's.
fn entry(table: &[Entry], part: u64, only_esp: bool) -> Result<&Entry, String> {
    let e = table.iter().find(|e| e.n as u64 == part).ok_or_else(|| format!("no GPT entry {part}"))?;
    if only_esp && e.kind != gpt::ESP {
        return Err(format!("partition {part} is not an ESP by its type ({})", e.kind));
    }
    Ok(e)
}

/// The load options there are: number, description, file.
pub fn list() -> Vec<(u16, String, Option<String>)> {
    options().into_iter().map(|(n, label, file, _)| (n, label, file)).collect()
}

/// A load option: number, description, file, GPT partition.
type Opt = (u16, String, Option<String>, Option<[u8; 16]>);

/// The number of a load option's variable: `Boot0001-<GLOBAL>`.
fn number(name: &str) -> Option<u16> {
    let n = name.strip_prefix("Boot")?.strip_suffix(&format!("-{GLOBAL}"))?;
    u16::from_str_radix(n, 16).ok().filter(|_| n.len() == 4)
}

/// The load options' variables: number and path, those whose data does not parse too.
fn variables() -> Vec<(u16, std::path::PathBuf)> {
    let Ok(d) = fs::read_dir(efivar::path("")) else { return vec![] };
    d.flatten().filter_map(|e| Some((number(e.file_name().to_str()?)?, e.path()))).collect()
}

/// [`list`], with the GPT partition of each.
fn options() -> Vec<Opt> {
    let mut l: Vec<_> = variables()
        .into_iter()
        .filter_map(|(n, p)| {
            let (label, file, part) = parse(fs::read(p).ok()?.get(4..)?)?;
            Some((n, label, file, part))
        })
        .collect();
    l.sort();
    l
}

/// The lowest number no Boot#### has.
fn unused(taken: &[u16]) -> Option<u16> {
    (0..=u16::MAX).find(|n| !taken.contains(n))
}

pub fn order() -> Vec<u16> {
    let v = fs::read(var("BootOrder")).unwrap_or_default();
    v.get(4..).unwrap_or_default().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

fn set_order(o: &[u16]) -> Result<(), String> {
    set("BootOrder", &o.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>())
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The options of `all` for `file` on the partition the device path `at` names, not another disk's copy.
fn for_file(all: &[Opt], file: &str, at: &[u8]) -> Vec<u16> {
    let part = parse(&option("", at)).and_then(|o| o.2);
    let here = |o: &&Opt| o.2.as_deref().is_some_and(|f| same(f, file)) && o.3.is_some() && o.3 == part;
    all.iter().filter(here).map(|o| o.0).collect()
}

/// The device path a new load option for `file` (`\EFI\...`) on the ESP has: on a partition whose type is an ESP's,
/// as bootctl makes one only there.
pub fn new_path(esp: &Path, file: &str) -> Result<Vec<u8>, String> {
    esp_path(esp, file, true)
}

/// A load option for `file` at `at` ([`new_path`]), first in BootOrder: the one there is, else a new one.
pub fn add(at: &[u8], file: &str, label: &str) -> Result<u16, String> {
    let all = options();
    let mine = for_file(&all, file, at).first().copied();
    let taken: Vec<u16> = variables().into_iter().map(|v| v.0).collect();
    let n = mine.or_else(|| unused(&taken)).ok_or("no free Boot####")?;
    set(&format!("Boot{n:04X}"), &option(label, at))?;
    let o: Vec<u16> = [n].into_iter().chain(order().into_iter().filter(|&x| x != n)).collect();
    set_order(&o)?;
    Ok(n)
}

/// Removes the load options for `file` on the ESP; returns their numbers.
pub fn remove(esp: &Path, file: &str) -> Result<Vec<u16>, String> {
    let gone = for_file(&options(), file, &esp_path(esp, file, false)?);
    for n in &gone {
        efivar::unset(&var(&format!("Boot{n:04X}"))).map_err(|e| format!("Boot{n:04X}: {e}"))?;
    }
    if !gone.is_empty() {
        set_order(&order().into_iter().filter(|n| !gone.contains(n)).collect::<Vec<_>>())?;
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_load_option() {
        let guid = psboot_blk::gpt::parse_guid("0fc63daf-8483-4772-8e79-3d69d8477de4").unwrap();
        let p = path(1, 2048, 1048576, guid, "\\EFI\\psboot\\psboot.efi");
        assert_eq!(
            (p.len(), &p[..4], &p[42..44], &p[p.len() - 4..]),
            (42 + 4 + 46 + 4, &[4, 1, 42, 0][..], &[4, 4][..], &[0x7f, 0xff, 4, 0][..])
        );
        assert_eq!((&p[8..16], &p[16..24]), (&2048u64.to_le_bytes()[..], &1048576u64.to_le_bytes()[..]));
        let o = option("psboot", &p);
        assert_eq!(parse(&o), Some(("psboot".into(), Some("\\EFI\\psboot\\psboot.efi".into()), Some(guid))));
        assert_eq!(&o[..6], [1, 0, 0, 0, p.len() as u8, 0]);
        assert!(parse(&o[..20]).is_none());
    }

    /// A new option's number is free of every Boot####, one whose data does not parse too.
    #[test]
    fn a_new_number_is_no_variables() {
        let names = [format!("Boot0000-{GLOBAL}"), format!("Boot0002-{GLOBAL}"), format!("BootOrder-{GLOBAL}")];
        let taken: Vec<u16> = names.iter().filter_map(|n| number(n)).collect();
        assert_eq!(taken, [0, 2]);
        assert_eq!(number(&format!("Boot001-{GLOBAL}")), None);
        assert_eq!(number("Boot0001-00000000-0000-0000-0000-000000000000"), None);
        assert_eq!(unused(&taken), Some(1));
        assert_eq!(unused(&[0, 1, 2]), Some(3));
    }

    #[test]
    fn a_boot_entry_only_for_an_esp() {
        let part = |n: u32, kind: &str| Entry {
            n,
            kind: kind.into(),
            uuid: String::new(),
            name: String::new(),
            first_lba: 0,
            last_lba: 0,
            attrs: 0,
        };
        let linux = "0fc63daf-8483-4772-8e79-3d69d8477de4";
        let table = [part(1, gpt::ESP), part(2, linux)];
        assert_eq!(entry(&table, 1, true).map(|e| e.n), Ok(1));
        assert_eq!(entry(&table, 2, true).err(), Some(format!("partition 2 is not an ESP by its type ({linux})")));
        assert_eq!(entry(&table, 2, false).map(|e| e.n), Ok(2));
        assert_eq!(entry(&table, 3, true).err().as_deref(), Some("no GPT entry 3"));
    }

    #[test]
    fn only_this_disks_option_is_psbootctls() {
        let file = "\\EFI\\psboot\\psboot.efi";
        let at = |g: u8| path(1, 2048, 2048, [g; 16], file);
        let opt = |n: u16, g: u8| {
            let (label, file, part) = parse(&option("psboot", &at(g))).unwrap();
            (n, label, file, part)
        };
        let all = [opt(1, 1), opt(2, 2), (3, "psboot".into(), Some(file.to_ascii_lowercase()), None)];
        assert_eq!(for_file(&all, file, &at(2)), [2]);
        assert!(for_file(&all, file, &at(3)).is_empty());
    }
}
