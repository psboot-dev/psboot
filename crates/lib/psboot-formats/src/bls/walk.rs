//! The entries of a file system, found and read as systemd-boot does, by psboot's Linux and psboot-stub alike; and
//! Limine's, where there are no entry files.
use super::{
    ENTRY_DIRS, ENTRY_MAX, Entry, UKI_DIRS, VARS_MAX, counter, entry_files, fits, grub_vars, has_grub_vars, parse_with,
    sort_by, type2, with_uki,
};
use crate::uki::{self, Info, Source, osrel};
use crate::{io, programs};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use psboot_bootcfg::limine;

/// A file system as who reads its entries sees it. An error ends the walk.
pub trait Tree {
    /// Where a file is.
    type At: Clone + Default + PartialEq;
    type Open: Source;
    type Error;

    /// The files of `dir`, a path from the top, that are entries by their name ([`super::entry_file`] in lowercase, with
    /// `ext`): the name and where it is. None without that directory.
    fn list(&self, dir: &str, ext: &str) -> Result<Option<Vec<(String, Self::At)>>, Self::Error>;
    /// An entry file's text of `max` bytes at most, or why there is none.
    fn text(&self, at: &Self::At, max: u64) -> Result<String, String>;
    /// The file an entry names `path`, from /boot, which may be a directory here.
    fn find(&self, path: &str) -> Result<Option<Self::At>, Self::Error>;
    /// The file the UKI listed `at` is, and its path as an entry names it; None for one that is not to be read, or was
    /// by another name.
    fn uki(&self, at: &Self::At) -> Option<(Self::At, String)>;
    fn open(&self, at: &Self::At) -> io::Result<Self::Open>;
    /// The variables of GRUB's environment block; none without one, as GRUB has them unset.
    fn grubenv(&self) -> Result<Vec<(String, String)>, Self::Error>;
    /// What a UKI's condition `key` is told ([`type2`]).
    fn state(&self, key: &str) -> bool;

    /// The entry in the file `at` is left out.
    fn left_out(&self, at: &Self::At, left: Left, why: &str) -> Result<(), Self::Error>;
    /// What an entry boots is no UKI, or does not read.
    fn no_uki(&self, why: io::Error) -> Result<(), Self::Error>;
    /// Whether an entry stays whose kernel or EFI program is not there.
    fn keeps_missing(&self) -> Result<bool, Self::Error>;
    /// Whether `id`, a partition's GUID or a file system's UUID, is this one's.
    fn is(&self, id: &str) -> bool;
    /// Names in the entry in `at` that GRUB's environment block does not set.
    fn unset(&self, _at: &Self::At, _names: Vec<String>) {}
    /// LoaderDeviceURL.
    fn device_url(&self) -> Option<String> {
        None
    }
    /// Type 1 entries that are no files, as [`Tree::list`] has those: [`Tree::text`] knows theirs.
    fn given(&self) -> Vec<(String, Self::At)> {
        vec![]
    }
    /// A value of an entry is ignored.
    fn ignored(&self, _what: &str) {}
}

/// Why an entry is left out.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Left {
    /// Its file does not read, or GRUB's variables make it too long.
    Unread,
    /// It is none.
    Bad,
    /// It is past [`super::TEXTS_MAX`], and what comes after it may be too.
    Texts,
}

/// Where an entry comes from.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Found<At> {
    /// Its file, or the UKI found on its own, and that one's name.
    pub at: At,
    pub name: String,
    /// The kernel or EFI program it boots; none that is not there or on the network.
    pub boots: Option<At>,
    /// Its file gives no kernel arguments: those it has are its UKI's.
    pub implied: bool,
    /// A UKI found on its own.
    pub alone: bool,
}

pub type List<At> = Vec<(Found<At>, Entry)>;

