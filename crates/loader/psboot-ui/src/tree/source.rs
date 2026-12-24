//! A native tree's picture sources: an image whose `image` is `@entry`, `@glyph`, `@letter`, `@warning`,
//! `@icon/<id>`, `@mark/<id>` or `@pad/<button>` shows psboot's own picture ([`super::sprites`]).
use super::node::Node;
use super::value::{Dialect, Sheet};

/// The longest icon id or button name.
pub const SOURCE_NAME_MAX: usize = 64;

/// What an `@` picture source names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source<'a> {
    /// The entry's icon as psboot's menu finds it, else its letter tile.
    Entry,
    /// The entry's icon, one of psboot's own as its mark alone, in the tint.
    Glyph,
    /// The entry's letter on its OS's colour.
    Letter,
    /// The mark on what is not to be trusted.
    Warning,
    /// An icon by id: the theme's, a pack's, or psboot's own.
    Icon(&'a str),
    /// An icon by id, psboot's own as its mark alone, in the tint.
    Mark(&'a str),
    /// A pad's button by the name the pad's profile gives it: its shape, else its name on a pill.
    Pad(&'a str),
}

/// A picture source, `None` for anything else (a file name).
pub fn source(v: &str) -> Option<Source<'_>> {
    let ok = |n: &str| {
        !n.is_empty()
            && n.len() <= SOURCE_NAME_MAX
            && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
    };
    match v.trim() {
        "@entry" => Some(Source::Entry),
        "@glyph" => Some(Source::Glyph),
        "@letter" => Some(Source::Letter),
        "@warning" => Some(Source::Warning),
        v => {
            let of = |prefix, make: fn(_) -> _| v.strip_prefix(prefix).filter(|n| ok(n)).map(make);
            of("@icon/", Source::Icon).or(of("@mark/", Source::Mark)).or(of("@pad/", Source::Pad))
        }
    }
}

/// The source an image node of a native tree shows, for its selection state.
pub fn of<'a>(sheet: &'a Sheet, n: &'a Node) -> Option<Source<'a>> {
    if sheet.dialect != Dialect::Native {
        return None;
    }
    sheet.get_state(n, "image").and_then(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_by_name() {
        assert_eq!(source("@entry"), Some(Source::Entry));
        assert_eq!(source("@glyph"), Some(Source::Glyph));
        assert_eq!(source(" @letter "), Some(Source::Letter));
        assert_eq!(source("@warning"), Some(Source::Warning));
        assert_eq!(source("@icon/efi-shell"), Some(Source::Icon("efi-shell")));
        assert_eq!(source("@mark/lock"), Some(Source::Mark("lock")));
        assert_eq!(source("@pad/cross"), Some(Source::Pad("cross")));
        for bad in [
            "@icon/",
            "@icon/../x",
            "@icon/a b",
            "@mark/",
            "@mark/../x",
            "@pad/",
            "@entry/selected",
            "@Entry",
            "entry",
            "x.png",
            "",
        ] {
            assert_eq!(source(bad), None, "{bad}");
        }
        assert_eq!(source(&format!("@icon/{}", "x".repeat(SOURCE_NAME_MAX + 1))), None);
    }
}
