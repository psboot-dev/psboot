//! `config` in psboot's directory ([`crate::home`]): kernel command line words. [`crate::cmdline`] puts them after
//! the kernel's own words, so they win. When psboot is locked down, the kernel's words come last and win instead.
//! The menu's `set` and `unset` change them for this boot, `save` writes them.
use crate::disk::{mount_at, umount};
use psboot_blk::probe::probe;
use psboot_formats::loader::config_words;
use psboot_rt::{key_value, text};
use std::ffi::{CStr, OsStr};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

struct Config {
    /// The file system's device, and the file on it.
    dev: PathBuf,
    file: PathBuf,
    /// The file system's UUID: another disk may get the node's name. None for a directory.
    uuid: Option<String>,
    words: Vec<String>,
    /// Why the file there was not read: `save` does not write over it.
    unread: Option<String>,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
/// Words for this boot only, from PsbootOptionsOneShot; after the file's, so they win.
static ONCE: Mutex<Vec<String>> = Mutex::new(Vec::new());

const NONE: &str = "psboot's directory was not found";
/// The most bytes of config.
const FILE_MAX: u64 = 64 << 10;

/// Where its file system is mounted to write the file.
const AT: &CStr = c"/run/psboot-config";

/// A command line word's key.
pub fn key(w: &str) -> &str {
    key_value(w).0
}

/// Every `psboot.<key>` option the config takes: psboot's, and those of the plugins it has built in.
pub const OPTIONS: [&str; 19] = [
    "root",
    "entry",
    "menu",
    "wait",
    "shell",
    "count",
    "theme",
    "text_theme",
    "ui",
    "rotate",
    "keymap",
    "kexec_device_timeout",
    "disk_first",
    "direct",
    "url",
    "handoff",
    "remote",
    "uefi",
    "mkdir",
];

/// The ones the config comes too late for: only the kernel's command line sets them.
pub const KERNEL_ONLY: [&str; 5] = ["dir", "open", "quiet", "logo_log", "screen_top_offset"];

/// `w` with `psboot.` when its key is one of `options`.
pub fn word_of(w: &str, options: &[&str]) -> String {
    if options.contains(&key(w)) { format!("psboot.{w}") } else { w.into() }
}

/// [`word_of`] for a word to set: an error for a [`KERNEL_ONLY`] one.
pub fn word_to_set(w: &str, options: &[&str]) -> Result<String, String> {
    let w = word_of(w, options);
    match key(&w).strip_prefix("psboot.").is_some_and(|k| KERNEL_ONLY.contains(&k)) {
        true => Err(format!("{}: only on the kernel command line", key(&w))),
        false => Ok(w),
    }
}

/// psboot's directory is `dir` on `dev`, which is mounted on `root`: the config there, or one to write there,
/// the first time.
pub fn found(dev: &Path, root: &Path, dir: Option<&Path>) {
    let mut c = CONFIG.lock().unwrap();
    if let (None, Some(dir)) = (&*c, dir) {
        let file = dir.join("config");
        let (words, unread) = read(&root.join(&file));
        if let Some(why) = &unread {
            psboot_rt::log!("{}: not read: {why}", file.display());
        }
        *c = Some(Config { dev: dev.into(), file, uuid: uuid(dev), words, unread });
    }
}

fn uuid(dev: &Path) -> Option<String> {
    probe(dev).map(|f| f.uuid)
}

/// An error when the file system on `dev` is not the one with the UUID `was`.
fn same(dev: &Path, was: &Option<String>) -> io::Result<()> {
    if uuid(dev) == *was {
        return Ok(());
    }
    Err(io::Error::other(format!("{} is not the file system with psboot's directory any more", dev.display())))
}

/// The file's words, none when there is no file; and why not when it is there but was not read.
fn read(file: &Path) -> (Vec<String>, Option<String>) {
    match psboot_rt::read_text(file, FILE_MAX) {
        Ok(t) => (config_words(&t).map(String::from).collect(), None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (vec![], None),
        Err(e) => (vec![], Some(e.to_string())),
    }
}

pub fn words() -> Vec<String> {
    CONFIG.lock().unwrap().as_ref().map(|c| c.words.clone()).unwrap_or_default()
}

/// In place of the first word with the same key, the others with it gone; else at the end.
pub fn put(ws: &mut Vec<String>, w: &str) {
    change_in(ws, key(w), Some(w));
}

pub fn set(w: &str) -> Result<(), String> {
    let mut c = CONFIG.lock().unwrap();
    put(&mut c.as_mut().ok_or(NONE)?.words, w);
    Ok(())
}

/// A word for this boot only; `save` leaves it out.
pub fn once(w: &str) {
    put(&mut ONCE.lock().unwrap(), w);
}

pub fn once_words() -> Vec<String> {
    ONCE.lock().unwrap().clone()
}

pub fn unset(k: &str) -> bool {
    let mut c = CONFIG.lock().unwrap();
    let Some(Config { words: ws, .. }) = c.as_mut() else { return false };
    let n = ws.len();
    ws.retain(|x| key(x) != k);
    ws.len() != n
}

/// `write` on `c`'s file system, mounted on [`AT`] for it: not when its file was not read, or the device is
/// another file system's now.
fn mounted<T>(c: &Config, write: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    if let Some(why) = &c.unread {
        return Err(io::Error::other(format!("{} was not read ({why}): not written over", c.file.display())));
    }
    same(&c.dev, &c.uuid)?;
    fs::create_dir_all(text(AT))?;
    mount_at(&c.dev, text(AT), 0)?;
    let r = write(Path::new(text(AT)));
    umount(AT);
    r
}

/// Writes the file; returns it and its device.
pub fn save() -> io::Result<(PathBuf, PathBuf)> {
    let c = CONFIG.lock().unwrap();
    let c = c.as_ref().ok_or_else(|| io::Error::other(NONE))?;
    let data = c.words.join(" ") + "\n";
    mounted(c, |top| parent_in(top, &c.file).and_then(|()| replace(&top.join(&c.file), data.as_bytes())))?;
    Ok((c.file.clone(), c.dev.clone()))
}

/// Writes the file with only the words of these keys changed, all or none, as [`save`] writes it: a key's word in
/// place of the first with that key, else at the end; without a word, none. The file's other words are kept as they are
/// on the disk, and words `set` changed for this boot stay unwritten. Returns the file and its device; none when it had
/// that already.
pub fn save_words(words: &[(&str, Option<String>)]) -> io::Result<Option<(PathBuf, PathBuf)>> {
    let one = |k: &str, w: &str| key(w) == k && w.split_whitespace().count() == 1;
    if let Some((k, _)) = words.iter().find(|(k, w)| w.as_ref().is_some_and(|w| !one(k, w))) {
        return Err(io::Error::other(format!("not one {k} word")));
    }
    let mut c = CONFIG.lock().unwrap();
    let c = c.as_mut().ok_or_else(|| io::Error::other(NONE))?;
    let changed = mounted(c, |top| change(top, &c.file, words))?;
    words.iter().for_each(|(k, w)| change_in(&mut c.words, k, w.as_deref()));
    Ok(changed.then(|| (c.file.clone(), c.dev.clone())))
}

/// [`save_words`] on `file` below `top` itself: whether it was written.
fn change(top: &Path, file: &Path, words: &[(&str, Option<String>)]) -> io::Result<bool> {
    let path = &top.join(file);
    let (mut ws, unread) = read(path);
    if let Some(why) = unread {
        return Err(io::Error::other(format!("{} was not read ({why}): not written over", path.display())));
    }
    let was = ws.clone();
    words.iter().for_each(|(k, w)| change_in(&mut ws, k, w.as_deref()));
    if ws == was {
        return Ok(false);
    }
    parent_in(top, file)?;
    replace(path, (ws.join(" ") + "\n").as_bytes())?;
    Ok(true)
}

/// The directories of `file` below `top`, made where they are not there; an error where one is a link.
pub(crate) fn parent_in(top: &Path, file: &Path) -> io::Result<()> {
    let names: Option<Vec<&OsStr>> = file
        .parent()
        .unwrap_or(Path::new(""))
        .components()
        .map(|c| if let Component::Normal(n) = c { Some(n) } else { None })
        .collect();
    let names =
        names.ok_or_else(|| io::Error::other(format!("{} is not below its file system's top", file.display())))?;
    crate::cpio::dirs_at(&fs::File::open(top)?, &names).map(drop)
}

fn change_in(ws: &mut Vec<String>, k: &str, word: Option<&str>) {
    let at = ws.iter().position(|x| key(x) == k).unwrap_or(ws.len());
    ws.retain(|x| key(x) != k);
    if let Some(w) = word {
        ws.insert(at.min(ws.len()), w.into());
    }
}

/// `path` with `data` in it, all or nothing: a new file of its mode renamed over it. Not through a link.
pub fn replace(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let dir = path.parent().filter(|d| fs::symlink_metadata(d).is_ok_and(|m| m.is_dir()));
    let dir = dir.ok_or_else(|| io::Error::other(format!("{} is not in a directory", path.display())))?;
    let was = fs::symlink_metadata(path);
    if was.as_ref().is_ok_and(|m| !m.is_file()) {
        return Err(io::Error::other(format!("{} is not a regular file", path.display())));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.new"));
    let _ = fs::remove_file(&tmp);
    let mut f = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(was.map_or(0o644, |m| m.permissions().mode() & 0o777))
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)?;
    let written = f.write_all(data).and_then(|()| f.sync_all()).and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    fs::File::open(dir)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        let d = std::env::temp_dir().join(format!("psboot-config-{}", std::process::id()));
        fs::create_dir_all(d.join("psboot")).unwrap();
        fs::write(d.join("psboot/config"), "psboot.menu=3 quiet\n").unwrap();
        // Only on its device; there the first time.
        found(Path::new("/dev/none"), &d, None);
        found(Path::new("/dev/esp"), &d, Some(Path::new("psboot")));
        found(Path::new("/dev/other"), &d, Some(Path::new("")));
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(CONFIG.lock().unwrap().as_ref().unwrap().file, Path::new("psboot/config"));
        set("psboot.menu=5").unwrap();
        set("amdgpu.dc=1").unwrap();
        assert!(unset("quiet") && !unset("quiet"));
        assert_eq!(super::words(), ["psboot.menu=5", "amdgpu.dc=1"]);
    }

    #[test]
    fn its_own_options_get_their_prefix() {
        let set = |w| word_to_set(w, &OPTIONS);
        assert_eq!(set("count=always").unwrap(), "psboot.count=always");
        assert_eq!(set("shell").unwrap(), "psboot.shell");
        assert_eq!(set("psboot.wait=5").unwrap(), "psboot.wait=5");
        assert_eq!(set("quiet").unwrap(), "quiet");
        assert_eq!(set("psboot.quiet=1").unwrap_err(), "psboot.quiet: only on the kernel command line");
        assert_eq!(set("psboot.dir=LABEL=x").unwrap_err(), "psboot.dir: only on the kernel command line");
    }

    #[test]
    fn another_disk_by_the_same_node_is_refused() {
        let f = std::env::temp_dir().join(format!("psboot-config-uuid-{}", std::process::id()));
        // What probe() reads of an ext4: inodes, the magic and the UUID.
        let ext4 = |id: u8| {
            let mut b = vec![0; 128 << 10];
            b[0x400] = 1;
            b[0x438..0x43a].copy_from_slice(&[0x53, 0xef]);
            b[0x468..0x478].fill(id);
            fs::write(&f, b).unwrap();
        };
        ext4(1);
        let was = uuid(&f);
        assert!(was.is_some() && same(&f, &was).is_ok());
        ext4(2);
        assert!(same(&f, &was).is_err());
        fs::remove_file(&f).unwrap();
        assert!(same(&f, &was).is_err());
        assert!(same(&std::env::temp_dir(), &uuid(&std::env::temp_dir())).is_ok(), "a directory");
    }

    #[test]
    fn put_leaves_one_word_of_its_key() {
        let mut ws: Vec<String> = ["psboot.menu=3", "quiet", "psboot.menu=4"].map(String::from).into();
        put(&mut ws, "psboot.menu=5");
        assert_eq!(ws, ["psboot.menu=5", "quiet"]);
        put(&mut ws, "rw");
        assert_eq!(ws, ["psboot.menu=5", "quiet", "rw"]);
    }

    #[test]
    fn a_file_not_read_is_not_an_empty_one() {
        let d = std::env::temp_dir().join(format!("psboot-config-read-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        assert_eq!(read(&d.join("config")), (vec![], None));
        fs::write(d.join("config"), "psboot.menu=3 quiet\n").unwrap();
        assert_eq!(read(&d.join("config")), (vec!["psboot.menu=3".into(), "quiet".into()], None));
        fs::write(d.join("config"), "#psboot.menu=3\nquiet # x\n").unwrap();
        assert_eq!(read(&d.join("config")).0, ["quiet"]);
        fs::write(d.join("config"), [b'a', 0xff]).unwrap();
        assert!(read(&d.join("config")).1.is_some());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn keys_and_values() {
        assert_eq!((key("a=b=c"), key("quiet"), key("=")), ("a", "quiet", ""));
        assert_eq!(
            [key_value("a=b=c"), key_value("quiet"), key_value("a=")],
            [("a", Some("b=c")), ("quiet", None), ("a", Some(""))]
        );
        // An option is the last word with its key that has a value.
        assert_eq!(psboot_rt::option_in("psboot.menu=3 menu=4 psboot.menu", "menu").as_deref(), Some("3"));
        assert_eq!(psboot_rt::option_in("psboot.menu=3 psboot.menu=", "menu").as_deref(), Some(""));
        assert_eq!(psboot_rt::option_in("psboot.menus=3 psboot.shell", "shell"), None);
    }

    #[test]
    fn one_word_written() {
        let d = std::env::temp_dir().join(format!("psboot-word-{}", std::process::id()));
        let rel = Path::new("psboot/config");
        let f = d.join(rel);
        let k = "psboot.theme";
        let text = || fs::read_to_string(&f).unwrap();
        let change = |k, w: Option<&str>| change(&d, rel, &[(k, w.map(String::from))]);
        fs::create_dir_all(&d).unwrap();
        // No file yet: nothing to take out, then one with the word alone.
        assert!(!change(k, None).unwrap() && !d.join("psboot").exists());
        assert!(change(k, Some("psboot.theme=dark")).unwrap());
        assert_eq!(text(), "psboot.theme=dark\n");
        // In its place among the others, a second one with its key gone; the same again writes nothing.
        fs::write(&f, "quiet psboot.theme=old psboot.menu=3 psboot.theme=x amdgpu.dc=1\n").unwrap();
        assert!(change(k, Some("psboot.theme=burg")).unwrap());
        assert_eq!(text(), "quiet psboot.theme=burg psboot.menu=3 amdgpu.dc=1\n");
        assert!(!change(k, Some("psboot.theme=burg")).unwrap());
        // Added at the end; then taken out for the default look.
        fs::write(&f, "quiet psboot.menu=3\n").unwrap();
        assert!(change(k, Some("psboot.theme=dark")).unwrap());
        assert_eq!(text(), "quiet psboot.menu=3 psboot.theme=dark\n");
        assert!(change(k, None).unwrap());
        assert_eq!(text(), "quiet psboot.menu=3\n");
        // Several at once.
        let words = [(k, Some("psboot.theme=dark".into())), ("psboot.menu", None)];
        assert!(super::change(&d, rel, &words).unwrap());
        assert_eq!(text(), "quiet psboot.theme=dark\n");
        // A file not read is not written over.
        fs::write(&f, [b'a', 0xff]).unwrap();
        assert!(change(k, Some("psboot.theme=dark")).is_err());
        assert_eq!(fs::read(&f).unwrap(), [b'a', 0xff]);
        fs::remove_dir_all(&d).unwrap();
        let refused = |w: &str| save_words(&[(k, Some(w.into()))]).unwrap_err().to_string();
        assert_eq!(["psboot.menu=3", "psboot.theme=a b"].map(refused), ["not one psboot.theme word"; 2]);
    }

    #[test]
    fn its_directory_is_made_through_no_link() {
        let d = std::env::temp_dir().join(format!("psboot-config-dirs-{}", std::process::id()));
        let (top, other) = (d.join("top"), d.join("other"));
        fs::create_dir_all(&top).unwrap();
        fs::create_dir_all(&other).unwrap();
        parent_in(&top, Path::new("EFI/psboot/config")).unwrap();
        assert!(top.join("EFI/psboot").is_dir());
        std::os::unix::fs::symlink(&other, top.join("psboot")).unwrap();
        assert!(parent_in(&top, Path::new("psboot/sub/config")).is_err());
        assert!(parent_in(&top, Path::new("../config")).is_err());
        assert!(!other.join("sub").exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn replaced_whole_and_not_through_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("psboot-replace-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("elsewhere"), "kept").unwrap();
        replace(&d.join("config"), b"one\n").unwrap();
        fs::set_permissions(d.join("config"), fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink("elsewhere", d.join(".config.new")).unwrap();
        replace(&d.join("config"), b"two\n").unwrap();
        assert_eq!(fs::read(d.join("config")).unwrap(), b"two\n");
        assert_eq!(fs::metadata(d.join("config")).unwrap().permissions().mode() & 0o777, 0o700);
        std::os::unix::fs::symlink("elsewhere", d.join("link")).unwrap();
        assert!(replace(&d.join("link"), b"x").is_err());
        std::os::unix::fs::symlink(".", d.join("dir")).unwrap();
        assert!(replace(&d.join("dir/config"), b"x").is_err());
        assert_eq!(fs::read(d.join("elsewhere")).unwrap(), b"kept");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 4);
        fs::remove_dir_all(d).unwrap();
    }
}