/// The entries of `t`, in boot order. `texts`: what is left of [`super::TEXTS_MAX`].
pub fn entries<T: Tree>(t: &T, texts: &mut usize) -> Result<List<T::At>, T::Error> {
    let mut v = type1s(t, texts)?;
    let mut first = if v.is_empty() { limines(t, texts)? } else { vec![] };
    type2s(t, texts, &mut v)?;
    // A UKI's own command line may be empty where Limine's configuration has one for it.
    v.retain(|(f, e)| e.profile > 0 || !first.iter().any(|(l, _)| l.boots == f.boots));
    sort_by(&mut v, |f| f.name.clone());
    first.append(&mut v);
    Ok(first)
}

/// The type 1 files: those of the first directory for them that is there.
pub fn confs<T: Tree>(t: &T) -> Result<Vec<(String, T::At)>, T::Error> {
    for d in ENTRY_DIRS {
        if let Some(files) = t.list(d, "conf")? {
            return Ok(files);
        }
    }
    Ok(vec![])
}

/// The entry in the file `at` as it is written, and how long its text is.
pub fn read<T: Tree>(t: &T, at: &T::At) -> Result<Option<(Entry, usize)>, T::Error> {
    let (left, why) = match t.text(at, ENTRY_MAX) {
        Ok(text) => match parse_with(&text, || t.device_url(), |w| t.ignored(&w)) {
            Ok(e) => return Ok(e.map(|e| (e, text.len()))),
            Err(why) => (Left::Bad, why),
        },
        Err(why) => (Left::Unread, why),
    };
    t.left_out(at, left, &why).map(|()| None)
}

/// Why entries past [`super::TEXTS_MAX`] are left out.
pub const TOO_MUCH: &str = "too many entries, or too much text in them";

fn type1s<T: Tree>(t: &T, texts: &mut usize) -> Result<List<T::At>, T::Error> {
    let (mut v, mut env, mut vars) = (vec![], None, VARS_MAX);
    for (name, at) in confs(t)?.into_iter().chain(t.given()) {
        let Some((mut e, mut len)) = read(t, &at)? else { continue };
        if has_grub_vars(&e) {
            if env.is_none() {
                env = Some(t.grubenv()?);
            }
            match grub_vars(&mut e, env.as_deref().unwrap_or_default(), &mut vars) {
                Ok(names) => t.unset(&at, names),
                Err(why) => {
                    t.left_out(&at, Left::Unread, why)?;
                    continue;
                }
            }
        }
        e.tries = counter(&name).1;
        let Some((found, e)) = found(t, name, &at, e, &mut len)? else { continue };
        if !fits(len, texts) {
            t.left_out(&at, Left::Texts, TOO_MUCH)?;
            break;
        }
        v.push((found, e));
    }
    Ok(v)
}

/// The entry `e` of the file `at`, called `name`, with what the file it boots says of itself, whose text `len` counts
/// then; None where it is left out.
fn found<T: Tree>(
    t: &T,
    name: String,
    at: &T::At,
    mut e: Entry,
    len: &mut usize,
) -> Result<Option<(Found<T::At>, Entry)>, T::Error> {
    let implied = e.options.is_empty();
    let mut boots = None;
    if let Some(path) = e.efi.as_ref().filter(|_| e.linux.is_empty()).or(Some(&e.linux).filter(|l| !l.is_empty())) {
        boots = t.find(path)?;
        e.missing = boots.is_none();
        if e.missing && !t.keeps_missing()? {
            return Ok(None);
        }
    }
    if let Some(file) = boots.as_ref().filter(|_| e.linux.is_empty() && !e.program) {
        let info = match program_or_uki(t, file, e.profile)? {
            Boots::Program => {
                e.program = true;
                None
            }
            Boots::Uki(i) => Some(i),
            Boots::Neither => None,
        };
        *len += info.as_ref().map_or(0, Info::texts);
        e = with_uki(e, info);
    }
    Ok(Some((Found { at: at.clone(), name, boots, implied, alone: false }, e)))
}

const LIMINE_CONF: &str = "limine.conf";

