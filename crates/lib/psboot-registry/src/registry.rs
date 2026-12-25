//! An OCI distribution client: anonymous bearer tokens, manifests and image indexes, blobs.
//! Runtimes are artifacts of one zstd layer, boot files one layer per file.
use crate::blob::BlobReader;
use psboot_images::oci::{self, DOCKER_LIST, Descriptor, INDEX, ImagePlatform, Platform};
use psboot_images::registry::{self as api, MANIFEST_ACCEPT, Reference};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;
use ureq::http::Response;

/// How long a connection may bring nothing: ureq waits for ever otherwise, and so would the progress screen. A
/// blob's download is resumed where it stopped ([`BlobReader`]); anything else fails.
pub(crate) const STALL: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });
/// How long a connection may take to open, and its answer's head to come.
pub(crate) const CONNECT: Duration = Duration::from_secs(20);
pub(crate) const ANSWER: Duration = Duration::from_secs(30);
/// The most a manifest or an index may have.
pub(crate) const MANIFEST_MAX: u64 = 4 << 20;
/// The most a token server's answer may have.
const TOKEN_MAX: u64 = 1 << 20;
/// What [`get_bytes`] and [`get_https`] read at most.
pub(crate) const BODY_MAX: u64 = 64 << 20;
/// The most a file of [`files`] may have.
pub(crate) const BOOT_FILE_MAX: u64 = 256 << 20;

pub(crate) fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| {
        let c = ureq::Agent::config_builder()
            .timeout_connect(Some(CONNECT))
            .timeout_recv_response(Some(ANSWER))
            .timeout_per_read(Some(STALL));
        let mut tls = ureq::tls::TlsConfig::builder().unversioned_rustls_crypto_provider(provider());
        if let Some(pem) = test_ca() {
            let certs = ureq::tls::parse_pem(&pem)
                .filter_map(|i| match i {
                    Ok(ureq::tls::PemItem::Certificate(c)) => Some(c),
                    _ => None,
                })
                .collect::<Vec<_>>();
            tls = tls.root_certs(ureq::tls::RootCerts::new_with_certs(&certs));
        }
        c.tls_config(tls.build()).build().into()
    })
}

/// The cryptography of every TLS connection made here: the feature's.
#[cfg(feature = "aws-lc-rs")]
pub(crate) fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

#[cfg(not(feature = "aws-lc-rs"))]
#[allow(deprecated)]
pub(crate) fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The tests' certificate authority, in PEM (PSBOOT_REGISTRY_CA), in place of webpki's roots.
fn test_ca() -> Option<Vec<u8>> {
    crate::test_hook("PSBOOT_REGISTRY_CA").and_then(|p| std::fs::read(p).ok())
}

/// [`test_ca`] as rustls takes roots.
pub(crate) fn test_roots() -> Option<Vec<rustls::pki_types::TrustAnchor<'static>>> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(CertificateDer::pem_slice_iter(&test_ca()?).flatten());
    Some(roots.roots)
}

/// `url`'s body, as [`get_up_to`] reads it.
pub fn get_bytes(url: &str) -> Result<Vec<u8>, String> {
    get_up_to(url, BODY_MAX)
}

/// As [`get_bytes`], refusing a URL or a redirect that is not https.
pub fn get_https(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err(format!("{url}: not https"));
    }
    read_url(url, true, BODY_MAX)
}

/// `url`'s body, up to `limit` bytes: from an https:// URL, no redirect that is not https.
pub fn get_up_to(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    read_url(url, url.starts_with("https://"), limit)
}

fn read_url(url: &str, https_only: bool, limit: u64) -> Result<Vec<u8>, String> {
    agent()
        .get(url)
        .config()
        .https_only(https_only)
        .build()
        .call()
        .and_then(|mut r| r.body_mut().with_config().limit(limit).read_to_vec())
        .map_err(|e| format!("{url}: {e}"))
}

/// What a HEAD request for a file says of it: its Date header, its length.
#[derive(Debug, Default, PartialEq)]
pub struct Head {
    pub date: Option<String>,
    pub length: Option<u64>,
}

