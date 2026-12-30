//! What a root without Boot Loader Specification entries boots: the Linux entries of its GRUB configuration, else the
//! kernels in its /boot that have an initrd beside them.
use super::{Entry, os_name, vercmp};
use crate::look::RELEASES;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use psboot_bootcfg::grub;

/// A root, read by paths from its top without a `/` before them.
pub trait Root {
    /// What tells one file from another.
    type Id: Ord;
    type Error;

    /// The text of the file `path`; None where there is none.
    fn text(&self, path: &str) -> Result<Option<String>, Self::Error>;
    /// The names in /boot that `keep` takes.
    fn boot(&self, keep: &dyn Fn(&str) -> bool) -> Result<Vec<String>, Self::Error>;
    /// The file `path`, a link followed.
    fn file(&self, path: &str) -> Result<Option<Self::Id>, Self::Error>;
    /// The file an entry calls `path`.
    fn find(&self, path: &str) -> Result<Option<Self::Id>, Self::Error>;
}

/// A kernel's file name starts with this; what follows, `-<version>` or nothing, is in its initrd's name
/// between one of these pairs.
const KERNEL: &str = "vmlinuz";
const INITRDS: [(&str, &str); 4] = [("initrd.img", ""), ("initramfs", ".img"), ("initrd", ""), ("initramfs", "")];

/// What their ids start with. `auto-` is for what a boot loader finds by itself: no entry file's name starts
/// with it, and systemd-boot's own are other words.
const ID: &str = "auto-linux-";

/// Of a configuration's file name.
pub const CFG: &str = "grub.cfg";

/// The entries of `root`, the file system `uuid` or its btrfs `subvolume`, each with the path of the configuration it is
/// from, or `boot`.
pub fn entries<R: Root>(root: &R, uuid: &str, subvolume: Option<&str>) -> Result<Vec<(String, Entry)>, R::Error> {
    let mut v = from_grub(root, uuid)?;
    if v.is_empty() {
        v = kernels(root, uuid, subvolume)?.into_iter().map(|e| ("boot".into(), e)).collect();
    }
    name(&mut v);
    Ok(v)
}

/// The entries of the first configuration that has any, in its order: those whose kernel and initrds are files
/// of this root, and whose `search` names no other file system (another system's, as os-prober lists them). One
/// that boots what an earlier one does is left out: the first entry is mostly one of the submenu's again.
fn from_grub<R: Root>(root: &R, uuid: &str) -> Result<Vec<(String, Entry)>, R::Error> {
    for cfg in grub::DIRS.iter().map(|d| format!("{d}/{CFG}")) {
        let Some(text) = root.text(&cfg)? else { continue };
        let (mut v, mut seen) = (vec![], BTreeSet::new());
        // The entries of a menu name the same few files.
        let mut there = BTreeMap::new();
        'entries: for g in grub::entries(&text, &[], uuid) {
            if !g.device.as_deref().is_none_or(|d| uuid.is_empty() || d.eq_ignore_ascii_case(uuid)) {
                continue;
            }
            for p in [&g.kernel].into_iter().chain(&g.initrd) {
                let is = match there.get(p) {
                    Some(&is) => is,
                    None => root.find(p)?.is_some(),
                };
                there.insert(p.clone(), is);
                if !is {
                    continue 'entries;
                }
            }
            if !seen.insert((g.kernel.clone(), g.initrd.clone(), g.options.clone())) {
                continue;
            }
            let e = Entry {
                title: Some(g.title).filter(|t| !t.is_empty()),
                linux: g.kernel,
                initrd: g.initrd,
                options: vec![g.options],
                ..Default::default()
            };
            v.push((cfg.clone(), e));
        }
        if !v.is_empty() {
            return Ok(v);
        }
    }
    Ok(vec![])
}

