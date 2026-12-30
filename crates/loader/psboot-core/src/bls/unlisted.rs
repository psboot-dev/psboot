//! A mounted root as [`unlisted`] reads it.
use super::{Mounted, file_id};
use psboot_formats::bls::Entry;
use psboot_formats::bls::unlisted::{self, CFG};
use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};

struct Root<'a>(Mounted<'a>, Option<&'a str>);

impl unlisted::Root for Root<'_> {
    type Id = (u64, u64);
    type Error = Infallible;

    fn text(&self, path: &str) -> Result<Option<String>, Infallible> {
        Ok(self.0.text(path))
    }

    fn boot(&self, keep: &dyn Fn(&str) -> bool) -> Result<Vec<String>, Infallible> {
        let all = self.0.real("boot").and_then(|d| fs::read_dir(d).ok()).into_iter().flatten().flatten();
        Ok(all.filter_map(|e| e.file_name().into_string().ok()).filter(|n| keep(n)).collect())
    }

    fn file(&self, path: &str) -> Result<Option<Self::Id>, Infallible> {
        Ok(self.0.real(path).filter(|f| f.is_file()).as_deref().and_then(file_id))
    }

    fn find(&self, path: &str) -> Result<Option<Self::Id>, Infallible> {
        Ok(self.0.resolve_in(path, self.1).as_deref().and_then(file_id))
    }
}

pub(super) fn entries(root: Mounted, uuid: &str, subvolume: Option<&str>) -> Vec<(PathBuf, Entry)> {
    let Ok(v) = unlisted::entries(&Root(root, subvolume), uuid, subvolume);
    v.into_iter().filter_map(|(at, e)| Some((root.real(at)?, e))).collect()
}

/// [`unlisted::default`] of the configuration `cfg`.
pub(super) fn default(
    root: Mounted,
    cfg: &Path,
    uuid: &str,
    list: &[(PathBuf, Entry)],
) -> Option<(String, Option<usize>)> {
    let mut all = psboot_bootcfg::grub::DIRS.iter().map(|d| format!("{d}/{CFG}"));
    let cfg = all.find(|c| root.real(c).as_deref() == Some(cfg))?;
    let Ok(default) = unlisted::default(&Root(root, None), &cfg, uuid, list.iter().map(|(_, e)| e));
    default
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_formats::bls::{loader_id, options};

    fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("psboot-unlisted-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for (f, text) in files {
            fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            fs::write(d.join(f), text).unwrap();
        }
        d
    }

    const CFG: &str = "menuentry 'Debian GNU/Linux' {