/// HEAD `url`, as [`get_up_to`] would GET it.
pub fn head(url: &str) -> Result<Head, String> {
    let r = agent().head(url).config().https_only(url.starts_with("https://")).build().call();
    let r = r.map_err(|e| format!("{url}: {e}"))?;
    let h = |k: &str| r.headers().get(k).and_then(|v| v.to_str().ok()).map(|v| v.trim().to_string());
    Ok(Head { date: h("date"), length: h("content-length").and_then(|l| l.parse().ok()) })
}

/// The Date header of the answer image's registry gives to GET /v2/, whatever its status: its time, for a machine
/// whose clock is not set. Over https its certificates may be ones that are not valid yet by that clock
/// (psboot_clock::NotYetValid), checked as of `floor` (seconds since 1970) when the clock reads earlier, on a
/// connection nothing else is read from.
pub fn date(image: &str, floor: u64) -> Result<String, String> {
    date_at(&Repo::of(&Reference::parse(image)?).endpoint, floor)
}

fn date_at(endpoint: &str, floor: u64) -> Result<String, String> {
    crate::date::asked("GET", &format!("{endpoint}/v2/"), floor)
}

/// As [`date`], of the answer `url`'s server gives to HEAD for it.
pub fn date_of(url: &str, floor: u64) -> Result<String, String> {
    crate::date::asked("HEAD", url, floor)
}

#[cfg(test)]
thread_local! {
    /// The unit tests' registry, for every one on their thread.
    pub(crate) static STAND_IN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn stand_in() -> Option<String> {
    STAND_IN.with(|s| s.borrow().clone())
}

#[cfg(not(test))]
fn stand_in() -> Option<String> {
    None
}

/// One repository's API: https://<registry>, or PSBOOT_REGISTRY for every registry (the tests').
#[derive(Clone, Debug)]
pub(crate) struct Repo {
    endpoint: String,
    name: String,
}

impl Repo {
    fn of(r: &Reference) -> Repo {
        let endpoint =
            crate::test_hook("PSBOOT_REGISTRY").or_else(stand_in).unwrap_or_else(|| format!("https://{}", r.host()));
        Repo { endpoint: endpoint.trim_end_matches('/').to_string(), name: r.repository.clone() }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/v2/{}/{path}", self.endpoint, self.name)
    }
}

/// Why a request failed, and the status of the answer that refused it.
#[derive(Debug)]
pub(crate) struct Failed {
    pub why: String,
    status: Option<u16>,
}

impl Failed {
    /// Whether asking again would bring the same: a client error but for a timeout and too many requests.
    pub fn for_good(&self) -> bool {
        self.status.is_some_and(|s| (400..500).contains(&s) && s != 408 && s != 429)
    }
}

impl From<String> for Failed {
    fn from(why: String) -> Failed {
        Failed { why, status: None }
    }
}

impl From<Failed> for String {
    fn from(f: Failed) -> String {
        f.why
    }
}

/// An anonymous token from the realm of a challenge's parameters.
fn token(params: &[(String, String)], repo: &Repo) -> Result<String, Failed> {
    let url = api::token_url(params, &repo.endpoint, &repo.name)?;
    let body = agent()
        .get(&url)
        .config()
        .https_only(url.starts_with("https://"))
        .build()
        .call()
        .and_then(|mut r| r.body_mut().with_config().limit(TOKEN_MAX).read_to_string())
        .map_err(|e| Failed {
            why: format!("{url}: {e}"),
            status: if let ureq::Error::StatusCode(s) = e { Some(s) } else { None },
        })?;
    Ok(api::token(&body).map(|t| format!("Bearer {t}")).map_err(|e| format!("{url}: {e}"))?)
}

/// Bearer tokens by endpoint and repository.
static TOKENS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

/// GETs url in repo, with a token from the registry's challenge after a 401.
pub(crate) fn get(repo: &Repo, url: &str, headers: &[(&str, &str)]) -> Result<Response<ureq::Body>, Failed> {
    let key = format!("{}/{}", repo.endpoint, repo.name);
    let cached = || TOKENS.lock().unwrap().get(&key).cloned();
    let https_only = repo.endpoint.starts_with("https://");
    let mut fresh = false;
    loop {
        let mut req = agent().get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        if let Some(a) = cached() {
            req = req.header("Authorization", a);
        }
        let r = req
            .config()
            .http_status_as_error(false)
            .https_only(https_only)
            .build()
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        let status = r.status().as_u16();
        let refused = |why: String| Failed { why: format!("{url}: {why}"), status: Some(status) };
        match status {
            200..=299 => return Ok(r),
            401 if !fresh => {
                let values = r.headers().get_all("www-authenticate");
                let params = (values.iter().filter_map(|v| v.to_str().ok()).find_map(api::bearer))
                    .ok_or_else(|| refused("HTTP 401 without a Bearer challenge".into()))?;
                let t = token(&params, repo).map_err(|e| Failed { why: format!("{url}: token: {}", e.why), ..e })?;
                TOKENS.lock().unwrap().insert(key.clone(), t);
                fresh = true;
            }
            401 => return Err(refused("HTTP 401 with a new token".into())),
            s => return Err(refused(format!("HTTP {s}"))),
        }
    }
}

/// A manifest or an index as the registry sent it, checked against reference when that is a digest; and its
/// Content-Type.
fn fetch_raw(repo: &Repo, reference: &str) -> Result<(Vec<u8>, String), String> {
    let url = repo.url(&format!("manifests/{reference}"));
    let mut r = get(repo, &url, &[("Accept", MANIFEST_ACCEPT)])?;
    let header = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("");
    let header = header.split(';').next().unwrap_or("").trim().to_string();
    let body = r.body_mut().with_config().limit(MANIFEST_MAX).read_to_vec().map_err(|e| format!("{url}: {e}"))?;
    if oci::sha256(reference).is_ok() && oci::digest(&body) != reference {
        return Err(format!("{url}: the manifest's digest is {}", oci::digest(&body)));
    }
    Ok((body, header))
}

/// A manifest or an index, and whether it is an index.
fn fetch_manifest(repo: &Repo, reference: &str) -> Result<(bool, Value), String> {
    let url = repo.url(&format!("manifests/{reference}"));
    let (body, header) = fetch_raw(repo, reference)?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| format!("{url}: {e}"))?;
    Ok((is_index(&v, &header), v))
}

