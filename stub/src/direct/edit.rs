//! An entry's lines in its editor, as psboot's Linux has them, and what they boot: `linux`, `uki` or `efi` with a file and
//! its arguments, and `initrd` with every one of them, their files on the entry's partition; `uki-url` with a URL.
use super::find::{Source, info, resolve};
use crate::file::{File, found};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use psboot_formats::bls::Entry;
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

/// Entry `of` on `root` with the arguments it would boot with, those for every entry (`pass`) too.
pub(super) fn lines(root: &File, of: &(Source, Entry), pass: &[String]) -> Vec<String> {
    let (source, e) = of;
    let own = || info(&mut root.open_at(&source.boots)?, e.profile).ok()?.map(|i| i.cmdline);
    let given = if source.implied { own().unwrap_or_default() } else { e.options.join(" ") };
    let mut now: Vec<String> = given.split_whitespace().map(String::from).collect();
    // Those of a UKI not fetched yet are not known.
    if !e.program && !(source.implied && e.uki_url.is_some()) {
        let more = loader::lacking(&now, pass);
        loader::add(&mut now, more);
    }
    let initrd = |p: &String| match resolve(root, p) {
        Ok(Some((at, _))) => typed(&at),
        _ => p.clone(),
    };
    let boots = e.uki_url.clone().unwrap_or_else(|| typed(&source.boots));
    let mut lines = vec![format!("{} {boots} {}", word(of), now.join(" "))];
    if !e.initrd.is_empty() {
        lines.push(format!("initrd {}", e.initrd.iter().map(initrd).collect::<Vec<_>>().join(" ")));
    }
    lines
}

/// `rest` as a file and its arguments. The name of the file there was, `had`, may have spaces.
fn split<'a>(rest: &'a str, had: &str) -> (&'a str, &'a str) {
    let same = rest.split_at_checked(had.len()).filter(|(f, more)| *f == had && !more.starts_with(|c: char| c != ' '));
    let (file, args) = same.or_else(|| rest.split_once(char::is_whitespace)).unwrap_or((rest, ""));
    (file, args.trim())
}

/// What `lines` make of the entry `of`; `file`: the path of a file they name on its partition, if it is there.
pub(super) fn edited(
    of: &(Source, Entry),
    lines: &[String],
    file: impl Fn(&str) -> Option<String>,
) -> Result<(Source, Entry), String> {
    let (source, had) = of;
    let file = |f: &str| file(f).ok_or_else(|| format!("{f}: no such file"));
    let mut e =
        Entry { linux: String::new(), initrd: vec![], efi: None, uki_url: None, options: vec![], ..had.clone() };
    let (mut boots, mut implied) = (None, false);
    for l in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        let (word, rest) = l.split_once(char::is_whitespace).map_or((l, ""), |(w, r)| (w, r.trim()));
        match word {
            "initrd" if rest.is_empty() => return Err("initrd <file>".into()),
            "initrd" => e.initrd = rest.split_whitespace().map(file).collect::<Result<_, _>>()?,
            "linux" | "uki" | "efi" if rest.is_empty() => return Err(format!("{word} <file> [<argument>...]")),
            "linux" | "uki" | "efi" => {
                let (f, args) = split(rest, &typed(&source.boots));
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
            "uki-url" if rest.is_empty() => return Err("uki-url <URL> [<argument>...]".into()),
            "uki-url" => {
                let (url, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                // Without any the UKI's own.
                implied = args.trim().is_empty();
                e.options = if implied { vec![] } else { vec![args.trim().to_string()] };
                (e.linux, e.program, e.next_boot) = (String::new(), false, false);
                if had.uki_url.as_deref() != Some(url) {
                    (e.profile, e.profile_id) = (0, None);
                }
                e.uki_url = Some(url.into());
                boots = Some(String::new());
            }
            _ => return Err(format!("{word}: only linux, initrd, uki, uki-url and efi here")),
        }
    }
    let boots = boots.ok_or("no linux yet")?;
    Ok((Source { boots, implied, ..source.clone() }, e))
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
        edited(of, &lines.iter().map(|l| l.to_string()).collect::<Vec<_>>(), there)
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
        assert_eq!(
            [split("/a b", "/a"), split("/ab c", "/a"), split("/a", "/a")],
            [("/a", "b"), ("/ab", "c"), ("/a", "")]
        );
    }
}