/// The entries of the first Limine configuration that has any that boot, in its order: Linux, UKIs and EFI programs on
/// the partition it is on, and the kernels of [`limine::KERNELS`], which the Limine there boots. psboot, and the programs
/// it finds itself, are left out.
pub fn limines<T: Tree>(t: &T, texts: &mut usize) -> Result<List<T::At>, T::Error> {
    for path in limine::PATHS {
        let Some(at) = t.find(path)? else { continue };
        let text = match t.text(&at, limine::MAX) {
            Ok(text) => text,
            Err(why) => {
                t.left_out(&at, Left::Unread, &why)?;
                continue;
            }
        };
        let (mut v, mut loader) = (vec![], None);
        for l in limine::entries(&text) {
            let here = |f: &limine::File| f.device.as_ref().is_none_or(|d| t.is(d));
            let kernel = limine::KERNELS.contains(&&l.protocol[..]);
            if !kernel && ![&l.path].into_iter().chain(&l.modules).chain(&l.dtb).all(here) {
                continue;
            }
            let mut e = Entry { title: Some(l.title), id: Some(l.id), default: l.default, ..Default::default() };
            match &l.protocol[..] {
                "linux" => {
                    e.linux = l.path.path;
                    e.initrd = l.modules.into_iter().map(|f| f.path).collect();
                    e.devicetree = l.dtb.map(|f| f.path);
                }
                "efi" if !programs::found(&l.path.path) => e.efi = Some(l.path.path),
                // Limine finds the files, on other disks too.
                _ if kernel && limine::takes(&l.at) && (!here(&l.path) || t.find(&l.path.path)?.is_some()) => {
                    if loader.is_none() {
                        loader = Some(limine_for(t, path)?);
                    }
                    let Some(Some(file)) = &loader else { continue };
                    (e.efi, e.program, e.one_shot) = (Some(file.clone()), true, Some(l.at));
                }
                _ => continue,
            }
            e.options.extend(Some(l.cmdline).filter(|c| !kernel && !c.is_empty()));
            let mut len =
                entry_files(&e).iter().chain(&e.options).chain(&e.title).chain(&e.one_shot).map(String::len).sum();
            let Some((found, e)) = found(t, String::from(LIMINE_CONF), &at, e, &mut len)? else { continue };
            if e.osrel.as_deref().is_some_and(|o| osrel(o, "ID") == Some("psboot")) {
                continue;
            }
            if !fits(len, texts) {
                t.left_out(&at, Left::Texts, TOO_MUCH)?;
                break;
            }
            v.push((found, e));
        }
        v.sort_by_key(|(_, e)| e.missing);
        if v.first().is_some_and(|(_, e)| !e.missing) {
            return Ok(v);
        }
    }
    Ok(vec![])
}