/// Of an index's manifests, attestations passed over, the linux one for `p` (oci::pick); in an index without
/// platforms (artifacts), the first.
pub(crate) fn select<'a>(index: &'a Value, p: &Platform) -> Result<&'a Value, String> {
    let entries: Vec<&Value> = (index["manifests"].as_array().into_iter().flatten())
        .filter(|m| m["annotations"]["vnd.docker.reference.type"].is_null() && m["platform"]["os"] != "unknown")
        .collect();
    let pick = if entries.iter().all(|m| m["platform"].is_null()) {
        entries.first().copied()
    } else {
        let s = |m: &Value, k: &str| m["platform"][k].as_str().map(String::from);
        let read = |m: &&Value| Descriptor {
            digest: m["digest"].as_str().unwrap_or_default().into(),
            platform: m["platform"].is_object().then(|| ImagePlatform {
                os: s(m, "os"),
                architecture: s(m, "architecture"),
                variant: s(m, "variant"),
            }),
            ..Descriptor::default()
        };
        let descriptors: Vec<Descriptor> = entries.iter().map(read).collect();
        oci::pick(&descriptors, p).and_then(|d| entries.iter().copied().find(|m| m["digest"] == d.digest.as_str()))
    };
    let pick = pick.ok_or_else(|| format!("the index has no linux/{p} manifest"))?;
    let d = pick["digest"].as_str().unwrap_or("");
    if oci::sha256(d).is_err() {
        return Err(format!("index entry digest {d:?} is not sha256"));
    }
    Ok(pick)
}

/// Whether a manifest the registry sent, with its Content-Type, is an index.
pub(crate) fn is_index(v: &Value, header: &str) -> bool {
    let kind = v["mediaType"].as_str().unwrap_or(header);
    kind == INDEX || kind == DOCKER_LIST || (v["manifests"].is_array() && v["layers"].is_null())
}

/// The manifest r names, through an index if it names one: this machine's (oci::Platform::NATIVE).
fn manifest(r: &Reference) -> Result<(Repo, Value), String> {
    let repo = Repo::of(r);
    let (index, v) = fetch_manifest(&repo, r.reference())?;
    if !index {
        return Ok((repo, v));
    }
    let d =
        select(&v, &Platform::NATIVE).map_err(|e| format!("{r}: {e}"))?["digest"].as_str().unwrap_or("").to_string();
    let (index, v) = fetch_manifest(&repo, &d)?;
    if index {
        return Err(format!("{r}: an index in an index"));
    }
    Ok((repo, v))
}

