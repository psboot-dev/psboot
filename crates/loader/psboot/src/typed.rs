//! What is typed to boot, at the command line or in an entry's editor: GRUB's `linux` and `initrd`, and `uki`
//! for a unified kernel image, their files on the root mounted on /mnt. Under Secure Boot none of it is taken.
use crate::boot::Edited;
use crate::scratch;
use psboot_core::{bls, uki};
use psboot_formats::cpio;
use psboot_formats::editor::{self, Line};
use psboot_rt::MNT;
use std::fs;
use std::path::{Path, PathBuf};

/// The commands here.
const WORDS: [&str; 3] = ["linux", "initrd", "uki"];

pub(crate) const REFUSED: &str = "Secure Boot: only the menu's entries boot, as they are";

#[derive(Default)]
pub(crate) struct Typed {
    /// The disk mounted on /mnt, when the files are on it; without one they are in psboot's initramfs.
    pub root: Option<PathBuf>,
    linux: Option<(PathBuf, Vec<String>)>,
    initrd: Vec<PathBuf>,
    /// The file the last `linux` or `uki` names.
    named: PathBuf,
}

impl Typed {
    fn file(&self, f: &str) -> Result<PathBuf, String> {
        let at = match self.root {
            Some(_) => Path::new(MNT).join(f.trim_start_matches('/')),
            None => PathBuf::from(f),
        };
        if at.is_file() { Ok(at) } else { Err(editor::no_file(f)) }
    }

    /// Drops what `linux`, `initrd` and `uki` named, which was on another root; whether there was any.
    #[cfg_attr(not(feature = "commands"), allow(dead_code))]
    pub fn forget(&mut self) -> bool {
        let root = self.root.take();
        let old = std::mem::replace(self, Typed { root, ..Default::default() });
        old.linux.is_some() || !old.initrd.is_empty()
    }

    /// `word`, when it is one of the commands here, with what follows it; None for another. `locked`: under
    /// Secure Boot, when it is refused.
    #[cfg_attr(not(feature = "commands"), allow(dead_code))]
    pub fn command(&mut self, word: &str, rest: &str, locked: bool) -> Option<Result<(), String>> {
        if !WORDS.contains(&word) {
            return None;
        }
        Some(if locked { Err(REFUSED.into()) } else { editor::line(word, rest, &[""; 0]).and_then(|l| self.take(l)) })
    }

    fn take(&mut self, line: Line) -> Result<(), String> {
        let (word, file, args) = match line {
            // As GRUB's: one command names every initrd, and replaces what an earlier one named.
            Line::Initrd(all) => {
                self.initrd = all.into_iter().map(|f| self.file(f)).collect::<Result<_, _>>()?;
                return Ok(());
            }
            Line::Boots(word, file, args) => (word, self.file(file)?, args),
        };
        self.named = file.clone();
        let kernel = match word {
            "uki" => {
                let (kernel, initrd) =
                    uki::split(&file, Path::new(psboot_rt::SCRATCH)).map_err(|e| format!("{}: {e}", file.display()))?;
                self.initrd = vec![initrd];
                kernel
            }
            _ => file,
        };
        self.linux = Some((kernel, args.split_whitespace().map(String::from).collect()));
        Ok(())
    }

    /// The kernel, its initramfs and its arguments, as `boot` boots them.
    pub fn files(&self, locked: bool) -> Result<(PathBuf, PathBuf, Vec<String>), String> {
        if locked {
            return Err(REFUSED.into());
        }
        let (kernel, options) = self.linux.clone().ok_or(editor::NO_LINUX)?;
        let initrd = match &self.initrd[..] {
            [] => no_initrd()?,
            [one] => one.clone(),
            all => bls::joined(all, Path::new(scratch::TYPED_INITRDS)).map_err(|e| format!("initrd: {e}"))?,
        };
        Ok((kernel, initrd, options))
    }
}

/// An empty cpio, which kexec takes for no initramfs.
pub(crate) fn no_initrd() -> Result<PathBuf, String> {
    let none = PathBuf::from(scratch::NO_INITRD);
    fs::write(&none, cpio::EMPTY).map_err(|e| format!("{}: {e}", none.display()))?;
    Ok(none)
}

