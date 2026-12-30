//! What an entry takes from its unified kernel image, and GRUB's variables in one.
use super::Entry;
use crate::loader::boolean;
use crate::uki::{Info, osrel};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// The first of `keys` an os-release has: systemd-boot's name, version and sort-key of a UKI.
fn first<'a>(text: &'a str, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| osrel(text, k))
}

/// The name systemd-boot gives a UKI, of its os-release.
pub fn os_name(osrel: &str) -> Option<&str> {
    first(osrel, &NAME)
}

const NAME: [&str; 4] = ["PRETTY_NAME", "IMAGE_ID", "NAME", "ID"];
const VERSION: [&str; 4] = ["IMAGE_VERSION", "VERSION", "VERSION_ID", "BUILD_ID"];
const SORT_KEY: [&str; 2] = ["IMAGE_ID", "ID"];

/// A UKI's own command line, when its entry gives none, its title and version, and its os-release; the title as
/// systemd-boot gives a profile's.
pub fn with_uki(mut e: Entry, info: Option<Info>) -> Entry {
    let Some(i) = info else { return e };
    if e.options.is_empty() && !i.cmdline.is_empty() {
        e.options.push(i.cmdline);
    }
    if e.title.is_none()
        && let Some(n) = os_name(&i.osrel)
    {
        let (title, id) = (osrel(&i.profile, "TITLE"), osrel(&i.profile, "ID"));
        e.title = Some(match (title, id) {
            (Some(t), _) => format!("{n} ({t})"),
            _ if e.profile == 0 => n.to_string(),
            (_, Some(id)) => format!("{n} ({id})"),
            _ => format!("{n} (Profile #{})", e.profile + 1),
        });
    }
    e.profile_id = osrel(&i.profile, "ID").map(str::to_lowercase);
    e.version = e.version.or_else(|| first(&i.osrel, &VERSION).map(String::from));
    e.osrel = Some(i.osrel);
    e
}

const CONDITIONS: [&str; 4] = ["CONDITION_TPM", "CONDITION_SECUREBOOT", "CONDITION_NETBOOT", "CONDITION_COCO"];

/// The entry profile `n` of a UKI found on its own is, as systemd-boot has it: none when its os-release does not name
/// it, or one of its [`CONDITIONS`] is not what `state` says.
pub fn type2(info: Info, n: u32, state: impl Fn(&str) -> bool) -> Option<Entry> {
    let holds = |k: &str| osrel(&info.profile, k).and_then(boolean).is_none_or(|want| want == state(k));
    let shown = CONDITIONS.into_iter().all(holds);
    os_name(&info.osrel).filter(|_| shown)?;
    let sort_key = first(&info.osrel, &SORT_KEY).map(String::from);
    let confirm = osrel(&info.profile, "CONFIRM").filter(|c| !c.is_empty()).map(String::from);
    Some(with_uki(Entry { sort_key, profile: n, confirm, ..Default::default() }, Some(info)))
}

/// The most bytes of text that the entries of one root, or of all in one menu, have.
pub const TEXTS_MAX: usize = 16 << 20;
/// What an entry takes of these beside its texts, so that there are 1024 at most.
const EACH: usize = 16 << 10;

/// Whether an entry with `texts` bytes of text is within `room`, from [`TEXTS_MAX`], which it is taken from.
pub fn fits(texts: usize, room: &mut usize) -> bool {
    let left = room.checked_sub(EACH + texts);
    *room = left.unwrap_or(*room);
    left.is_some()
}

/// Whether [`grub_vars`] has anything to fill in.
pub fn has_grub_vars(e: &Entry) -> bool {
    [&e.linux].into_iter().chain(&e.initrd).chain(&e.options).any(|v| v.contains('$'))
}

/// The most bytes [`grub_vars`] adds to the entries of one file system.
pub const VARS_MAX: usize = 1 << 20;

/// GRUB's `$name` and `${name}` in an entry, as GRUB's blscfg reads it (Fedora's `$tuned_initrd` and
/// `$tuned_params`): from `env`, empty when it has none; an `initrd` line with one is a list. `room` is what the file
/// system's entries may still grow by, from [`VARS_MAX`]. The names `env` does not have, or an error where the entry
/// grows by more.
pub fn grub_vars(e: &mut Entry, env: &[(String, String)], room: &mut usize) -> Result<Vec<String>, &'static str> {
    let mut vars = Vars { env: env.iter().map(|(k, v)| (&k[..], &v[..])).collect(), room, unset: vec![] };
    let mut expand = |s: &str| vars.expand(s).ok_or("GRUB's variables make it too long");
    e.linux = expand(&e.linux)?.trim().to_string();
    let mut initrd = vec![];
    for i in core::mem::take(&mut e.initrd) {
        match i.contains('$') {
            true => initrd.extend(expand(&i)?.split_whitespace().map(String::from)),
            false => initrd.push(i),
        }
    }
    e.initrd = initrd;
    for o in &mut e.options {
        *o = expand(o)?;
    }
    Ok(vars.unset)
}

