//! An entry's lines in its editor, as both menus read them, and the command line's that are the same: `initrd` with every
//! one of them, another word with its file, or its URL, and the arguments after it.
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// What is said where no line names what boots.
pub const NO_LINUX: &str = "no linux yet";

/// What is said of a file `f` that is not there.
pub fn no_file(f: &str) -> String {
    format!("{f}: no such file")
}

#[derive(Debug, PartialEq)]
pub enum Line<'a> {
    Initrd(Vec<&'a str>),
    /// The word, its file or URL, and its arguments.
    Boots(&'a str, &'a str, &'a str),
}

/// `rest` as a file and what follows it. The names of the files there were, `had`, may have spaces.
fn split<'a>(rest: &'a str, had: &[impl AsRef<str>]) -> (&'a str, &'a str) {
    let same = |h: &str| rest.split_at_checked(h.len()).filter(|(f, more)| *f == h && !more.starts_with(|c| c != ' '));
    let known = had.iter().filter_map(|h| same(h.as_ref())).max_by_key(|(f, _)| f.len());
    let (file, more) = known.or_else(|| rest.split_once(char::is_whitespace)).unwrap_or((rest, ""));
    (file, more.trim())
}

/// The line of `word` with `rest` after it; `had` as [`split`] takes it.
pub fn line<'a>(word: &'a str, rest: &'a str, had: &[impl AsRef<str>]) -> Result<Line<'a>, String> {
    let mut rest = rest.trim();
    match word {
        "initrd" if rest.is_empty() => Err("initrd <file>".into()),
        "initrd" => {
            let mut all = Vec::new();
            while !rest.is_empty() {
                let file;
                (file, rest) = split(rest, had);
                all.push(file);
            }
            Ok(Line::Initrd(all))
        }
        _ if rest.is_empty() => {
            let what = if word.ends_with("-url") { "URL" } else { "file" };
            Err(format!("{word} <{what}> [<argument>...]"))
        }
        _ => {
            let (file, args) = split(rest, had);
            Ok(Line::Boots(word, file, args))
        }
    }
}

/// Those of `lines` that say something, each of one of `words`.
pub fn lines<'a>(lines: &'a [String], words: &[&str], had: &[impl AsRef<str>]) -> Result<Vec<Line<'a>>, String> {
    let said = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty());
    let of = |l: &'a str| {
        let (word, rest) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
        match words.split_last() {
            Some((last, first)) if !words.contains(&word) => {
                Err(format!("{word}: only {} and {last} here", first.join(", ")))
            }
            _ => line(word, rest, had),
        }
    };
    said.map(of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn a_file_that_was_there_may_have_spaces() {
        assert_eq!(
            [
                split("/a b", &["/a"]),
                split("/ab c", &["/a"]),
                split("/a", &["/a"]),
                split("/my os  x  y ", &["/my os"])
            ],
            [("/a", "b"), ("/ab", "c"), ("/a", ""), ("/my os", "x  y")]
        );
        assert_eq!(split("/a b c", &["/a", "/a b"]), ("/a b", "c"));
        let typed = [" linux /my os/k  quiet rw ".to_string(), String::new(), "initrd /a  /my os/i /b".into()];
        let of = |had: &[&str]| lines(&typed, &["linux", "initrd"], had);
        assert_eq!(
            of(&["/my os/k", "/my os/i"]),
            Ok(vec![Line::Boots("linux", "/my os/k", "quiet rw"), Line::Initrd(vec!["/a", "/my os/i", "/b"])])
        );
        assert_eq!(
            of(&[]),
            Ok(vec![Line::Boots("linux", "/my", "os/k  quiet rw"), Line::Initrd(vec!["/a", "/my", "os/i", "/b"])])
        );
        assert_eq!(lines(&typed, &["linux", "uki"], &[""; 0]), Err("initrd: only linux and uki here".into()));
        assert_eq!(line("uki-url", " ", &[""; 0]), Err("uki-url <URL> [<argument>...]".into()));
    }
}