/// What an entry's lines boot, as its editor has them, each one of the commands here, their files on `root`. `had`: the
/// files its lines named, which may have spaces.
pub(crate) fn lines(root: Option<PathBuf>, lines: &[String], had: &[String], locked: bool) -> Result<Edited, String> {
    let mut t = Typed { root, ..Default::default() };
    for l in editor::lines(lines, &WORDS, had)? {
        if locked {
            return Err(REFUSED.into());
        }
        t.take(l)?;
    }
    Ok(Edited { files: t.files(locked)?, named: t.named })
}

/// The files an entry's lines name, as a plugin's `fetch` takes them: every one of an initrd line, the one of another.
pub(crate) fn named(lines: &[String], had: &[String]) -> Vec<String> {
    let all = editor::lines(lines, &WORDS, had).into_iter().flatten().flat_map(|l| match l {
        Line::Initrd(all) => all,
        Line::Boots(_, file, _) => vec![file],
    });
    all.map(String::from).collect()
}

/// Tab in a line of one of the commands here: the commands, then the file after one, on `root`.
pub(crate) fn complete(before: &str, root: &Path) -> Vec<String> {
    match before.split_once(char::is_whitespace) {
        None => WORDS.iter().filter(|w| w.starts_with(before)).map(|w| w.to_string()).collect(),
        Some((word, rest)) if WORDS.contains(&word) && !rest.trim_start().contains(char::is_whitespace) => {
            files(root, root, rest.trim_start())
        }
        _ => vec![],
    }
}

