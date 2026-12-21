//! What a registry (OCI distribution API) is asked, and how its references, challenges and tokens read; the HTTP is
//! the caller's.
use crate::oci;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use psboot_json::Json;

/// The Accept header's value for a manifest: an image's, or an index of them.
pub const MANIFEST_ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.oci.image.manifest.v1+json, \
application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json";

/// Docker Hub, the registry of names without one, its API's host and the namespace of names without one.
const DOCKER_HUB: &str = "docker.io";
const DOCKER_HUB_API: &str = "registry-1.docker.io";
const OFFICIAL: &str = "library";
const DEFAULT_TAG: &str = "latest";

/// An image reference: `registry/name:tag`, `registry/name@sha256:<hex>` or both, as Docker reads one: alpine is
/// docker.io/library/alpine:latest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// As named, e.g. ghcr.io or localhost:5000; docker.io when the name has none.
    pub registry: String,
    pub repository: String,
    pub tag: Option<String>,
    pub digest: Option<String>,
}

fn valid_component(c: &str) -> bool {
    let b = c.as_bytes();
    let alnum = |x: &u8| x.is_ascii_lowercase() || x.is_ascii_digit();
    !b.is_empty()
        && b.first().is_some_and(alnum)
        && b.last().is_some_and(alnum)
        && b.iter().all(|x| alnum(x) || b"._-".contains(x))
}

fn valid_tag(t: &str) -> bool {
    let b = t.as_bytes();
    (1..=128).contains(&b.len())
        && (b[0].is_ascii_alphanumeric() || b[0] == b'_')
        && b.iter().all(|x| x.is_ascii_alphanumeric() || b"_.-".contains(x))
}

impl Reference {
    pub fn parse(s: &str) -> Result<Reference, String> {
        let bad = |why: &str| format!("{s}: {why}");
        let (name, digest) = match s.split_once('@') {
            Some((n, d)) if oci::sha256(d).is_ok() => (n, Some(d.to_string())),
            Some(_) => return Err(bad("the digest is not sha256:<64 hex digits>")),
            None => (s, None),
        };
        let (name, tag) = match name.rsplit_once(':') {
            Some((n, t)) if !t.contains('/') => (n, Some(t)),
            _ => (name, None),
        };
        if let Some(t) = tag.filter(|t| !valid_tag(t)) {
            return Err(bad(&format!("bad tag {t:?}")));
        }
        let (registry, repository) = match name.split_once('/') {
            Some((h, r)) if h.contains(['.', ':']) || h == "localhost" => (h, r.to_string()),
            _ if name.contains('/') => (DOCKER_HUB, name.to_string()),
            _ => (DOCKER_HUB, format!("{OFFICIAL}/{name}")),
        };
        if registry.is_empty() || registry.contains(|c: char| !c.is_ascii_alphanumeric() && !".-:[]".contains(c)) {
            return Err(bad("bad registry"));
        }
        if !repository.split('/').all(valid_component) {
            return Err(bad("bad repository name (lowercase letters, digits and ._- between them)"));
        }
        let tag = tag.map(str::to_string).or_else(|| digest.is_none().then(|| DEFAULT_TAG.into()));
        Ok(Reference { registry: registry.to_string(), repository, tag, digest })
    }

    /// What /v2/<name>/manifests/ takes: the digest if there is one.
    pub fn reference(&self) -> &str {
        self.digest.as_deref().or(self.tag.as_deref()).unwrap_or(DEFAULT_TAG)
    }

    /// The same reference in another repository of the registry.
    pub fn with_repository(&self, repository: String) -> Reference {
        Reference { repository, ..self.clone() }
    }