/// What image names now, byte for byte as the registry has it; when that is an index, also the manifest it names for
/// `p` (checked against the digest and size the index gives it): (index, manifest).
pub(crate) fn manifest_of(image: &str, p: &Platform) -> Result<(Option<Vec<u8>>, Vec<u8>), String> {
    let r = Reference::parse(image)?;
    let repo = Repo::of(&r);
    let (body, header) = fetch_raw(&repo, r.reference())?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| format!("{r}: {e}"))?;
    if !is_index(&v, &header) {
        return Ok((None, body));
    }
    let e = select(&v, p).map_err(|e| format!("{r}: {e}"))?;
    let d = e["digest"].as_str().unwrap_or("");
    let (m, _) = fetch_raw(&repo, d)?;
    if let Some(size) = e["size"].as_u64().filter(|&s| s != m.len() as u64) {
        return Err(format!("{r}: {d} is {} bytes, the index says {size}", m.len()));
    }
    Ok((Some(body), m))
}

/// The blob `digest` of `size` bytes in image's repository.
pub fn blob(image: &str, digest: &str, size: u64) -> Result<Blob, String> {
    oci::sha256(digest)?;
    let repo = Repo::of(&Reference::parse(image)?);
    Ok(Blob { url: repo.url(&format!("blobs/{digest}")), title: digest.into(), digest: digest.into(), size, repo })
}

pub struct Blob {
    pub(crate) repo: Repo,
    pub title: String,
    pub digest: String,
    pub size: u64,
    pub url: String,
}

fn layers(image: &str) -> Result<Vec<Blob>, String> {
    let r = Reference::parse(image)?;
    let (repo, m) = manifest(&r)?;
    let mut blobs = vec![];
    for l in m["layers"].as_array().into_iter().flatten() {
        let (Some(digest), Some(size)) = (l["digest"].as_str(), l["size"].as_u64()) else {
            return Err(format!("{r}: a layer without a digest or size"));
        };
        if oci::sha256(digest).is_err() {
            return Err(format!("{r}: layer digest {digest} is not sha256"));
        }
        blobs.push(Blob {
            title: l["annotations"]["org.opencontainers.image.title"]
                .as_str()
                .map_or_else(|| r.to_string(), str::to_string),
            url: repo.url(&format!("blobs/{digest}")),
            digest: digest.to_string(),
            repo: repo.clone(),
            size,
        });
    }
    if blobs.is_empty() {
        return Err(format!("{r} has no layers"));
    }
    Ok(blobs)
}

/// The first layer of image.
pub fn find_layer(image: &str) -> Result<Blob, String> {
    layers(image)?.into_iter().next().ok_or_else(|| format!("{image} has no layers"))
}

/// The files of image with these names, each read whole; the others are not downloaded.
pub fn files(image: &str, names: &[&str]) -> Result<Vec<(String, Vec<u8>)>, String> {
    layers(image)?
        .into_iter()
        .filter(|b| names.contains(&b.title.as_str()))
        .map(|b| {
            let mut r = BlobReader::new(&b);
            if b.size > BOOT_FILE_MAX {
                return Err(format!("{}: {} MiB is too big for a boot file", b.title, b.size >> 20));
            }
            let mut data = Vec::with_capacity(b.size as usize);
            r.read_to_end(&mut data).map_err(|e| format!("{}: {e}", b.title))?;
            r.verify().map_err(|e| format!("{}: {e}", b.title))?;
            Ok((b.title.clone(), data))
        })
        .collect()
}

/// What image names now: its layers' digests, which change with any file in it.
pub fn digests(image: &str) -> Result<String, String> {
    Ok(layers(image)?.iter().map(|b| b.digest.as_str()).collect::<Vec<_>>().join(" "))
}

/// The files image names now: each one's name and digest.
pub fn titles(image: &str) -> Result<Vec<(String, String)>, String> {
    Ok(layers(image)?.into_iter().map(|b| (b.title, b.digest)).collect())
}