/// The files `word` may be the start of: the ones in its directory whose names start as it ends, a directory
/// with a / after it. A `word` that starts with / is below `root`, another below `dir`.
pub(crate) fn files(root: &Path, dir: &Path, word: &str) -> Vec<String> {
    let (path, name) = word.rfind('/').map_or(("", word), |i| word.split_at(i + 1));
    let at = if word.starts_with('/') { root.join(path.trim_start_matches('/')) } else { dir.join(path) };
    let found = fs::read_dir(at).into_iter().flatten().flatten().filter_map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        // A hidden one when its dot is typed.
        let fits = n.starts_with(name) && (name.starts_with('.') || !n.starts_with('.'));
        fits.then(|| format!("{path}{n}{}", if e.path().is_dir() { "/" } else { "" }))
    });
    let mut found: Vec<String> = found.collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("psboot-{name}-{}", std::process::id()));
        fs::create_dir_all(d.join("boot/loader")).unwrap();
        for f in ["boot/vmlinuz-1", "boot/vmlinuz-2", "boot/initrd.img", "boot/.hidden"] {
            fs::write(d.join(f), "").unwrap();
        }
        d
    }

    #[test]
    fn linux_and_initrd() {
        let d = dir("typed");
        let (k, i) = (d.join("boot/vmlinuz-1"), d.join("boot/initrd.img"));
        let mut t = Typed::default();
        assert_eq!(t.command("ls", "", false), None);
        assert_eq!(t.files(false), Err("no linux yet".into()));
        assert_eq!(t.command("linux", "", false), Some(Err("linux <file> [<argument>...]".into())));
        assert_eq!(t.command("initrd", "", false), Some(Err("initrd <file>".into())));
        assert_eq!(t.command("linux", "/no/kernel quiet", false), Some(Err("/no/kernel: no such file".into())));
        // Not a unified kernel image.
        assert!(t.command("uki", &k.display().to_string(), false).is_some_and(|r| r.is_err()));
        assert_eq!(t.command("linux", &format!("{}  root=/dev/vda1 rw ", k.display()), false), Some(Ok(())));
        assert_eq!(t.command("initrd", &i.display().to_string(), false), Some(Ok(())));
        assert_eq!(t.files(false), Ok((k.clone(), i.clone(), vec!["root=/dev/vda1".to_string(), "rw".into()])));
        let two = format!("{} {}", i.display(), d.join("boot/vmlinuz-2").display());
        assert_eq!(t.command("initrd", &two, false), Some(Ok(())));
        assert_eq!(t.initrd.len(), 2);
        assert_eq!(t.command("initrd", &i.display().to_string(), false), Some(Ok(())));
        assert_eq!(t.initrd, [i]);
        t.root = Some("/dev/vda1".into());
        assert_eq!([t.forget(), t.forget()], [true, false]);
        assert_eq!((t.files(false), t.root), (Err("no linux yet".into()), Some("/dev/vda1".into())));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn secure_boot_takes_nothing() {
        let d = dir("locked");
        let k = d.join("boot/vmlinuz-1").display().to_string();
        let mut t = Typed::default();
        for word in WORDS {
            assert_eq!(t.command(word, &k, true), Some(Err(REFUSED.into())), "{word}");
        }
        // Nothing was taken, and what was taken before does not boot either.
        assert_eq!(t.files(false), Err("no linux yet".into()));
        assert_eq!(t.command("linux", &k, false), Some(Ok(())));
        assert_eq!(t.command("initrd", &k, false), Some(Ok(())));
        assert_eq!(t.files(true), Err(REFUSED.into()));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn edited_lines() {
        let d = dir("lines");
        let (k, i) = (d.join("boot/vmlinuz-2"), d.join("boot/initrd.img"));
        let entry = [format!(" linux {}  quiet rw", k.display()), String::new(), format!("initrd {}", i.display())];
        assert_eq!(named(&entry, &[]), [k.display().to_string(), i.display().to_string()]);
        let files = (k.clone(), i.clone(), vec!["quiet".to_string(), "rw".into()]);
        assert_eq!(lines(None, &entry, &[], false), Ok(Edited { files, named: k }));
        let two = ["uki /a.efi quiet".to_string(), "initrd /one.img  /two.img".into()];
        assert_eq!(named(&two, &[]), ["/a.efi", "/one.img", "/two.img"]);
        // The entry's own kernel by a name with a space, as its line shows it.
        let spaced = d.join("boot/my os");
        fs::write(&spaced, "").unwrap();
        let had = [spaced.display().to_string()];
        let own = [format!("linux {} quiet", had[0]), entry[2].clone()];
        assert_eq!(named(&own, &had)[0], had[0]);
        let files = (spaced.clone(), i, vec!["quiet".to_string()]);
        assert_eq!(lines(None, &own, &had, false), Ok(Edited { files, named: spaced }));
        for (bad, why) in [
            ("insmod evil", "insmod: only linux, initrd and uki here"),
            ("linux /no/kernel", "/no/kernel: no such file"),
            ("initrd", "initrd <file>"),
        ] {
            assert_eq!(lines(None, &[entry[0].clone(), bad.into()], &[], false), Err(why.into()));
        }
        assert_eq!(lines(None, &[], &[], false), Err("no linux yet".into()));
        // Under Secure Boot an edited entry does not boot, whatever its lines.
        assert_eq!(lines(None, &entry, &[], true), Err(REFUSED.into()));
        assert_eq!(lines(None, &[], &[], true), Err(REFUSED.into()));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn completes_files() {
        let d = dir("files");
        let root = Path::new("/");
        assert_eq!(files(root, &d, ""), ["boot/"]);
        assert_eq!(files(root, &d, "boot/"), ["boot/initrd.img", "boot/loader/", "boot/vmlinuz-1", "boot/vmlinuz-2"]);
        assert_eq!(files(root, &d, "boot/vm"), ["boot/vmlinuz-1", "boot/vmlinuz-2"]);
        assert_eq!(files(root, &d, "boot/."), ["boot/.hidden"]);
        assert_eq!(files(root, &d, "none/x"), Vec::<String>::new());
        // From the top: below the root, as `linux` takes its file.
        assert_eq!(files(&d, &d, "/boot/i"), ["/boot/initrd.img"]);
        assert_eq!(complete("linux /boot/l", &d), ["/boot/loader/"]);
        assert_eq!(complete("initrd  /boot/i", &d), ["/boot/initrd.img"]);
        // Not a kernel's arguments, and not another command's.
        assert_eq!(complete("linux /boot/vmlinuz-1 /bo", &d), Vec::<String>::new());
        assert_eq!(complete("cat /bo", &d), Vec::<String>::new());
        assert_eq!((complete("i", &d), complete("", &d).len()), (vec!["initrd".to_string()], 3));
        fs::remove_dir_all(d).unwrap();
    }
}