/// What GRUB's configuration `cfg`, which has the entries `list` ([`entries`]), names as its default, and where that is
/// in `list`. None where it names none.
pub fn default<'a, R: Root>(
    root: &R,
    cfg: &str,
    uuid: &str,
    list: impl IntoIterator<Item = &'a Entry>,
) -> Result<Option<(String, Option<usize>)>, R::Error> {
    let Some(dir) = cfg.strip_suffix(CFG) else { return Ok(None) };
    let Some(text) = root.text(cfg)? else { return Ok(None) };
    let env = root.text(&format!("{dir}grubenv"))?.map(|t| grub::env(&t)).unwrap_or_default();
    let Some(want) = grub::default(&text, &env).filter(|w| !w.is_empty()) else { return Ok(None) };
    let g = grub::entries(&text, &[], uuid).into_iter().find(|g| g.is(&want));
    let at = g.and_then(|g| {
        let same = |e: &Entry| e.linux == g.kernel && e.initrd == g.initrd && e.options[..] == [&g.options[..]];
        list.into_iter().position(same)
    });
    Ok(Some((want, at)))
}

/// The kernels in /boot with their initrds, the newest version first, to boot this file system as their root:
/// only it can be named, so a /boot of its own, which is no root, has none. A file two names lead to (`vmlinuz`,
/// a link to the newest) is one entry.
fn kernels<R: Root>(root: &R, uuid: &str, subvolume: Option<&str>) -> Result<Vec<Entry>, R::Error> {
    if uuid.is_empty() {
        return Ok(vec![]);
    }
    let names = root.boot(&|n| n.starts_with(KERNEL) || INITRDS.iter().any(|(a, _)| n.starts_with(a)))?;
    let names: BTreeSet<String> = names.into_iter().collect();
    let mut found = vec![];
    for n in &names {
        let Some(rest) = n.strip_prefix(KERNEL).filter(|r| r.is_empty() || r.starts_with('-')) else { continue };
        let initrd = INITRDS.iter().map(|(a, b)| format!("{a}{rest}{b}")).find(|i| names.contains(i));
        let Some(initrd) = initrd else { continue };
        if let (Some(id), Some(_)) = (root.file(&format!("boot/{n}"))?, root.file(&format!("boot/{initrd}"))?) {
            found.push((rest, id, initrd));
        }
    }
    if found.is_empty() {
        return Ok(vec![]);
    }
    found.sort_by(|a, b| a.0.is_empty().cmp(&b.0.is_empty()).then_with(|| vercmp(b.0, a.0)));
    let mut os = None;
    for f in RELEASES {
        if os.is_none() {
            os = root.text(f)?;
        }
    }
    // "Linux" when it has no os-release (a /boot).
    let os = os.as_deref().and_then(os_name).unwrap_or("Linux");
    let mut options = format!("root=UUID={uuid} ro");
    if let Some(s) = subvolume {
        let s = s.trim_matches('/');
        options += &match s.contains(' ') {
            true => format!(" rootflags=\"subvol={s}\""),
            false => format!(" rootflags=subvol={s}"),
        };
    }
    let mut seen = BTreeSet::new();
    let all = found.into_iter().filter_map(|(rest, id, initrd)| seen.insert(id).then_some((rest, initrd)));
    let entry = |(rest, initrd): (&str, String)| {
        let version = rest.strip_prefix('-').map(String::from);
        Entry {
            title: Some(version.as_ref().map_or_else(|| os.to_string(), |v| format!("{os} ({v})"))),
            version,
            linux: format!("/boot/{KERNEL}{rest}"),
            initrd: vec![format!("/boot/{initrd}")],
            options: vec![options.clone()],
            ..Default::default()
        }
    };
    Ok(all.map(entry).collect())
}

/// Their ids: [`ID`] and the kernel's file name, lowercase; from the second entry of a kernel on, `@<n>` after
/// it.
fn name(v: &mut [(String, Entry)]) {
    let mut seen = BTreeMap::new();
    for (_, e) in v {
        let kernel = e.linux.rsplit('/').next().unwrap_or_default().to_lowercase();
        let n = seen.entry(kernel.clone()).and_modify(|n| *n += 1).or_insert(1);
        e.id = Some(if *n == 1 { format!("{ID}{kernel}") } else { format!("{ID}{kernel}@{n}") });
    }
}