/// The Limine that reads the configuration `conf` and takes LoaderEntryOneShot.
fn limine_for<T: Tree>(t: &T, conf: &str) -> Result<Option<String>, T::Error> {
    for file in limine::programs(conf) {
        let beside = format!("{}/limine.conf", file.rsplit_once('/').map_or("", |f| f.0));
        // It reads the one beside it first.
        if beside != conf && t.find(&beside)?.is_some() {
            continue;
        }
        let Some(at) = t.find(&file)? else { continue };
        if t.open(&at).and_then(|mut f| takes_one_shot(&mut f)).or_else(|e| t.no_uki(e).map(|()| false))? {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

/// Whether an entry is from a Limine configuration, by the name or path of the file it is in.
pub fn is_limines(conf: &str) -> bool {
    conf.ends_with(LIMINE_CONF)
}

fn takes_one_shot(f: &mut impl Source) -> io::Result<bool> {
    Ok(is_limine(f)? == [true; 2])
}

/// Whether the EFI program `f` is a [`limine`], and has the name of LoaderEntryOneShot.
pub(crate) fn is_limine(f: &mut impl Source) -> io::Result<[bool; 2]> {
    const MARK: &[u8] = b"++CONFIG_B2SUM_SIGNATURE++";
    const SECTION_MAX: u64 = 1 << 20;
    let var: Vec<u8> = "LoaderEntryOneShot".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut has = [false; 2];
    for s in uki::sections(f)?.iter().filter(|s| s.name != ".text" && s.len <= SECTION_MAX) {
        let mut b = vec![0; s.len as usize];
        f.read_at(s.at, &mut b)?;
        for (has, want) in has.iter_mut().zip([MARK, &var]) {
            *has |= b.windows(want.len()).any(|w| w == want);
        }
    }
    Ok(has)
}

/// What the file of an entry's `efi` is.
enum Boots {
    Program,
    Uki(Info),
    Neither,
}

fn program_or_uki<T: Tree>(t: &T, at: &T::At, profile: u32) -> Result<Boots, T::Error> {
    let look = |mut f: T::Open| match uki::program(&mut f)? {
        true => Ok(Boots::Program),
        false => uki::info_at(&mut f, profile).map(Boots::Uki),
    };
    t.open(at).and_then(look).or_else(|e| t.no_uki(e).map(|()| Boots::Neither))
}

/// UKIs found on their own, as systemd-boot finds them: an entry for each profile whose conditions hold and whose
/// os-release names it.
fn type2s<T: Tree>(t: &T, texts: &mut usize, v: &mut List<T::At>) -> Result<(), T::Error> {
    for d in UKI_DIRS {
        for (name, at) in t.list(d, "efi")?.unwrap_or_default() {
            let Some((boots, efi)) = t.uki(&at) else { continue };
            let mut f = match t.open(&boots) {
                Ok(f) => f,
                Err(e) => {
                    t.no_uki(e)?;
                    continue;
                }
            };
            let mut info = |n| uki::info_at(&mut f, n).map(Some).or_else(|e| t.no_uki(e).map(|()| None));
            let Some(first) = info(0)? else { continue };
            for n in 0..first.profiles {
                let Some(info) = info(n)? else { continue };
                if !fits(info.texts(), texts) {
                    return t.left_out(&at, Left::Texts, TOO_MUCH);
                }
                let Some(e) = type2(info, n, |k| t.state(k)) else { continue };
                let found = Found {
                    at: at.clone(),
                    name: name.clone(),
                    boots: Some(boots.clone()),
                    implied: true,
                    alone: true,
                };
                v.push((found, Entry { efi: Some(efi.clone()), tries: counter(&name).1, ..e }));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::TEXTS_MAX;
    use super::*;
    use alloc::string::ToString;

    /// Files by their paths; `strict` as psboot-stub reads them, else as psboot's Linux.
    #[derive(Default)]
    struct Files {
        strict: bool,
        files: Vec<(String, Vec<u8>)>,
    }

    struct Bytes(Vec<u8>);

    impl Source for Bytes {
        fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<()> {
            let b = self.0.get(at as usize..).and_then(|b| b.get(..buf.len()));
            buf.copy_from_slice(b.ok_or(io::Error::new(io::ErrorKind::InvalidData, "short".to_string()))?);
            Ok(())
        }
    }

    impl Files {
        fn with(strict: bool, files: &[(&str, &[u8])]) -> Files {
            Files { strict, files: files.iter().map(|(p, b)| (p.to_string(), b.to_vec())).collect() }
        }

        fn get(&self, at: &str) -> Option<Vec<u8>> {
            self.files.iter().find(|(p, _)| p == at).map(|(_, b)| b.clone())
        }

        fn strictly(&self, why: &'static str) -> Result<(), &'static str> {
            if self.strict { Err(why) } else { Ok(()) }
        }

        /// The entries' names, and the path each boots.
        fn entries(&self) -> Result<Vec<(String, Option<String>)>, &'static str> {
            let v = entries(self, &mut TEXTS_MAX.clone())?;
            Ok(v.into_iter().map(|(f, _)| (f.name, f.boots)).collect())
        }
    }

    impl Tree for Files {
        type At = String;
        type Open = Bytes;
        type Error = &'static str;

        fn list(&self, dir: &str, ext: &str) -> Result<Option<Vec<(String, String)>>, &'static str> {
            let of = |p: &String| p.strip_prefix(dir)?.strip_prefix('/').map(|n| (n.to_string(), p.clone()));
            let all: Vec<_> = self.files.iter().filter_map(|(p, _)| of(p)).collect();
            Ok((!all.is_empty()).then(|| all.into_iter().filter(|(n, _)| super::super::entry_file(n, ext)).collect()))
        }

        fn text(&self, at: &String, _: u64) -> Result<String, String> {
            String::from_utf8(self.get(at).unwrap()).map_err(|e| e.to_string())
        }

        fn find(&self, path: &str) -> Result<Option<String>, &'static str> {
            let path = path.trim_start_matches('/');
            Ok([format!("boot/{path}"), path.to_string()].into_iter().find(|p| self.get(p).is_some()))
        }

        fn uki(&self, at: &String) -> Option<(String, String)> {
            Some((at.clone(), format!("/{at}")))
        }

        fn open(&self, at: &String) -> io::Result<Bytes> {
            Ok(Bytes(self.get(at).unwrap()))
        }

        fn grubenv(&self) -> Result<Vec<(String, String)>, &'static str> {
            Ok(vec![("a".into(), "b".into())])
        }

        fn state(&self, _: &str) -> bool {
            false
        }

        fn is(&self, id: &str) -> bool {
            id == "own"
        }

        fn left_out(&self, _: &String, left: Left, _: &str) -> Result<(), &'static str> {
            match left {
                Left::Bad => Ok(()),
                Left::Unread => self.strictly("unread"),
                Left::Texts => self.strictly("texts"),
            }
        }

        fn no_uki(&self, _: io::Error) -> Result<(), &'static str> {
            Ok(())
        }

        fn keeps_missing(&self) -> Result<bool, &'static str> {
            self.strictly("missing").map(|()| true)
        }
    }

    /// A PE with these sections.
    fn pe(sections: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = vec![0u8; 0x40 + 24];
        b[..2].copy_from_slice(b"MZ");
        b[0x3c] = 0x40;
        b[0x40..0x44].copy_from_slice(b"PE\0\0");
        b[0x46] = sections.len() as u8;
        let mut at = b.len() + 40 * sections.len();
        for (name, data) in sections {
            let mut s = [0u8; 40];
            s[..name.len()].copy_from_slice(name.as_bytes());
            for (i, n) in [(8, data.len()), (16, data.len()), (20, at)] {
                s[i..i + 4].copy_from_slice(&(n as u32).to_le_bytes());
            }
            b.extend(s);
            at += data.len();
        }
        sections.iter().for_each(|(_, d)| b.extend(*d));
        b
    }

    #[test]
    fn what_each_entry_boots() {
        let uki = pe(&[(".osrel", b"ID=os"), (".cmdline", b"ro"), (".linux", b"K")]);
        let program = pe(&[(".text", b"code")]);
        let t = Files::with(
            true,
            &[
                ("loader/entries/a.conf", b"linux /$a\noptions x=$a"),
                ("loader/entries/b.conf", b"uki /EFI/os.efi\nsort-key b"),
                ("loader/entries/c.conf", b"efi /shell.efi"),
                ("loader/entries/d.conf", b"uki-url http://x/y.efi"),
                ("loader/entries/e.conf", b"efi /text"),
                ("loader/entries/none.conf", b"title None"),
                ("b", b"K"),
                ("text", b"no PE"),
                ("EFI/os.efi", &uki),
                ("shell.efi", &program),
                ("EFI/Linux/f+3.efi", &uki),
                ("EFI/Linux/shell.efi", &program),
            ],
        );
        let v = entries(&t, &mut TEXTS_MAX.clone()).unwrap();
        let got: Vec<_> = v
            .iter()
            .map(|(f, e)| {
                (&f.name[..], f.boots.as_deref(), f.implied, f.alone, e.program, e.options.join(" "), e.tries)
            })
            .collect();
        let no = String::new;
        assert_eq!(
            got,
            [
                ("b.conf", Some("EFI/os.efi"), true, false, false, "ro".into(), None),
                ("f+3.efi", Some("EFI/Linux/f+3.efi"), true, true, false, "ro".into(), Some((3, 0))),
                ("e.conf", Some("text"), true, false, false, no(), None),
                ("d.conf", None, true, false, false, no(), None),
                ("c.conf", Some("shell.efi"), true, false, true, no(), None),
                ("a.conf", Some("b"), false, false, false, "x=b".into(), None),
            ]
        );
    }

    /// What does not read, and a kernel that is not there: left out or last, or the end of the walk.
    #[test]
    fn strict_or_not() {
        let mut t = Files::with(
            false,
            &[
                ("boot/loader/entries/b.conf", b"linux /gone"),
                ("boot/loader/entries/a.conf", b"linux /k"),
                ("boot/k", b"K"),
            ],
        );
        // Only the first directory for them counts.
        t.files.push(("loader/entries/z.conf".into(), b"linux /k".to_vec()));
        let a = || ("a.conf".to_string(), Some("boot/k".to_string()));
        assert_eq!(t.entries(), Ok(vec![a(), ("b.conf".into(), None)]));
        t.strict = true;
        assert_eq!(t.entries(), Err("missing"));
        t.files[0].1 = vec![0xff];
        assert_eq!(t.entries(), Err("unread"));
        t.strict = false;
        assert_eq!(t.entries(), Ok(vec![a()]));
    }

    /// Limine's entries, and a UKI it has none for; none of them beside entry files.
    #[test]
    fn a_limine_configuration() {
        let uki = pe(&[(".osrel", b"ID=os"), (".cmdline", b"ro"), (".linux", b"K")]);
        let psboot = pe(&[(".osrel", b"ID=psboot"), (".linux", b"K")]);
        let conf = "default_entry: 3\n/psboot\nprotocol: efi\npath: boot():/psboot.efi\n\
                    /UKI\nprotocol: efi\npath: boot():/EFI/Linux/a.efi\ncmdline: rw\n\
                    /Linux\nprotocol: linux\npath: boot():/k\nmodule_path: guid(own):/i\ncmdline: x\n\
                    /Gone\nprotocol: linux\npath: boot():/gone\n\
                    /Another disk's\nprotocol: linux\npath: guid(other):/k\n\
                    /Kernel\nprotocol: limine\npath: boot():/k\n\
                    /Windows\nprotocol: efi\npath: boot():/EFI/Microsoft/Boot/bootmgfw.efi\n\
                    /Tool\nprotocol: efi\npath: boot():/tool.efi\n";
        let mut t = Files::with(
            false,
            &[
                ("EFI/limine/limine.conf", b"/Old\nprotocol: linux\npath: boot():/old\n"),
                ("limine.conf", conf.as_bytes()),
                ("k", b"K"),
                ("psboot.efi", &psboot),
                ("tool.efi", &pe(&[(".text", b"code")])),
                ("EFI/Linux/a.efi", &uki),
                ("EFI/Linux/b.efi", &uki),
                ("EFI/Microsoft/Boot/bootmgfw.efi", b""),
            ],
        );
        let v = entries(&t, &mut TEXTS_MAX.clone()).unwrap();
        let got: Vec<_> = v
            .iter()
            .map(|(f, e)| {
                (e.id.as_deref(), f.boots.as_deref(), e.options.join(" "), e.initrd.len(), e.program, e.default)
            })
            .collect();
        assert_eq!(
            got,
            [
                (Some("uki"), Some("EFI/Linux/a.efi"), "rw".into(), 0, false, false),
                (Some("linux"), Some("k"), "x".into(), 1, false, true),
                (Some("tool"), Some("tool.efi"), "".into(), 0, true, false),
                (Some("gone"), None, "".into(), 0, false, false),
                (None, Some("EFI/Linux/b.efi"), "ro".into(), 0, false, false),
            ]
        );
        t.files.push(("loader/entries/a.conf".into(), b"linux /k".to_vec()));
        let names: Vec<_> = t.entries().unwrap().into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["b.efi", "a.efi", "a.conf"]);
    }

    /// A kernel for Limine: by the Limine that reads the configuration, if it takes LoaderEntryOneShot.
    #[test]
    fn what_limine_boots() {
        let var: Vec<u8> = "LoaderEntryOneShot".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mark = b"++CONFIG_B2SUM_SIGNATURE++0000";
        let limine = pe(&[(".text", b"code"), (".rdata", mark), (".data", &var)]);
        let old = pe(&[(".rdata", mark)]);
        let conf = b"/OS\n//A kernel\nprotocol: limine\npath: boot():/k\nmodule_path: guid(other):/m\ncmdline: x\n\
                     //Gone\nprotocol: limine\npath: boot():/gone\n//Else\nprotocol: new\npath: boot():/k\n";
        let by = |files: &[(&str, &[u8])]| {
            let t = Files::with(true, &[files, &[("k", b"K")]].concat());
            let v = entries(&t, &mut TEXTS_MAX.clone()).unwrap();
            assert!(v.iter().all(|(_, e)| e.program && e.options.is_empty() && !e.missing));
            v.into_iter().map(|(f, e)| (e.one_shot.unwrap(), f.boots.unwrap())).collect::<Vec<_>>()
        };
        let [at_hand, removable] = ["limine_", "BOOT"].map(|n| {
            let dir = if n == "BOOT" { "EFI/BOOT" } else { "EFI/limine" };
            format!("{dir}/{n}{}.efi", super::super::ARCH)
        });
        let kernel = |by: &str| vec![("\\OS/\\A kernel".to_string(), by.to_string())];
        assert_eq!(by(&[("limine.conf", conf), (&at_hand, &old), (&removable, &limine)]), kernel(&removable));
        assert_eq!(by(&[("limine.conf", conf), (&at_hand, &limine), (&removable, &limine)]), kernel(&at_hand));
        // Another reads the one beside it, or is not there.
        assert_eq!(by(&[("EFI/limine/limine.conf", conf), (&removable, &limine)]), []);
        assert_eq!(by(&[("limine.conf", conf), ("EFI/BOOT/limine.conf", b"/x\n"), (&removable, &limine)]), []);
        assert_eq!(by(&[("EFI/BOOT/limine.conf", conf), (&removable, &limine)]), kernel(&removable));
    }

    /// One long file by many names, and a short one by more.
    #[test]
    fn many_entries() {
        let long = [&b"linux /k\n#"[..], &[b'x'; 60 << 10]].concat();
        for (text, n, most) in [(&long[..], 2000, 220), (b"linux /k", 2000, 1024), (b"linux /k", 300, 300)] {
            let names: Vec<_> = (0..n).map(|n| format!("loader/entries/{n}.conf")).collect();
            let files: Vec<_> = names.iter().map(|n| (&n[..], text)).chain([("k", &b"K"[..])]).collect();
            let v = Files::with(false, &files).entries().unwrap();
            assert!(v.len() <= most && v.len() > most * 9 / 10, "{} of {n}", v.len());
            assert_eq!(Files::with(true, &files).entries().is_err(), n > most);
        }
    }

    /// Small files whose profiles each take the base's texts.
    #[test]
    fn many_ukis_with_many_profiles() {
        let line = vec![b'x'; 60 << 10];
        let mut parts: Vec<(&str, &[u8])> = vec![(".osrel", b"ID=os"), (".cmdline", &line), (".linux", b"K")];
        parts.extend([(".profile", &b"ID=p"[..]); 90]);
        let uki = pe(&parts);
        let names: Vec<_> = (0..5).map(|n| format!("EFI/Linux/{n}.efi")).collect();
        let files: Vec<_> = names.iter().map(|n| (&n[..], &uki[..])).collect();
        assert_eq!(Files::with(true, &files).entries(), Err("texts"));
        let v = Files::with(false, &files).entries().unwrap();
        assert!(v.len() > 90 && v.len() < 300, "{}", v.len());
    }
}
