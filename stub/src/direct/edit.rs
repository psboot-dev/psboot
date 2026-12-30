//! An entry's lines in its editor, as psboot's Linux has them, and what they boot: `linux`, `uki` or `efi` with a file and
//! its arguments, and `initrd` with every one of them, their files on the entry's partition; `uki-url` with a URL.
use super::find::{Source, info, resolve};
use crate::file::{File, found};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use psboot_formats::bls::Entry;
use psboot_formats::editor::{self, Line};
use psboot_formats::loader;
use uefi_raw::table::boot::BootServices;

const WORDS: [&str; 5] = ["linux", "initrd", "uki", "uki-url", "efi"];

fn word((_, e): &(Source, Entry)) -> &'static str {
    match () {
        _ if e.program => "efi",
        _ if e.uki_url.is_some() => "uki-url",
        _ if e.linux.is_empty() => "uki",
        _ => "linux",
    }
}

/// As `resolve`d paths are typed.
fn typed(at: &str) -> String {
    at.replace('\\', "/")
}

/// The files of entry `of` on `root` as its lines name them: what boots, then every initrd.
pub(super) fn files(root: &File, (source, e): &(Source, Entry)) -> Vec<String> {
    let initrd = |p: &String| match resolve(root, p) {
        Ok(Some((at, _))) => typed(&at),
        _ => p.clone(),
    };
    let boots = e.uki_url.clone().unwrap_or_else(|| typed(&source.boots));
    [boots].into_iter().chain(e.initrd.iter().map(initrd)).collect()
}

/// Entry `of` on `root`, its `files`, with the arguments it would boot with, those for every entry (`pass`) too.
pub(super) fn lines(root: &File, of: &(Source, Entry), files: &[String], pass: &[String]) -> Vec<String> {
    let (source, e) = of;
    let own = || info(&mut root.open_at(&source.boots)?, e.profile).ok()?.map(|i| i.cmdline);
    let given = if source.implied { own().unwrap_or_default() } else { e.options.join(" ") };
    let mut now: Vec<String> = given.split_whitespace().map(String::from).collect();
    // Those of a UKI not fetched yet are not known.
    if !e.program && !(source.implied && e.uki_url.is_some()) {
        let more = loader::lacking(&now, pass);
        loader::add(&mut now, more);
    }
    let mut lines = vec![format!("{} {} {}", word(of), files[0], now.join(" "))];
    if files.len() > 1 {
        lines.push(format!("initrd {}", files[1..].join(" ")));
    }
    lines
}

/// What `lines` make of the entry `of`, which had these `files`; `file`: the path of a file they name on its
/// partition, if it is there.
pub(super) fn edited(
    of: &(Source, Entry),
    lines: &[String],
    files: &[String],
    file: impl Fn(&str) -> Option<String>,
) -> Result<(Source, Entry), String> {
    let (source, had) = of;
    let file = |f: &str| file(f).ok_or_else(|| editor::no_file(f));
    let mut e =
        Entry { linux: String::new(), initrd: vec![], efi: None, uki_url: None, options: vec![], ..had.clone() };
    let (mut boots, mut implied) = (None, false);
    for l in editor::lines(lines, &WORDS, files)? {
        match l {
            Line::Initrd(all) => e.initrd = all.into_iter().map(file).collect::<Result<_, _>>()?,
            Line::Boots(word, f, args) if word != "uki-url" => {
                let at = file(f)?;
                e.options = vec![args.to_string()];
                e.program = word == "efi";
                e.next_boot = e.program && had.next_boot;
                e.linux = if word == "linux" { at.clone() } else { String::new() };
                e.efi = (word != "linux").then(|| at.clone());
                (e.uki_url, implied) = (None, false);
                if at != source.boots {
                    (e.profile, e.profile_id) = (0, None);
                }
                boots = Some(at);
            }
            Line::Boots(_, url, args) => {
                // Without any the UKI's own.
                implied = args.is_empty();
                e.options = if implied { vec![] } else { vec![args.to_string()] };
                (e.linux, e.program, e.next_boot) = (String::new(), false, false);
                if had.uki_url.as_deref() != Some(url) {
                    (e.profile, e.profile_id) = (0, None);
                }
                e.uki_url = Some(url.into());
                boots = Some(String::new());
            }
        }
    }
    let boots = boots.ok_or(editor::NO_LINUX)?;
    Ok((Source { boots, implied, edited: true, ..source.clone() }, e))
}