    /// The host of the registry's API.
    pub fn host(&self) -> &str {
        if self.registry == DOCKER_HUB { DOCKER_HUB_API } else { &self.registry }
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}/{}", self.registry, self.repository)?;
        if let Some(t) = &self.tag {
            write!(f, ":{t}")?;
        }
        if let Some(d) = &self.digest {
            write!(f, "@{d}")?;
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
pub struct Ref {
    /// The API's root: https://host/v2/name.
    pub base: String,
    /// A tag or a digest.
    pub reference: String,
}

/// `[http://]` and a [`Reference`]; http:// is for a registry without TLS (one on the LAN).
pub fn parse(s: &str) -> Result<Ref, String> {
    let s = s.trim();
    let (scheme, s) = match s.strip_prefix("http://") {
        Some(rest) => ("http", rest),
        None => ("https", s.strip_prefix("https://").unwrap_or(s)),
    };
    let r = Reference::parse(s)?;
    Ok(Ref { base: format!("{scheme}://{}/v2/{}", r.host(), r.repository), reference: r.reference().into() })
}

impl Ref {
    /// The manifest a tag or digest names.
    pub fn manifest_url(&self, reference: &str) -> String {
        format!("{}/manifests/{reference}", self.base)
    }

    pub fn blob_url(&self, digest: &str) -> String {
        format!("{}/blobs/{digest}", self.base)
    }

    /// Where to ask for an anonymous pull's token, from the WWW-Authenticate value `c` of a 401.
    pub fn token_url(&self, c: &str) -> Result<String, String> {
        let (endpoint, name) = self.base.split_once("/v2/").unwrap_or((&self.base, ""));
        let params = bearer(c).ok_or_else(|| format!("the registry asks for {c}"))?;
        token_url(&params, endpoint, name)
    }
}

/// The parameters of a challenge, names in lowercase.
pub type Params = Vec<(String, String)>;

/// The challenges in a WWW-Authenticate value, as `Bearer realm="…",service="…",scope="…"`: scheme, then
/// parameters.
pub fn challenges(h: &str) -> Vec<(String, Params)> {
    fn quoted(s: &str) -> (String, &str) {
        let mut v = String::new();
        let mut it = s.char_indices();
        while let Some((i, c)) = it.next() {
            match c {
                '"' => return (v, &s[i + 1..]),
                '\\' => v.extend(it.next().map(|n| n.1)),
                c => v.push(c),
            }
        }
        (v, "")
    }
    let stop = |c: char| c == ',' || c.is_whitespace();
    let mut out: Vec<(String, Params)> = vec![];
    let mut s = h;
    loop {
        s = s.trim_start_matches(stop);
        if s.is_empty() {
            return out;
        }
        let (word, rest) = s.split_at(s.find(|c| stop(c) || c == '=').unwrap_or(s.len()));
        if word.is_empty() {
            s = &s[1..];
            continue;
        }
        match (rest.trim_start().strip_prefix('='), out.last_mut()) {
            (Some(v), Some(c)) if !v.starts_with('=') => {
                let v = v.trim_start();
                let (value, rest) = match v.strip_prefix('"') {
                    Some(q) => quoted(q),
                    None => {
                        let (a, b) = v.split_at(v.find(stop).unwrap_or(v.len()));
                        (a.to_string(), b)
                    }
                };
                c.1.push((word.to_ascii_lowercase(), value));
                s = rest;
            }
            // token68, as in `Negotiate abc==`
            (Some(_), Some(_)) => s = rest.trim_start_matches(|c: char| c == '=' || c.is_whitespace()),
            _ => {
                out.push((word.to_string(), vec![]));
                s = rest;
            }
        }
    }
}

/// The parameters of the first Bearer challenge in `h`.
pub fn bearer(h: &str) -> Option<Params> {
    challenges(h).into_iter().find(|c| c.0.eq_ignore_ascii_case("Bearer")).map(|c| c.1)
}

fn param<'a>(params: &'a [(String, String)], k: &str) -> Option<&'a str> {
    params.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

/// The realm a challenge names, when a registry at `endpoint` may send there for a token: over https, as the
/// registry is asked itself; over http only from a registry that is.
pub fn realm<'a>(params: &'a [(String, String)], endpoint: &str) -> Result<&'a str, String> {
    let realm = param(params, "realm").ok_or("no realm")?;
    match realm.split_once("://").map(|(scheme, _)| scheme) {
        Some("https") => Ok(realm),
        Some("http") if endpoint.starts_with("http://") => Ok(realm),
        Some("http") => Err(format!("the realm {realm} is not https")),
        _ => Err("no realm".into()),
    }
}

/// Where to ask for an anonymous pull's token of the repository `name` at `endpoint` (https://host), from a Bearer
/// challenge's parameters; without a scope, a pull of `name`.
pub fn token_url(params: &[(String, String)], endpoint: &str, name: &str) -> Result<String, String> {
    let mut url = realm(params, endpoint)?.to_string();
    let scope = param(params, "scope").map_or_else(|| format!("repository:{name}:pull"), str::to_string);
    for (k, v) in [("service", param(params, "service")), ("scope", Some(scope.as_str()))] {
        if let Some(v) = v {
            url += &format!("{}{k}={}", if url.contains('?') { '&' } else { '?' }, encoded(v));
        }
    }
    Ok(url)
}