struct Vars<'a> {
    env: BTreeMap<&'a str, &'a str>,
    room: &'a mut usize,
    unset: Vec<String>,
}

impl Vars<'_> {
    /// None where the values come to more than there is room for.
    fn expand(&mut self, s: &str) -> Option<String> {
        let (mut out, mut rest) = (String::new(), s);
        while let Some(i) = rest.find('$') {
            out.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            let (name, tail) = match after.strip_prefix('{').and_then(|a| a.split_once('}')) {
                Some(split) => split,
                None => {
                    after.split_at(after.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(after.len()))
                }
            };
            match (name, self.env.get(name)) {
                ("", _) => out.push('$'),
                (_, Some(v)) => {
                    *self.room = self.room.checked_sub(v.len())?;
                    out.push_str(v);
                }
                (n, None) => self.unset.push(n.to_string()),
            }
            rest = tail;
        }
        Some(out + rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grub_names() {
        let e = |linux: &str, o: &str| Entry { linux: linux.into(), options: vec![o.into()], ..Default::default() };
        let env = [("d".to_string(), "D".to_string())];
        let mut one = e("/$", "a$b-c ${d}e");
        assert_eq!(grub_vars(&mut one, &env, &mut VARS_MAX.clone()), Ok(vec!["b".to_string()]));
        assert_eq!((one.linux.as_str(), one.options[0].as_str()), ("/$", "a-c De"));
        assert!(
            has_grub_vars(&e("/k", "$tuned_params")) && has_grub_vars(&e("/$k", "")) && !has_grub_vars(&e("/k", "ro"))
        );
    }

    /// Many names of one long value: no entry past what is left for the file system's.
    #[test]
    fn grub_values_without_end() {
        let env = [("a".to_string(), "x".repeat(64 << 10))];
        let entry = |n: usize| Entry { linux: "/k".into(), options: vec!["$a".repeat(n)], ..Default::default() };
        let mut room = VARS_MAX;
        assert!(grub_vars(&mut entry(32000), &env, &mut room.clone()).is_err());
        assert!((0..16).all(|_| grub_vars(&mut entry(1), &env, &mut room).is_ok()));
        assert!(grub_vars(&mut entry(1), &env, &mut room).is_err());
    }

    #[test]
    fn texts_come_to_only_so_much() {
        let mut room = 2 * EACH + 25;
        assert_eq!([(); 3].map(|_| fits(10, &mut room)), [true, true, false]);
        assert_eq!(room, 5);
    }

    #[test]
    fn a_uki_found_on_its_own() {
        let info = |osrel: &str, profile: &str| Info {
            cmdline: "ro".into(),
            osrel: osrel.into(),
            profiles: 3,
            profile: profile.into(),
        };
        let os = "ID=fedora\nPRETTY_NAME=\"Fedora Linux 45\"\nVERSION_ID=45\n";
        let e = type2(info(os, ""), 0, |_| false).unwrap();
        assert_eq!((e.title.as_deref(), e.version.as_deref()), (Some("Fedora Linux 45"), Some("45")));
        assert_eq!((e.sort_key.as_deref(), &e.options[..]), (Some("fedora"), &["ro".to_string()][..]));
        let e = type2(info(os, "ID=Rescue\nTITLE=Rescue mode"), 1, |_| false).unwrap();
        assert_eq!(
            (e.title.as_deref(), e.profile_id.as_deref()),
            (Some("Fedora Linux 45 (Rescue mode)"), Some("rescue"))
        );
        assert!(type2(info("HOME_URL=x", ""), 0, |_| false).is_none(), "no name");
        assert_eq!(osrel("NAME=\"Linux 'Foo'\"\n", "NAME"), Some("Linux 'Foo'"));
        for (condition, on, shown) in [
            ("TPM=yes", true, true),
            ("TPM=yes", false, false),
            ("SECUREBOOT=no", false, true),
            ("TPM=x", false, true),
            ("COCO=1", false, false),
        ] {
            assert_eq!(type2(info(os, &format!("CONDITION_{condition}")), 0, |_| on).is_some(), shown, "{condition}");
        }
    }
}
