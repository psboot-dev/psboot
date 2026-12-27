//! What an entry takes from its unified kernel image, and GRUB's variables in one.
use super::Entry;
use crate::loader::boolean;
use crate::uki::{Info, osrel};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;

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

/// The entry profile `n` of a UKI found on its own is, as systemd-boot has it: none when its os-release does not name
/// it, or one of its CONDITION_TPM=, CONDITION_SECUREBOOT= and CONDITION_NETBOOT= is not what `state` says.
pub fn type2(info: Info, n: u32, state: impl Fn(&str) -> bool) -> Option<Entry> {
    let holds = |k: &str| osrel(&info.profile, k).and_then(boolean).is_none_or(|want| want == state(k));
    let shown = ["CONDITION_TPM", "CONDITION_SECUREBOOT", "CONDITION_NETBOOT"].into_iter().all(holds);
    os_name(&info.osrel).filter(|_| shown)?;
    let sort_key = first(&info.osrel, &SORT_KEY).map(String::from);
    Some(with_uki(Entry { sort_key, profile: n, ..Default::default() }, Some(info)))
}

/// Whether [`grub_vars`] has anything to fill in.
pub fn has_grub_vars(e: &Entry) -> bool {
    [&e.linux].into_iter().chain(&e.initrd).chain(&e.options).any(|v| v.contains('$'))
}

/// GRUB's `$name` and `${name}` in an entry, as GRUB's blscfg reads it (Fedora's `$tuned_initrd` and
/// `$tuned_params`): from `env`, empty when it has none; an `initrd` line with one is a list.
pub fn grub_vars(e: &mut Entry, env: &[(String, String)]) {
    e.linux = expand(&e.linux, env).trim().to_string();
    let initrd = core::mem::take(&mut e.initrd).into_iter().flat_map(|i| match i.contains('$') {
        true => expand(&i, env).split_whitespace().map(String::from).collect(),
        false => vec![i],
    });
    e.initrd = initrd.collect();
    e.options = e.options.iter().map(|o| expand(o, env)).collect();
}

fn expand(s: &str, env: &[(String, String)]) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let (name, tail) = match after.strip_prefix('{').and_then(|a| a.split_once('}')) {
            Some(split) => split,
            None => after.split_at(after.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(after.len())),
        };
        match name {
            "" => out.push('$'),
            n => out.push_str(env.iter().find(|(k, _)| k == n).map_or("", |(_, v)| v)),
        }
        rest = tail;
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grub_names() {
        let env = [("d".to_string(), "D".to_string())];
        assert_eq!([expand("$", &[]), expand("a$b-c ${d}e", &env)], ["$", "a-c De"]);
        let e = |linux: &str, o: &str| Entry { linux: linux.into(), options: vec![o.into()], ..Default::default() };
        assert!(
            has_grub_vars(&e("/k", "$tuned_params")) && has_grub_vars(&e("/$k", "")) && !has_grub_vars(&e("/k", "ro"))
        );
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
        for (condition, on, shown) in
            [("TPM=yes", true, true), ("TPM=yes", false, false), ("SECUREBOOT=no", false, true), ("TPM=x", false, true)]
        {
            assert_eq!(type2(info(os, &format!("CONDITION_{condition}")), 0, |_| on).is_some(), shown, "{condition}");
        }
    }
}
