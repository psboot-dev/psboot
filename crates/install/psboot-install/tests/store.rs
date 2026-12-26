//! `psboot-install store` against the stand-in registry, into a directory standing in for a mounted partition: the
//! layouts the lookup takes, nothing fetched twice, two images, the same image again once its tag moved (what it shares
//! moved, the earlier copy and an earlier runtime removed), what a store has without the network, a file FAT cannot
//! hold refused before any download. The runtime is named by its index's digest too, as psboot pins it, or by its
//! manifest's.

use psboot_install::pick_stored as pick;
use psboot_registry::store::{self as st, Store};
use psboot_test::standin::*;
use std::fs;

const BIN: &str = env!("CARGO_BIN_EXE_psboot-install");
const IMAGE: &str = "ghcr.io/test/test:latest";
const OTHER: &str = "ghcr.io/test/other:latest";

/// `store IMAGE --to usb`, the stand-in's `usb` a file system `fs`, by an installer that pins `runtime`.
fn store(w: &Work, url: &str, fs: &str, runtime: &str, image: &str) -> (bool, String) {
    let conf = w.p("install.conf");
    std::fs::write(&conf, "").unwrap();
    let env = [
        ("PSBOOT_REGISTRY", url),
        ("PSBOOT_INSTALL_PLATFORM", conf.to_str().unwrap()),
        ("PSBOOT_INSTALL_RUNTIME", runtime),
        ("PSBOOT_INSTALL_STORE_FS", fs),
    ];
    output(BIN, w, &env, &["store", image, "--to", "usb"])
}

fn named(runtime: &Oci) -> String {
    format!("ghcr.io/test/psboot-install-runtime@{}", runtime.digest)
}

fn layer(n: usize) -> Vec<u8> {
    random(n)
}

fn serve(reg: &Registry, oci: &[&Oci]) {
    reg.with(|s| {
        s.oci = oci.iter().map(|&o| o.clone()).collect();
        s.blobs_asked.clear();
    });
}

/// The blobs asked for since the last call, sorted, each once (an image's config is read first).
fn blobs_asked(reg: &Registry) -> Vec<String> {
    let mut v = reg.with(|s| std::mem::take(&mut s.blobs_asked));
    v.sort();
    v.dedup();
    v
}

fn digests<'a>(blobs: impl IntoIterator<Item = &'a (String, Vec<u8>)>) -> Vec<String> {
    let mut v: Vec<String> = blobs.into_iter().map(|b| b.0.clone()).collect();
    v.sort();
    v.dedup();
    v
}

