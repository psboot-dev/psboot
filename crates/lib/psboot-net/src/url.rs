//! URLs as psboot and its plugins that fetch read them: references resolved as RFC 3986 has it, for every scheme;
//! an authority's host and port; a request target.
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// A URL reference's scheme, authority, path, query and fragment (RFC 3986, appendix B).
type Parts<'a> = (Option<&'a str>, Option<&'a str>, &'a str, Option<&'a str>, Option<&'a str>);

fn parts(s: &str) -> Parts<'_> {
    let (s, fragment) = s.split_once('#').map_or((s, None), |(s, f)| (s, Some(f)));
    let (s, query) = s.split_once('?').map_or((s, None), |(s, q)| (s, Some(q)));
    let (scheme, s) = match s.find([':', '/']) {
        Some(i) if i > 0 && s.as_bytes()[i] == b':' => (Some(&s[..i]), &s[i + 1..]),
        _ => (None, s),
    };
    let (authority, path) = match s.strip_prefix("//") {
        Some(r) => {
            let (a, p) = r.split_at(r.find('/').unwrap_or(r.len()));
            (Some(a), p)
        }
        None => (None, s),
    };
    (scheme, authority, path, query, fragment)
}

/// RFC 3986's remove_dot_segments; in a path that is not absolute `..` takes the first segment away too, so
/// `a/../b` is `b`.
fn dots(path: &str) -> String {
    let mut out: Vec<&str> = vec![];
    // The first of an absolute path's segments is the root, which stays.
    let root = path.starts_with('/') as usize;
    let mut segments = path.split('/').peekable();
    while let Some(s) = segments.next() {
        let last = segments.peek().is_none();
        match s {
            "." | ".." => {
                if s == ".." && out.len() > root {
                    out.pop();
                }
                if last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

/// `rel` resolved against `base` (RFC 3986, 5.2).
pub fn join(base: &str, rel: &str) -> String {
    let (b, r) = (parts(base), parts(rel));
    let (scheme, authority, path, query) = if r.0.is_some() {
        (r.0, r.1, dots(r.2), r.3)
    } else if r.1.is_some() {
        (b.0, r.1, dots(r.2), r.3)
    } else if r.2.is_empty() {
        (b.0, b.1, b.2.to_string(), r.3.or(b.3))
    } else if r.2.starts_with('/') {
        (b.0, b.1, dots(r.2), r.3)
    } else if b.1.is_some() && b.2.is_empty() {
        (b.0, b.1, dots(&format!("/{}", r.2)), r.3)
    } else {
        let dir = &b.2[..b.2.rfind('/').map_or(0, |i| i + 1)];
        (b.0, b.1, dots(&format!("{dir}{}", r.2)), r.3)
    };
    let mut s = String::new();
    for (pre, part, post) in [("", scheme, ":"), ("//", authority, "")] {
        if let Some(p) = part {
            s += &format!("{pre}{p}{post}");
        }
    }
    s += &path;
    for (pre, part) in [("?", query), ("#", r.4)] {
        if let Some(p) = part {
            s += &format!("{pre}{p}");
        }
    }
    s
}

/// Whether `h` is a request header "Name: value": a token for its name and no control characters in its value.
pub(crate) fn is_header(h: &str) -> bool {
    h.split_once(':').is_some_and(|(k, v)| {
        !k.is_empty()
            && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            && !v.chars().any(|c| c.is_control() && c != '\t')
    })
}

/// What is wrong with a URL [`split`] refuses.
#[derive(Debug, PartialEq)]
pub enum Bad {
    Scheme,
    Port,
    Host,
}

/// `<scheme>://host[:port]<rest>`: the host, the port (`port` when it names none) and the rest.
pub fn split<'a>(url: &'a str, scheme: &str, port: u16) -> Result<(String, u16, &'a str), Bad> {
    let rest = url.strip_prefix(scheme).and_then(|r| r.strip_prefix("://")).ok_or(Bad::Scheme)?;
    let (authority, rest) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| Bad::Port)?),
        None => (authority, port),
    };
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)) {
        return Err(Bad::Host);
    }
    Ok((host.to_string(), port, rest))
}

/// A request target: what it may not hold as it is percent-encoded. None when it has a control character.
pub fn target(s: &str) -> Option<String> {
    let mut t = String::new();
    for c in s.chars() {
        if c.is_control() {
            return None;
        }
        if c.is_ascii_graphic() && !"\"<>\\^`{|}".contains(c) {
            t.push(c);
        } else {
            c.encode_utf8(&mut [0; 4]).bytes().for_each(|b| t += &format!("%{b:02X}"));
        }
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(split("x://h:8/a?b#c", "x", 1), Ok(("h".into(), 8, "/a?b#c")));
        assert_eq!(split("x://h#c", "x", 1), Ok(("h".into(), 1, "#c")));
        assert_eq!(split("y://h/", "x", 1), Err(Bad::Scheme));
        assert_eq!(split("x://h:x/", "x", 1), Err(Bad::Port));
        assert_eq!(split("x://u@h/", "x", 1), Err(Bad::Host));
        assert_eq!(split("x:///a", "x", 1), Err(Bad::Host));
    }

    #[test]
    fn targets() {
        assert_eq!(target("/a b?q=é").as_deref(), Some("/a%20b?q=%C3%A9"));
        assert_eq!(target("/a\r\nX: y"), None);
    }

    #[test]
    fn headers() {
        assert!(is_header("Accept: a/b") && !is_header("Accept: a\r\nX: y") && !is_header("A b: c") && !is_header("x"));
    }

    #[test]
    fn references() {
        // RFC 3986, 5.4.
        let base = "http://a/b/c/d;p?q";
        for (rel, want) in [
            ("g:h", "g:h"),
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("#s", "http://a/b/c/d;p?q#s"),
            ("", "http://a/b/c/d;p?q"),
            (".", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../..", "http://a/"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("g;x=1/../y", "http://a/b/c/y"),
        ] {
            assert_eq!(join(base, rel), want, "{rel}");
        }
        assert_eq!(join("tftp://10.0.2.2/pxe/a.cfg", "b/c"), "tftp://10.0.2.2/pxe/b/c");
        // Paths that are not absolute: a base without a host, a reference with a scheme.
        for (base, rel, want) in
            [("a/b/c", "../d", "a/d"), ("a/b", "../d", "d"), ("a/b", "../../d", "d"), ("a/b", "..", "")]
        {
            assert_eq!(join(base, rel), want, "{base} {rel}");
        }
        assert_eq!(
            (join("http://a/b", "g:x/../y"), dots("a/./b/.."), dots("/..")),
            ("g:y".into(), "a/".into(), "/".into())
        );
    }
}