/// What Tab finds for a line up to `before`: the words here, then a file on `root`.
pub(super) fn complete(bs: &BootServices, root: &File, before: &str) -> Vec<String> {
    let Some((word, rest)) = before.split_once(char::is_whitespace) else {
        return WORDS.iter().filter(|w| w.starts_with(before)).map(|w| w.to_string()).collect();
    };
    let last = rest.rsplit(char::is_whitespace).next().unwrap_or_default();
    if !WORDS.contains(&word) || word != "initrd" && rest.trim_start() != last {
        return vec![];
    }
    let (dir, name) = last.rfind('/').map_or(("/", last), |i| last.split_at(i + 1));
    let at = |dir: &str| format!("\\{}", dir.trim_matches('/').replace('/', "\\"));
    let top = at(dir);
    let list = |dirs: bool| {
        let fits = |n: &str, is_dir: bool| is_dir == dirs && n.to_lowercase().starts_with(&name.to_lowercase());
        let end = if dirs { "/" } else { "" };
        let all = found(bs, root, &top, 512, fits).0;
        all.into_iter().map(|n| format!("{dir}{n}{end}")).collect::<Vec<_>>()
    };
    let mut all = [list(true), list(false)].concat();
    all.sort();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(boots: &str, e: Entry) -> (Source, Entry) {
        (Source { boots: boots.into(), name: "a.conf".into(), implied: true, ..Default::default() }, e)
    }

    fn there(f: &str) -> Option<String> {
        ["/vmlinuz", "/a", "/b", "/EFI/my os.efi", "/x.efi"].contains(&f).then(|| f.replace('/', "\\"))
    }

    fn edit(of: &(Source, Entry), lines: &[&str]) -> Result<(Source, Entry), String> {
        edited(of, &lines.iter().map(|l| l.to_string()).collect::<Vec<_>>(), &[typed(&of.0.boots)], there)
    }

    #[test]
    fn what_edited_lines_boot() {
        let e = Entry {
            linux: "/vmlinuz".into(),
            initrd: vec!["/a".into()],
            title: Some("A".into()),
            ..Default::default()
        };
        let linux = of("\\vmlinuz", e);
        let (s, e) = edit(&linux, &[" linux /vmlinuz  root=x  rw ", "", "initrd /a /b"]).unwrap();
        assert_eq!(
            (&s.boots[..], s.implied, &e.linux[..], e.title.as_deref()),
            ("\\vmlinuz", false, "\\vmlinuz", Some("A"))
        );
        assert_eq!(
            (e.options, e.initrd, e.efi),
            (vec!["root=x  rw".to_string()], vec!["\\a".into(), "\\b".into()], None)
        );
        // Without the initrd line there is none.
        assert!(edit(&linux, &["linux /vmlinuz"]).unwrap().1.initrd.is_empty());
        for (bad, why) in [
            ("insmod evil", "insmod: only linux, initrd, uki, uki-url and efi here"),
            ("linux /none quiet", "/none: no such file"),
            ("linux", "linux <file> [<argument>...]"),
            ("initrd", "initrd <file>"),
            ("initrd /a", "no linux yet"),
        ] {
            assert_eq!(edit(&linux, &[bad]).err().as_deref(), Some(why), "{bad}");
        }
    }

    #[test]
    fn a_uki_and_a_program() {
        let e = Entry { efi: Some("x".into()), profile: 2, profile_id: Some("p".into()), ..Default::default() };
        let uki = of("\\EFI\\my os.efi", e);
        let (s, e) = edit(&uki, &["uki /EFI/my os.efi quiet a"]).unwrap();
        assert_eq!((&s.boots[..], &e.options[0][..], e.profile, e.program), ("\\EFI\\my os.efi", "quiet a", 2, false));
        // Another file: its first profile.
        let (s, e) = edit(&uki, &["efi /x.efi -a"]).unwrap();
        assert_eq!((&s.boots[..], &e.options[0][..], e.profile, e.program), ("\\x.efi", "-a", 0, true));
        let (s, e) = edit(&uki, &["uki-url http://h/a.efi"]).unwrap();
        assert_eq!(
            (s.implied, e.uki_url.as_deref(), &e.options[..], e.profile),
            (true, Some("http://h/a.efi"), &[][..], 0)
        );
        let net = (s, Entry { profile: 1, ..e });
        let (s, e) = edit(&net, &["uki-url http://h/a.efi  a b"]).unwrap();
        assert_eq!((s.implied, &e.options[0][..], e.profile), (false, "a b", 1));
        assert_eq!(edit(&net, &["efi /x.efi"]).unwrap().1.uki_url, None);
    }
}
