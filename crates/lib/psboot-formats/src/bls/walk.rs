//! The entries of a file system, found and read as systemd-boot does, by psboot's Linux and psboot-stub alike.
use super::{
    ENTRY_DIRS, ENTRY_MAX, Entry, UKI_DIRS, VARS_MAX, counter, fits, grub_vars, has_grub_vars, parse_with, sort_by,
    type2, with_uki,
};
use crate::io;
use crate::uki::{self, Info, Source};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A file system as who reads its entries sees it. An error ends the walk.
pub trait Tree {
    /// Where a file is.
    type At: Clone + Default;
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
    /// Names in the entry in `at` that GRUB's environment block does not set.
    fn unset(&self, _at: &Self::At, _names: Vec<String>) {}
    /// LoaderDeviceURL.
    fn device_url(&self) -> Option<String> {
        None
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
    type2s(t, texts, &mut v)?;
    sort_by(&mut v, |f| f.name.clone());
    Ok(v)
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
    for (name, at) in confs(t)? {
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
        let implied = e.options.is_empty();
        let mut boots = None;
        if let Some(path) = e.efi.as_ref().filter(|_| e.linux.is_empty()).or(Some(&e.linux).filter(|l| !l.is_empty())) {
            boots = t.find(path)?;
            e.missing = boots.is_none();
            if e.missing && !t.keeps_missing()? {
                continue;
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
            len += info.as_ref().map_or(0, Info::texts);
            e = with_uki(e, info);
        }
        if !fits(len, texts) {
            t.left_out(&at, Left::Texts, TOO_MUCH)?;
            break;
        }
        v.push((Found { at, name, boots, implied, alone: false }, e));
    }
    Ok(v)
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
    use alloc::format;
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