/// The token in a token server's answer.
pub fn token(text: &str) -> Result<String, String> {
    let j = Json::parse(text).ok_or("the registry's token is not JSON")?;
    let t = |k: &str| j.str(k).filter(|t| !t.is_empty());
    t("token").or(t("access_token")).map(String::from).ok_or_else(|| "the registry sent no token".into())
}

/// `s` as a query's value.
fn encoded(s: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    s.bytes().map(|b| if plain(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oci::{DOCKER_LIST, DOCKER_MANIFEST, INDEX, MANIFEST};

    const D: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn r(s: &str) -> (String, String, Option<String>, Option<String>) {
        let r = Reference::parse(s).unwrap();
        (r.registry, r.repository, r.tag, r.digest)
    }

    #[test]
    fn references() {
        let s = |x: &str| Some(x.to_string());
        assert_eq!(r("ghcr.io/o/ps5-bazzite:latest"), ("ghcr.io".into(), "o/ps5-bazzite".into(), s("latest"), None));
        assert_eq!(r("ghcr.io/o/ps5-bazzite"), ("ghcr.io".into(), "o/ps5-bazzite".into(), s("latest"), None));
        assert_eq!(r(&format!("ghcr.io/o/x@{D}")), ("ghcr.io".into(), "o/x".into(), None, s(D)));
        assert_eq!(r(&format!("ghcr.io/o/x:43@{D}")), ("ghcr.io".into(), "o/x".into(), s("43"), s(D)));
        assert_eq!(r("localhost:5000/a/b/c:t"), ("localhost:5000".into(), "a/b/c".into(), s("t"), None));
        assert_eq!(r("localhost/x"), ("localhost".into(), "x".into(), s("latest"), None));
        assert_eq!(r("fedora:43"), ("docker.io".into(), "library/fedora".into(), s("43"), None));
        assert_eq!(r("o/x"), ("docker.io".into(), "o/x".into(), s("latest"), None));
        assert_eq!(Reference::parse(&format!("ghcr.io/o/x:43@{D}")).unwrap().reference(), D);
        for s in [&format!("ghcr.io/o/x:43@{D}"), "ghcr.io/o/x:latest", &format!("ghcr.io/o/x@{D}")] {
            assert_eq!(Reference::parse(s).unwrap().to_string(), *s);
        }
        for s in [
            "",
            "ghcr.io/O/x",
            "ghcr.io/o/x:",
            "ghcr.io/o/x:-t",
            "ghcr.io/o//x",
            "ghcr.io/o/x@sha256:abc",
            "ghcr.io/o/x@sha512:00",
            &format!("ghcr.io/o/x@{}", D.replace('a', "A")),
            "ghcr.io/o/x/",
            "ghcr.io/o/x?a",
            "ghcr.io/o/x:a#b",
            "ghcr.io/o/../x",
            "ghcr.io/o/a b",
        ] {
            assert!(Reference::parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn refs() {
        let r = |s| parse(s).unwrap();
        assert_eq!(r("alpine").base, "https://registry-1.docker.io/v2/library/alpine");
        assert_eq!(r("alpine").reference, "latest");
        assert_eq!(r("quay.io/fedora/fedora-bootc:42").base, "https://quay.io/v2/fedora/fedora-bootc");
        assert_eq!(r("quay.io/fedora/fedora-bootc:42").reference, "42");
        let d = format!("sha256:{}", "0a".repeat(32));
        assert_eq!(parse(&format!("ghcr.io/a/b@{d}")).unwrap().reference, d);
        assert_eq!(parse(&format!("ghcr.io/a/b:1@{d}")).unwrap().reference, d);
        assert!(parse("ghcr.io/a/b@sha256:ab").is_err());
        assert!(parse(&format!("ghcr.io/a/b@sha512:{}", "0a".repeat(64))).is_err());
        assert_eq!(r("http://10.0.2.2:5000/test").base, "http://10.0.2.2:5000/v2/test");
        assert_eq!(r(" https://localhost/x:1 ").base, "https://localhost/v2/x");
        for bad in ["ghcr.io/", "ghcr.io/a/b:t?x", "ghcr.io/a/b#c", "ghcr.io/a/../b", "ghcr.io/A/b"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let g = r("ghcr.io/o/ps5-bazzite:stable");
        assert_eq!(g.manifest_url(&g.reference), "https://ghcr.io/v2/o/ps5-bazzite/manifests/stable");
        assert_eq!(g.blob_url(&d), format!("https://ghcr.io/v2/o/ps5-bazzite/blobs/{d}"));
        assert_eq!(MANIFEST_ACCEPT, [INDEX, MANIFEST, DOCKER_LIST, DOCKER_MANIFEST].join(", "));
    }

    #[test]
    fn www_authenticate() {
        let c =
            challenges(r#"Bearer realm="https://ghcr.io/token",service="ghcr.io",scope="repository:o/x:pull,push""#);
        let p = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(
            c,
            vec![(
                "Bearer".into(),
                vec![
                    p("realm", "https://ghcr.io/token"),
                    p("service", "ghcr.io"),
                    p("scope", "repository:o/x:pull,push")
                ]
            )]
        );
        let c = challenges(r#"Basic realm="a \"b\"", Bearer Realm=https://r/t , error=insufficient_scope"#);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].1, vec![p("realm", "a \"b\"")]);
        assert_eq!(c[1], ("Bearer".into(), vec![p("realm", "https://r/t"), p("error", "insufficient_scope")]));
        let c = challenges("Negotiate abc==, Bearer realm=\"x\"");
        assert_eq!(c.last().unwrap(), &("Bearer".into(), vec![p("realm", "x")]));
        assert!(challenges("").is_empty() && challenges(" , =").is_empty());
        assert_eq!(bearer(r#"Basic realm="r", bearer realm="x""#), Some(vec![p("realm", "x")]));
        assert_eq!(bearer(r#"Basic realm="r""#), None);
    }

    #[test]
    fn a_token_from_an_https_realm_only() {
        let p = |realm: &str| vec![("realm".to_string(), realm.to_string())];
        assert_eq!(realm(&p("https://ghcr.io/token"), "https://ghcr.io"), Ok("https://ghcr.io/token"));
        let e = realm(&p("http://ghcr.io/token"), "https://ghcr.io").unwrap_err();
        assert_eq!(e, "the realm http://ghcr.io/token is not https");
        // A registry itself over http (the tests', one on the LAN).
        assert!(realm(&p("http://127.0.0.1:5000/token"), "http://127.0.0.1:5000").is_ok());
        for bad in ["ghcr.io/token", "ftp://x/token", ""] {
            assert_eq!(realm(&p(bad), "http://127.0.0.1:5000"), Err("no realm".into()), "{bad}");
        }
        assert_eq!(realm(&[], "https://ghcr.io"), Err("no realm".into()));
    }

    #[test]
    fn token_urls() {
        let c = r#"Bearer realm="https://ghcr.io/token",service="ghcr.io",scope="repository:a/b:pull""#;
        let g = parse("ghcr.io/a/b").unwrap();
        assert_eq!(g.token_url(c).unwrap(), "https://ghcr.io/token?service=ghcr.io&scope=repository%3Aa%2Fb%3Apull");
        let c = r#"bearer Realm="https://r/t?service=x", error_scope="no", scope=plain,service="a b&c=d""#;
        assert_eq!(g.token_url(c).unwrap(), "https://r/t?service=x&service=a%20b%26c%3Dd&scope=plain");
        assert_eq!(
            g.token_url(r#"Bearer realm="https://r/t""#).unwrap(),
            "https://r/t?scope=repository%3Aa%2Fb%3Apull"
        );
        assert_eq!(g.token_url(r#"Basic realm="r""#), Err(r#"the registry asks for Basic realm="r""#.into()));
        let http = r#"Bearer realm="http://r/t""#;
        assert!(g.token_url(http).is_err() && parse("http://r:5000/a").unwrap().token_url(http).is_ok());
        assert_eq!(encoded("repository:a/b:pull a&b=c"), "repository%3Aa%2Fb%3Apull%20a%26b%3Dc");
        assert_eq!(token(r#"{"token":"t","access_token":"a"}"#), Ok("t".into()));
        assert_eq!(token(r#"{"access_token":"a"}"#), Ok("a".into()));
        assert_eq!(token(r#"{"token":"","access_token":"a"}"#), Ok("a".into()));
        assert_eq!(token(r#"{"token":""}"#), Err("the registry sent no token".into()));
        assert_eq!(token("{}"), Err("the registry sent no token".into()));
        assert_eq!(token("<html>"), Err("the registry's token is not JSON".into()));
    }
}