\tsearch --no-floppy --fs-uuid --set=root AAAA
\tlinux /boot/vmlinuz-6.1.0-18-amd64 root=UUID=aaaa ro quiet
\tinitrd /boot/initrd.img-6.1.0-18-amd64
}
submenu 'Advanced options' {
\tmenuentry 'Debian GNU/Linux, with Linux 6.1.0-18-amd64' {
\t\tlinux /boot/vmlinuz-6.1.0-18-amd64 root=UUID=aaaa ro quiet
\t\tinitrd /boot/initrd.img-6.1.0-18-amd64
\t}
\tmenuentry 'Debian GNU/Linux, with Linux 6.1.0-18-amd64 (recovery mode)' {
\t\tlinux /boot/vmlinuz-6.1.0-18-amd64 root=UUID=aaaa ro single
\t\tinitrd /boot/initrd.img-6.1.0-18-amd64
\t}
\tmenuentry 'Debian GNU/Linux, with Linux 6.1.0-17-amd64' {
\t\tlinux /boot/vmlinuz-6.1.0-17-amd64 root=UUID=aaaa ro quiet
\t\tinitrd /boot/initrd.img-6.1.0-17-amd64
\t}
}
menuentry 'Ubuntu (on /dev/sda5)' {
\tsearch --no-floppy --fs-uuid --set=root bbbb
\tlinux /boot/vmlinuz-6.1.0-18-amd64 root=UUID=bbbb ro
\tinitrd /boot/initrd.img-6.1.0-18-amd64
}
menuentry 'Gone' {
\tlinux /boot/vmlinuz-5.10 root=UUID=aaaa ro
}
menuentry 'Out' {
\tlinux /boot/../../etc/passwd
}
";

    #[test]
    fn a_grub_configuration() {
        let d = tree(
            "grub",
            &[
                ("boot/grub/grub.cfg", CFG),
                ("boot/vmlinuz-6.1.0-18-amd64", "K18"),
                ("boot/initrd.img-6.1.0-18-amd64", "I18"),
                ("boot/vmlinuz-6.1.0-17-amd64", "K17"),
            ],
        );
        let root = Mounted(&d);
        let v = entries(root, "aaaa", None);
        let got: Vec<_> = v.iter().map(|(p, e)| (loader_id(p, e), e.title.clone().unwrap(), options(e))).collect();
        // The submenu's copy of the first, another system's, and those whose files are not there: left out.
        assert_eq!(
            got,
            [
                (
                    "auto-linux-vmlinuz-6.1.0-18-amd64".to_string(),
                    "Debian GNU/Linux".to_string(),
                    vec!["root=UUID=aaaa".to_string(), "ro".into(), "quiet".into()]
                ),
                (
                    "auto-linux-vmlinuz-6.1.0-18-amd64@2".into(),
                    "Debian GNU/Linux, with Linux 6.1.0-18-amd64 (recovery mode)".into(),
                    vec!["root=UUID=aaaa".into(), "ro".into(), "single".into()]
                ),
            ]
        );
        let (conf, e) = &v[0];
        assert_eq!((conf, root.entry_id(conf, e)), (&d.join("boot/grub/grub.cfg"), loader_id(conf, e)));
        let (kernel, initrd) = root.boot_files(conf, e, &d.join("scratch")).unwrap();
        assert_eq!((kernel, initrd), (d.join("boot/vmlinuz-6.1.0-18-amd64"), d.join("boot/initrd.img-6.1.0-18-amd64")));
        // A file system without a UUID (psboot knows none): the entries' own files decide.
        assert_eq!(entries(root, "", None).len(), 3);
        // Entries that name their files from btrfs' top level, on a root in the subvolume @.
        fs::write(d.join("boot/grub/grub.cfg"), CFG.replace(" /boot/", " /@/boot/")).unwrap();
        assert_eq!(entries(root, "aaaa", Some("/@")).len(), 2);
        // Not in that subvolume, they name no file of the root: its kernels, then.
        let titles: Vec<_> = entries(root, "aaaa", None).into_iter().filter_map(|(_, e)| e.title).collect();
        assert_eq!(titles, ["Linux (6.1.0-18-amd64)"]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn grubs_default() {
        let header = "if [ \"${next_entry}\" ] ; then\n set default=\"${next_entry}\"\nelse\n \
                      set default=\"${saved_entry}\"\nfi\n";
        let d = tree(
            "grub-default",
            &[
                ("boot/grub/grub.cfg", &(header.to_string() + CFG)),
                ("boot/vmlinuz-6.1.0-18-amd64", "K18"),
                ("boot/initrd.img-6.1.0-18-amd64", "I18"),
                ("boot/vmlinuz-6.1.0-17-amd64", "K17"),
                ("boot/initrd.img-6.1.0-17-amd64", "I17"),
            ],
        );
        let root = Mounted(&d);
        let list = entries(root, "aaaa", None);
        assert_eq!(list.len(), 3);
        let at = |saved: &str| {
            fs::write(d.join("boot/grub/grubenv"), format!("next_entry=0\nsaved_entry={saved}\n####")).unwrap();
            root.default(&list)
        };
        assert_eq!(at("Advanced options>Debian GNU/Linux, with Linux 6.1.0-17-amd64"), 2);
        assert_eq!(at("1>1"), 1);
        assert_eq!(at("1>0"), 0, "the first entry again");
        // Another system's, one that is gone, and none.
        assert_eq!([at("Ubuntu (on /dev/sda5)"), at("1>7"), at("")], [0; 3]);
        fs::write(d.join("boot/grub/grub.cfg"), format!("set default='1>2'\n{CFG}")).unwrap();
        assert_eq!(root.default(&list), 2);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn kernels_beside_their_initrds() {
        let d = tree(
            "kernels",
            &[
                ("etc/os-release", "NAME=Arch\nPRETTY_NAME=\"Arch Linux\"\n"),
                ("boot/vmlinuz-6.8.0-31-generic", "K31"),
                ("boot/initrd.img-6.8.0-31-generic", "I31"),
                ("boot/vmlinuz-6.8.0-9-generic", "K9"),
                ("boot/initramfs-6.8.0-9-generic.img", "I9"),
                ("boot/vmlinuz-linux", "KL"),
                ("boot/initramfs-linux.img", "IL"),
                ("boot/initramfs-linux-fallback.img", "IF"),
                ("boot/vmlinuz-6.9.0-rc1", "no initrd"),
                ("boot/vmlinuz.old", "old"),
                ("boot/initrd.img.old", "old"),
                ("boot/initrd.img", "I31"),
                ("vmlinuz-7.0", "at the top"),
                ("initrd.img-7.0", "at the top"),
            ],
        );
        std::os::unix::fs::symlink("vmlinuz-6.8.0-31-generic", d.join("boot/vmlinuz")).unwrap();
        let root = Mounted(&d);
        let v = entries(root, "1234-ABCD", Some("/@"));
        let got: Vec<_> =
            v.iter().map(|(p, e)| (loader_id(p, e), e.title.clone().unwrap(), e.initrd[0].clone())).collect();
        assert_eq!(
            got,
            [
                (
                    "auto-linux-vmlinuz-6.8.0-31-generic",
                    "Arch Linux (6.8.0-31-generic)",
                    "/boot/initrd.img-6.8.0-31-generic"
                ),
                (
                    "auto-linux-vmlinuz-6.8.0-9-generic",
                    "Arch Linux (6.8.0-9-generic)",
                    "/boot/initramfs-6.8.0-9-generic.img"
                ),
                ("auto-linux-vmlinuz-linux", "Arch Linux (linux)", "/boot/initramfs-linux.img"),
            ]
            .map(|(i, t, r)| (i.to_string(), t.to_string(), r.to_string()))
        );
        assert_eq!(options(&v[0].1), ["root=UUID=1234-ABCD", "ro", "rootflags=subvol=@"]);
        assert_eq!((v[0].0.as_path(), v[0].1.version.as_deref()), (d.join("boot").as_path(), Some("6.8.0-31-generic")));
        assert!(root.boot_files(&v[0].0, &v[0].1, &d.join("scratch")).is_ok());
        let spaced = entries(root, "1234-ABCD", Some("/my root"));
        assert_eq!(spaced[0].1.options, ["root=UUID=1234-ABCD ro rootflags=\"subvol=my root\""]);
        // The root cannot be named: nothing.
        assert!(entries(root, "", None).is_empty());
        // The link alone, and a root without an os-release.
        for f in ["etc/os-release", "boot/vmlinuz-linux", "boot/vmlinuz-6.8.0-9-generic"] {
            fs::remove_file(d.join(f)).unwrap();
        }
        fs::rename(d.join("boot/vmlinuz-6.8.0-31-generic"), d.join("boot/kernel")).unwrap();
        fs::remove_file(d.join("boot/vmlinuz")).unwrap();
        std::os::unix::fs::symlink("kernel", d.join("boot/vmlinuz")).unwrap();
        let v = entries(root, "u", None);
        let got: Vec<_> = v.iter().map(|(p, e)| (loader_id(p, e), e.title.clone().unwrap(), options(e))).collect();
        assert_eq!(
            got,
            [("auto-linux-vmlinuz".to_string(), "Linux".to_string(), vec!["root=UUID=u".to_string(), "ro".into()])]
        );
        fs::remove_dir_all(d).unwrap();
    }
}