#[test]
fn store_into_a_directory() {
    let w = Work::new("psboot-install-store");
    let reg = Registry::start(vec![], None);
    let image = Oci::new("test/test", "latest", &[layer(3 * MIB), layer(MIB), layer(5000)]);
    let runtime = Oci::artifact(RUNTIME_REPO, layer(MIB));
    serve(&reg, &[&image, &runtime]);
    fs::create_dir(w.p("usb")).unwrap();
    let store = |fs: &str, runtime: &Oci, image: &str| store(&w, &reg.url, fs, &named(runtime), image);

    eprintln!("=== the image and the runtime by their digests, the image by its reference ===");
    let (ok, out) = store("vfat", &runtime, IMAGE);
    assert!(ok, "{out}");
    let top = w.p("usb");
    let images = top.join("psboot/images");
    let names: Vec<String> = st::layouts(&images).into_iter().map(|l| l.name).collect();
    assert_eq!(names, [format!("runtime-{}", &runtime.digest[7..19]), format!("test-latest-{}", &image.digest[7..19])]);
    let dir = images.join(&names[1]);
    assert_eq!(fs::read_to_string(dir.join("oci-layout")).unwrap(), r#"{"imageLayoutVersion":"1.0.0"}"#);
    let index = fs::read_to_string(dir.join("index.json")).unwrap();
    assert_eq!(
        index,
        format!(
            r#"{{"schemaVersion":2,"manifests":[{{"mediaType":"application/vnd.oci.image.manifest.v1+json","digest":"{}","size":{},"platform":{{"architecture":"amd64","os":"linux"}},"annotations":{{"org.opencontainers.image.ref.name":"{IMAGE}"}}}}]}}"#,
            image.digest,
            image.manifest.len()
        )
    );
    for (d, b) in image.blobs.iter().chain([&(image.digest.clone(), image.manifest.clone())]) {
        assert!(fs::read(dir.join(format!("blobs/sha256/{}", &d[7..]))).unwrap() == *b, "{d}");
    }
    assert_eq!(fs::read_dir(dir.join("blobs/sha256")).unwrap().count(), 5, "no file left beside them");
    assert_eq!(blobs_asked(&reg), digests(image.blobs.iter().chain(&runtime.blobs)));
    // What the lookup takes.
    let s = Store::open(&top).unwrap();
    let p = pick(&[("/dev/sdb1", &s)], IMAGE, &named(&runtime));
    assert_eq!(p.image, Some((0, dir.clone(), image.digest.clone())));
    assert_eq!(p.runtime, Some((0, images.join(&names[0]), runtime.digest.clone())));
    st::check(&p.image.unwrap().1, &image.digest).unwrap();
    st::check(&p.runtime.unwrap().1, &runtime.digest).unwrap();

    eprintln!("=== again, by a name that reads as the same: what is there is left as it is ===");
    let (ok, out) = store("vfat", &runtime, "ghcr.io/test/test");
    assert!(ok && out.matches("already; left as it is").count() == 2, "{out}");
    assert!(blobs_asked(&reg).is_empty());

    eprintln!("=== without the network: the one stored ===");
    let away = |image: &str| self::store(&w, "http://127.0.0.1:1", "vfat", &named(&runtime), image);
    let (ok, out) = away(IMAGE);
    assert!(ok && out.contains(&format!("{IMAGE} is in psboot/images/{} already; left as it is", names[1])), "{out}");
    let (ok, out) = away(OTHER);
    assert!(!ok && out.contains("127.0.0.1:1"), "one not stored there: {out}");

    eprintln!("=== a run cut short goes on: the blobs there are not fetched again ===");
    let (config, gone, kept) = (&image.blobs[0], &image.blobs[1], &image.blobs[2]);
    fs::remove_file(dir.join("index.json")).unwrap();
    fs::remove_file(dir.join(format!("blobs/sha256/{}", &gone.0[7..]))).unwrap();
    fs::write(dir.join(format!("blobs/sha256/{}", &kept.0[7..])), b"cut short").unwrap();
    let (ok, out) = store("vfat", &runtime, IMAGE);
    assert!(ok, "{out}");
    assert_eq!(blobs_asked(&reg), digests([config, gone, kept]));
    st::check(&dir, &image.digest).unwrap();

    eprintln!("=== a layout without the reference, as skopeo copies one: named ===");
    let bare = index.replace(&format!(r#","annotations":{{"org.opencontainers.image.ref.name":"{IMAGE}"}}"#), "");
    assert_ne!(bare, index);
    fs::write(dir.join("index.json"), bare).unwrap();
    let (ok, out) = store("vfat", &runtime, IMAGE);
    assert!(ok && out.contains("without its name, which it now has"), "{out}");
    assert_eq!(fs::read_to_string(dir.join("index.json")).unwrap(), index);
    assert_eq!(blobs_asked(&reg), digests([config]));

    eprintln!("=== a second image: both found ===");
    let other = Oci::new("test/other", "latest", &[layer(MIB)]);
    serve(&reg, &[&image, &other, &runtime]);
    let (ok, out) = store("vfat", &runtime, OTHER);
    assert!(ok, "{out}");
    let other_dir = images.join(format!("other-latest-{}", &other.digest[7..19]));
    let found = |image: &str| {
        let s = Store::open(&top).unwrap();
        pick(&[("/dev/sdb1", &s)], image, &named(&runtime)).image.map(|i| i.1)
    };
    assert_eq!((found(IMAGE), found(OTHER)), (Some(dir.clone()), Some(other_dir.clone())));

    eprintln!("=== the same image, its tag moved, by a newer installer: what it shares moved, the rest downloaded ===");
    let shared = image.blobs[1].clone();
    let newer = Oci::new("test/test", "latest", &[shared.1.clone(), layer(MIB)]);
    let rt2 = Oci::artifact(RUNTIME_REPO, layer(MIB));
    serve(&reg, &[&newer, &other, &rt2]);
    // A copy of the runtime in a directory of another name, and a directory of someone's.
    let old_rt = images.join(&names[0]);
    fs::create_dir_all(images.join("my-runtime/blobs/sha256")).unwrap();
    for f in ["oci-layout", "index.json"] {
        fs::copy(old_rt.join(f), images.join("my-runtime").join(f)).unwrap();
    }
    fs::create_dir_all(images.join("notes")).unwrap();
    let (ok, out) = store("exfat", &rt2, IMAGE);
    assert!(ok, "{out}");
    let new_dir = images.join(format!("test-latest-{}", &newer.digest[7..19]));
    st::check(&new_dir, &newer.digest).unwrap();
    assert!(out.contains("2 files (3 MiB) moved from the earlier copy, not downloaded again"), "{out}");
    let want = digests([&newer.blobs[0], &newer.blobs[2], &rt2.blobs[0], &rt2.blobs[1]]);
    assert_eq!(blobs_asked(&reg), want, "the config, the new layer and the new runtime only");
    assert!(out.contains(&format!("{}: the earlier copy of {IMAGE}, removed", dir.display())), "{out}");
    assert!(out.contains(&format!("psboot/images/{}: an earlier installer runtime, removed", names[0])), "{out}");
    assert!(!dir.exists() && !old_rt.exists() && found(IMAGE) == Some(new_dir.clone()));
    let names: Vec<String> = st::layouts(&images).into_iter().map(|l| l.name).collect();
    assert_eq!(
        names,
        [
            "my-runtime".to_string(),
            format!("other-latest-{}", &other.digest[7..19]),
            format!("runtime-{}", &rt2.digest[7..19]),
            format!("test-latest-{}", &newer.digest[7..19]),
        ]
    );
    assert!(images.join("notes").exists());

    eprintln!("=== a blob FAT cannot hold: refused before a layer is fetched ===");
    let mut big = Oci::new("test/test", "latest", &[layer(1000)]);
    let text = String::from_utf8(big.manifest.clone()).unwrap().replace("\"size\":1000", "\"size\":5368709120");
    (big.manifest, big.digest) = (text.clone().into_bytes(), sha256(text.as_bytes()));
    serve(&reg, &[&big, &rt2]);
    let (ok, out) = store("vfat", &rt2, IMAGE);
    assert!(!ok && out.contains("5120 MiB, more than a file on Fat holds (4095 MiB)"), "{out}");
    assert!(out.contains("an exFAT or ext4 file system holds it"));
    assert_eq!(blobs_asked(&reg), digests([&big.blobs[0]]));
    assert_eq!(found(IMAGE), Some(new_dir));

    let (ok, out) = store("vfat", &rt2, "Not a reference");
    assert!(!ok && !out.contains("storing"), "{out}");
    let (ok, out) = store("ntfs", &rt2, IMAGE);
    assert!(!ok && out.contains("PSBOOT_INSTALL_STORE_FS=ntfs"), "{out}");
}

/// The kernel bundle an image needs is stored beside it, and refused then when it is not its signer's.
#[test]
fn an_unsigned_bundle() {
    let w = Work::new("psboot-install-store-unsigned");
    let reg = Registry::start(vec![], None);
    fs::create_dir_all(w.p("usr/lib/modules/6.1")).unwrap();
    fs::write(w.p("usr/lib/modules/6.1/config"), "CONFIG_A=y\n").unwrap();
    let image = Oci::new("test/test", "latest", &[pipe(&w.0, "tar", &["-c", "--zstd", "usr"], b"")]);
    let rt = Oci::artifact(RUNTIME_REPO, layer(1000));
    let files = ["vmlinuz", "bundle.img", "cmdline", "release", "native"].map(|f| (f, f.as_bytes().to_vec()));
    serve(&reg, &[&image, &rt, &Oci::files("test/kernel", "latest", &files)]);
    fs::create_dir(w.p("usb")).unwrap();
    let conf = w.p("install.conf");
    let store = |signer: &str| {
        fs::write(&conf, format!("kernel=ghcr.io/test/kernel:latest\nnative=CONFIG_B\n{signer}")).unwrap();
        let env = [
            ("PSBOOT_REGISTRY", reg.url.as_str()),
            ("PSBOOT_INSTALL_RUNTIME", &named(&rt)),
            ("PSBOOT_INSTALL_STORE_FS", "vfat"),
        ];
        output(BIN, &w, &env, &["store", IMAGE, "--to", "usb", "--config", conf.to_str().unwrap()])
    };
    for _ in 0..2 {
        let (ok, out) = store("signer=https://github.com/a/b/w@main\n");
        assert!(!ok && out.contains("latest is not signed: it has no SHA256SUMS") && !out.contains("done:"), "{out}");
    }
    let (ok, out) = store("");
    assert!(ok && out.contains("done:"), "{out}");
}

/// The runtime named by its index's digest, as psboot pins it: the index, its amd64 manifest and that one's blobs
/// stored, nothing of arm64's; found and checked by the index's digest; a tampered index refused.
#[test]
fn a_runtime_named_by_its_index() {
    let w = Work::new("psboot-install-store-index");
    let reg = Registry::start(vec![], None);
    let image = Oci::new("test/test", "latest", &[layer(MIB)]);
    let rt = Oci::runtime_index("1", layer(MIB));
    let (amd64, arm64) = (&rt.children[0], &rt.children[1]);
    serve(&reg, &[&image, &rt]);
    fs::create_dir(w.p("usb")).unwrap();
    let (ok, out) = store(&w, &reg.url, "vfat", &named(&rt), IMAGE);
    assert!(ok, "{out}");
    assert!(out.contains(&format!("an index; its linux/amd64 manifest {}", amd64.digest)), "{out}");
    let want = digests(image.blobs.iter().chain(&amd64.blobs));
    assert_eq!(blobs_asked(&reg), want, "the image's and the amd64 runtime's blobs only");
    let top = w.p("usb");
    let dir = top.join(format!("psboot/images/runtime-{}", &rt.digest[7..19]));
    let blob = |d: &str| dir.join(format!("blobs/sha256/{}", &d[7..]));
    for d in [&rt.digest, &amd64.digest].into_iter().chain(amd64.blobs.iter().map(|b| &b.0)) {
        assert!(blob(d).exists(), "{d}");
    }
    assert!(!blob(&arm64.digest).exists() && !blob(&arm64.blobs[1].0).exists());
    let s = Store::open(&top).unwrap();
    let p = pick(&[("/dev/sdb1", &s)], IMAGE, &named(&rt));
    assert_eq!((p.runtime.map(|r| r.1), p.runtime_note), (Some(dir.clone()), None));
    st::check(&dir, &rt.digest).unwrap();

    eprintln!("=== again: left as it is ===");
    let (ok, out) = store(&w, &reg.url, "vfat", &named(&rt), IMAGE);
    assert!(ok && out.matches("already; left as it is").count() == 2, "{out}");
    assert!(blobs_asked(&reg).is_empty());

    eprintln!("=== a tampered index is refused ===");
    let i = fs::read_to_string(blob(&rt.digest)).unwrap();
    fs::write(blob(&rt.digest), i.replace("arm64", "amd64")).unwrap();
    assert!(st::check(&dir, &rt.digest).unwrap_err().contains("the data's digest is"));
}