/// The bytes a pull of image downloads: its layers, compressed.
pub fn size(image: &str) -> Result<u64, String> {
    Ok(layers(image)?.iter().map(|b| b.size).sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn https_only() {
        for url in ["http://127.0.0.1:1/x.json", "HTTP://x/c", "ftp://x/c", "x.json"] {
            assert!(get_https(url).unwrap_err().contains("not https"), "{url}");
        }
        // ureq checks each redirect's URL the same way, before it connects.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x.json", server.local_addr().unwrap());
        assert!(read_url(&url, true, BODY_MAX).unwrap_err().contains("https only"));
        server.set_nonblocking(true).unwrap();
        assert!(server.accept().is_err(), "connected over http");
        // A registry asked over https: nothing of it over http.
        let repo = Repo { endpoint: "https://reg.test".into(), name: "o/x".into() };
        let e = get(&repo, &url, &[]).err().unwrap();
        assert!(e.why.contains("https only"), "{}", e.why);
        assert!(server.accept().is_err(), "connected over http");
        // An http:// URL is read as it is named.
        let e = answering_with("HTTP/1.1 200 OK\r\n", b"{}");
        assert_eq!(get_bytes(&format!("{e}/x.json")).unwrap(), b"{}");
    }

    /// A stand-in registry that answers each connection with `head` and no body.
    fn answering(head: &'static str) -> String {
        answering_with(head, b"")
    }

    /// One that answers with `body` after `head`.
    fn answering_with(head: &'static str, body: &'static [u8]) -> String {
        use std::io::{BufRead, BufReader, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in server.incoming().flatten() {
                let mut lines = BufReader::new(s.try_clone().unwrap()).lines();
                while lines.next().and_then(Result::ok).is_some_and(|l| !l.is_empty()) {}
                let n = body.len();
                let _ = s.write_all(format!("{head}Content-Length: {n}\r\nConnection: close\r\n\r\n").as_bytes());
                let _ = s.write_all(body);
            }
        });
        endpoint
    }

    #[test]
    fn date_header() {
        let e = answering("HTTP/1.1 401 Unauthorized\r\nDate: Sun, 13 Dec 2026 23:30:00 GMT \r\n");
        assert_eq!(date_at(&e, 0).unwrap(), "Sun, 13 Dec 2026 23:30:00 GMT");
        assert_eq!(date_of(&format!("{e}/SHA256SUMS"), 0).unwrap(), "Sun, 13 Dec 2026 23:30:00 GMT");
        let e = answering("HTTP/1.1 200 OK\r\n");
        assert!(date_at(&e, 0).unwrap_err().ends_with("/v2/: no Date"));
    }

    #[test]
    fn head_and_a_body_up_to_a_limit() {
        let e = answering("HTTP/1.1 200 OK\r\nDate: Sun, 13 Dec 2026 23:30:00 GMT\r\n");
        let date = Some("Sun, 13 Dec 2026 23:30:00 GMT".to_string());
        assert_eq!(head(&format!("{e}/SHA256SUMS")), Ok(Head { date, length: Some(0) }));
        assert_eq!(get_up_to(&format!("{e}/x"), 1), Ok(vec![]));
        let e = answering("HTTP/1.1 404 Not Found\r\n");
        assert!(head(&format!("{e}/x")).unwrap_err().contains("404"));
        let e = answering_with("HTTP/1.1 200 OK\r\n", b"0123456789");
        assert_eq!(get_up_to(&format!("{e}/x"), 10).unwrap(), b"0123456789");
        assert!(get_up_to(&format!("{e}/x"), 9).is_err());
    }

    #[test]
    fn index() {
        let d = |c: char| format!("sha256:{}", c.to_string().repeat(64));
        let platform = |os: &str, arch: &str| json!({"os": os, "architecture": arch});
        let (amd64, arm64) = (Platform { arch: "amd64", variant: None }, Platform { arch: "arm64", variant: None });
        let digest = |i: &Value, p: &Platform| select(i, p).map(|e| e["digest"].as_str().unwrap().to_string());
        let i = json!({"manifests": [
            {"digest": d('a'), "platform": platform("linux", "arm64")},
            {"digest": d('b'), "platform": platform("unknown", "unknown")},
            {"digest": d('c'), "platform": platform("linux", "amd64")},
        ]});
        assert_eq!((digest(&i, &amd64).unwrap(), digest(&i, &arm64).unwrap()), (d('c'), d('a')));
        // The other order; a variant on either side.
        let i = json!({"manifests": [
            {"digest": d('c'), "platform": platform("linux", "amd64")},
            {"digest": d('a'), "platform": {"os": "linux", "architecture": "arm64", "variant": "v8"}},
        ]});
        assert_eq!((digest(&i, &amd64).unwrap(), digest(&i, &arm64).unwrap()), (d('c'), d('a')));
        assert_eq!(digest(&i, &Platform { arch: "arm64", variant: Some("v8") }).unwrap(), d('a'));
        assert_eq!(digest(&i, &Platform::NATIVE).unwrap(), if oci::ARCH == "arm64" { d('a') } else { d('c') });
        // Attestations are passed over; in an index without platforms, the first.
        let i = json!({"manifests": [
            {"digest": d('a'), "annotations": {"vnd.docker.reference.type": "attestation-manifest"}},
            {"digest": d('b'), "artifactType": "application/x"},
            {"digest": d('c')},
        ]});
        assert_eq!((digest(&i, &amd64).unwrap(), digest(&i, &arm64).unwrap()), (d('b'), d('b')));
        let i = json!({"manifests": [{"digest": d('a'), "platform": platform("linux", "arm64")}]});
        assert_eq!(digest(&i, &amd64), Err("the index has no linux/amd64 manifest".into()));
        let i = json!({"manifests": [{"digest": d('a'), "platform": platform("linux", "amd64")}]});
        assert_eq!(digest(&i, &arm64), Err("the index has no linux/arm64 manifest".into()));
        assert!(select(&json!({"manifests": []}), &amd64).is_err());
        assert!(select(&json!({"manifests": [{"digest": "sha256:../x"}]}), &amd64).is_err());
    }

    /// A runtime named by its index's digest, as an installer names its own: this machine's manifest, and its layer; one
    /// named by its manifest's digest as before. What does not match its digest is refused.
    #[test]
    fn through_an_index() {
        let mut files = crate::standin::Files::new();
        let (a, ad) = crate::standin::artifact(&mut files, "o/rt", b"amd64 runtime");
        let (b, bd) = crate::standin::artifact(&mut files, "o/rt", b"arm64 runtime");
        let index = crate::standin::index(&mut files, "o/rt", "latest", &[("amd64", &a, &ad), ("arm64", &b, &bd)]);
        let tampered = files[&format!("o/rt/manifests/{index}")].iter().map(|&c| if c == b'1' { b'2' } else { c });
        let tampered: Vec<u8> = tampered.collect();
        let bad = oci::digest(b"other");
        files.insert(format!("o/rt/manifests/{bad}"), tampered);
        crate::standin::serve(files);
        let (mine, layer) =
            if oci::ARCH == "arm64" { (&bd, &b"arm64 runtime"[..]) } else { (&ad, &b"amd64 runtime"[..]) };
        for r in [format!("reg.test/o/rt@{index}"), "reg.test/o/rt:latest".into(), format!("reg.test/o/rt@{mine}")] {
            let l = find_layer(&r).unwrap();
            assert_eq!((l.digest.as_str(), l.size), (oci::digest(layer).as_str(), layer.len() as u64), "{r}");
            let mut got = vec![];
            let mut rd = BlobReader::new(&l);
            rd.read_to_end(&mut got).unwrap();
            rd.verify().unwrap();
            assert_eq!(got, layer);
        }
        let (amd64, arm64) = (Platform { arch: "amd64", variant: None }, Platform { arch: "arm64", variant: None });
        let image = "reg.test/o/rt";
        let at = |d: &str, p: &Platform| manifest_of(&format!("{image}@{d}"), p);
        assert_eq!(at(&index, &amd64).unwrap().1, a);
        let (i, m) = at(&index, &arm64).unwrap();
        assert_eq!((oci::digest(&i.unwrap()), m), (index.clone(), b));
        assert_eq!(manifest_of(&format!("{image}:latest"), &amd64).unwrap().1, a);
        assert_eq!(at(&ad, &arm64).unwrap(), (None, a));
        let e = at(&index, &Platform { arch: "riscv64", variant: None }).unwrap_err();
        assert_eq!(e, format!("{image}@{index}: the index has no linux/riscv64 manifest"));
        assert!(at(&bad, &amd64).unwrap_err().contains("the manifest's digest is"));
    }
}
