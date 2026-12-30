//! The firmware boot manager's load options (Boot####) for a file on the ESP, and BootOrder.
use psboot_blk::gpt::{self, Entry};
use psboot_blk::mounts::on_disk;
use psboot_chain::load::{self, Part, Starts};
use psboot_rt::efivar::{self, GLOBAL, NV_BS_RT, boots, order};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

fn var(name: &str) -> PathBuf {
    efivar::path(&efivar::name(name, GLOBAL))
}

fn set(name: &str, data: &[u8]) -> Result<(), String> {
    efivar::set(&var(name), &[&NV_BS_RT.to_le_bytes()[..], data].concat()).map_err(|e| format!("{name}: {e}"))
}

/// The partition `esp` is mounted from, as sysfs and its disk's GPT say; with `only_esp`, one whose type is an ESP's.
fn part(esp: &Path, only_esp: bool) -> Result<Part, String> {
    let dev = fs::metadata(esp).map_err(|e| e.to_string())?.dev();
    let sys = format!("/sys/dev/block/{}:{}", libc::major(dev), libc::minor(dev));
    let sys = fs::canonicalize(&sys).map_err(|e| format!("{sys}: {e}"))?;
    let p = on_disk(&sys).ok_or_else(|| format!("{} is not on a partition", esp.display()))?;
    let table = gpt::table(&p.disk, p.sector);
    let e = entry(&table, p.n, only_esp).map_err(|e| format!("{}: {e}", p.disk.display()))?;
    let sig = gpt::parse_guid(&e.uuid).ok_or("a bad partition GUID")?;
    Ok(Part { n: p.n, start: p.start, size: p.size, sig, gpt: true })
}

/// The GPT entry `part`; with `only_esp`, when its type is an ESP's.
fn entry(table: &[Entry], part: u32, only_esp: bool) -> Result<&Entry, String> {
    let e = table.iter().find(|e| e.n == part).ok_or_else(|| format!("no GPT entry {part}"))?;
    if only_esp && e.kind != gpt::ESP {
        return Err(format!("partition {part} is not an ESP by its type ({})", e.kind));
    }
    Ok(e)
}

/// The load options there are, by number.
pub fn options() -> Vec<(u16, Starts)> {
    let mut l: Vec<_> = boots().into_iter().filter_map(|(n, p)| Some((n, load::read(&efivar::value(&p)?)?))).collect();
    l.sort_by_key(|o| o.0);
    l
}

fn set_order(o: &[u16]) -> Result<(), String> {
    set("BootOrder", &o.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>())
}

/// The options of `all` for `file` on the partition `part`, not another disk's copy; inactive ones too.
fn for_file(all: &[(u16, Starts)], file: &str, part: &Part) -> Vec<u16> {
    let here = |o: &Starts| o.file.eq_ignore_ascii_case(file) && o.on.is_some_and(|on| part.id().is(&on));
    all.iter().filter(|o| here(&o.1)).map(|o| o.0).collect()
}

/// The partition of the ESP a new load option is for: one whose type is an ESP's, as bootctl makes one only there.
pub fn new_part(esp: &Path) -> Result<Part, String> {
    part(esp, true)
}

/// A load option for `file` (`\EFI\...`) on `part` ([`new_part`]), first in BootOrder: the one there is, else a new
/// one.
pub fn add(part: &Part, file: &str, label: &str) -> Result<u16, String> {
    let mine = for_file(&options(), file, part).first().copied();
    let n = mine.or_else(|| efivar::free(&boots())).ok_or("no free Boot####")?;
    set(&format!("Boot{n:04X}"), &load::option(label, part, file, &[]))?;
    let o: Vec<u16> = [n].into_iter().chain(order().into_iter().filter(|&x| x != n)).collect();
    set_order(&o)?;
    Ok(n)
}

/// Removes the load options for `file` on the ESP; returns their numbers. None name one that is on no GPT partition.
pub fn remove(esp: &Path, file: &str) -> Result<Vec<u16>, String> {
    let Ok(at) = part(esp, false) else { return Ok(vec![]) };
    let gone = for_file(&options(), file, &at);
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
        let at = |g: u8| Part { n: 1, start: 2048, size: 2048, sig: [g; 16], gpt: true };
        let opt = |n: u16, b: &[u8]| (n, load::read(b).unwrap());
        let on = |g: u8| load::option("psboot", &at(g), &file.to_ascii_lowercase(), &[]);
        let mut inactive = on(2);
        inactive[0] = 0;
        let nowhere = load::with_path("psboot", &load::path_from(vec![], file), &[]);
        let all = [opt(1, &on(1)), opt(2, &on(2)), opt(3, &nowhere), opt(4, &inactive)];
        assert_eq!(for_file(&all, file, &at(2)), [2, 4]);
        assert!(for_file(&all, file, &at(3)).is_empty());
    }
}
