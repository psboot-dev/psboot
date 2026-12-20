//! `psboot-install store` against the stand-in registry, into a directory standing in for a mounted partition: the
//! layouts the lookup takes, nothing fetched twice, two images by two catalogs, the same image again by a newer one
//! (what it shares moved, the earlier copy and a runtime no catalog names removed), a file FAT cannot hold refused
//! before any download. The runtime is named by its index's digest too, as images publishes it, or by its manifest's.

use psboot_install::pick_stored as pick;
use psboot_registry::store::{self as st, Store};
use psboot_test::standin::*;
use std::fs;

const BIN: &str = env!("CARGO_BIN_EXE_psboot-install");
const IMAGE: &str = "ghcr.io/test/ps5-test:latest";
const OTHER: &str = "ghcr.io/test/ps5-other:latest";

/// The stand-in's output of psboot-install, with a config whose list is the catalog's test list.
fn output(bin: &str, w: &Work, env: &[(&str, &str)], args: &[&str]) -> (bool, String) {
    let conf = w.p("install.conf");
    fs::write(&conf, "list=test\n").unwrap();
    let conf = conf.to_string_lossy().into_owned();
    let env: Vec<_> = env.iter().copied().chain([("PSBOOT_INSTALL_PLATFORM", conf.as_str())]).collect();
    psboot_test::standin::output(bin, w, &env, args)
}

/// The catalog's test list: the test image at `image`'s digest (none: not pushed yet), the runtime at `runtime`'s.
fn catalog(image: Option<&Oci>, runtime: &Oci) -> String {
    catalog_of(image, None, runtime)
}

/// With OTHER at `other`'s digest too.
fn catalog_of(image: Option<&Oci>, other: Option<&Oci>, runtime: &Oci) -> String {
    let digest = image.map_or("null".into(), |i| format!("\"{}\"", i.digest));
    let other = other.map_or(String::new(), |o| {
        format!(r#",{{"name":"other","base":"x","image":"{OTHER}","tag":"latest","digest":"{}"}}"#, o.digest)
    });
    format!(
        r#"{{"version":3,"platforms":{{"test":{{"method":"bootc","runtime":"ghcr.io/test/psboot-install-runtime@{}",
          "images":[{{"name":"test","base":"x","image":"{IMAGE}","tag":"latest","aliases":["1"],"digest":{digest}}}{other}]}}}}}}"#,
        runtime.digest
    )
}

fn layer(n: usize) -> Vec<u8> {
    random(n)
}

/// The image and the runtime the stand-in serves, its catalog naming them.
fn serve(reg: &Registry, image: &Oci, runtime: &Oci) {
    serve_all(reg, &[image, runtime], catalog(Some(image), runtime));
}

fn serve_all(reg: &Registry, oci: &[&Oci], catalog: String) {
    reg.with(|s| {
        s.oci = oci.iter().map(|&o| o.clone()).collect();
        s.images = catalog;
        s.blobs_asked.clear();
    });
}

/// The blobs asked for since the last call, sorted.
fn blobs_asked(reg: &Registry) -> Vec<String> {
    let mut v = reg.with(|s| std::mem::take(&mut s.blobs_asked));
    v.sort();
    v
}

#[test]
fn store_into_a_directory() {
    let w = Work::new("psboot-install-store");
    let reg = Registry::start(vec![], None);
    let image = Oci::new("test/ps5-test", "latest", &[layer(3 * MIB), layer(MIB), layer(5000)]);
    let runtime = Oci::new("test/psboot-install-runtime", "1", &[layer(MIB)]);
    serve(&reg, &image, &runtime);
    fs::create_dir(w.p("usb")).unwrap();
    let url = reg.url.clone();
    let cat = format!("{url}/images.json");
    let env = |fs: &'static str| {
        [
            ("PSBOOT_REGISTRY", url.clone()),
            ("PSBOOT_INSTALL_CATALOG", cat.clone()),
            ("PSBOOT_INSTALL_STORE_FS", fs.into()),
        ]
    };
    let store = |fs: &'static str, image: &str| {
        let e = env(fs);
        let e: Vec<(&str, &str)> = e.iter().map(|(k, v)| (*k, v.as_str())).collect();
        output(BIN, &w, &e, &["store", image, "--to", "usb"])
    };

    eprintln!("=== the image and the runtime by their digests, the catalog beside the image ===");
    let (ok, out) = store("vfat", "test");
    assert!(ok, "{out}");
    let top = w.p("usb");
    let images = top.join("psboot/images");
    let names: Vec<String> = st::layouts(&images).into_iter().map(|l| l.name).collect();
    assert_eq!(names, [format!("runtime-{}", &runtime.digest[7..19]), format!("test-latest-{}", &image.digest[7..19])]);
    let dir = images.join(&names[1]);
    assert_eq!(fs::read_to_string(dir.join("catalog.json")).unwrap(), catalog(Some(&image), &runtime));
    assert!(!images.join(&names[0]).join("catalog.json").exists() && !images.join("catalog.json").exists());
    // As skopeo copy --preserve-digests docker://<image>@<digest> oci:<dir> writes them.
    assert_eq!(fs::read_to_string(dir.join("oci-layout")).unwrap(), r#"{"imageLayoutVersion":"1.0.0"}"#);
    assert_eq!(
        fs::read_to_string(dir.join("index.json")).unwrap(),
        format!(
            r#"{{"schemaVersion":2,"manifests":[{{"mediaType":"application/vnd.oci.image.manifest.v1+json","digest":"{}","size":{}}}]}}"#,
            image.digest,
            image.manifest.len()
        )
    );
    for (d, b) in image.blobs.iter().chain([&(image.digest.clone(), image.manifest.clone())]) {
        assert!(fs::read(dir.join(format!("blobs/sha256/{}", &d[7..]))).unwrap() == *b, "{d}");
    }
    assert_eq!(fs::read_dir(dir.join("blobs/sha256")).unwrap().count(), 5, "no file left beside them");
    let asked = reg.with(|s| std::mem::take(&mut s.blobs_asked).len());
    assert_eq!(asked, image.blobs.len() + runtime.blobs.len());
    // What the lookup takes.
    let s = Store::open(&top, "test").unwrap();
    for i in [IMAGE, "ghcr.io/test/ps5-test:1"] {
        let p = pick(&[("/dev/sdb1", &s)], i, None);
        assert_eq!(p.image.as_ref().map(|i| i.1.clone()), Some(dir.clone()), "{i}");
        assert_eq!(p.runtime, Some(format!("ghcr.io/test/psboot-install-runtime@{}", runtime.digest)));
        assert_eq!(p.runtime_layout.as_ref().map(|r| r.1.clone()), Some(images.join(&names[0])));
        st::check(&p.image.unwrap().1, &image.digest).unwrap();
        st::check(&p.runtime_layout.unwrap().1, &runtime.digest).unwrap();
    }

    eprintln!("=== again: what is there is left as it is ===");
    let (ok, out) = store("vfat", IMAGE);
    assert!(ok && out.matches("already; left as it is").count() == 2, "{out}");
    assert_eq!(reg.with(|s| s.blobs_asked.len()), 0);
    let file = w.p("catalog.json");
    fs::write(&file, catalog(Some(&image), &runtime)).unwrap();
    let e = [
        ("PSBOOT_REGISTRY", url.as_str()),
        ("PSBOOT_INSTALL_CATALOG", file.to_str().unwrap()),
        ("PSBOOT_INSTALL_STORE_FS", "vfat"),
    ];
    let (ok, out) = output(BIN, &w, &e, &["store", IMAGE, "--to", "usb"]);
    assert!(ok && out.matches("already; left as it is").count() == 2, "the catalog from a file: {out}");
    // No catalog to read: the one stored beside the image, as when psboot's menu makes its live files offline.
    let e = [
        ("PSBOOT_REGISTRY", url.as_str()),
        ("PSBOOT_INSTALL_CATALOG", "/nonexistent"),
        ("PSBOOT_INSTALL_STORE_FS", "vfat"),
    ];
    let (ok, out) = output(BIN, &w, &e, &["store", IMAGE, "--to", "usb"]);
    assert!(
        ok && out.contains("the catalog stored beside") && out.matches("already; left as it is").count() == 2,
        "{out}"
    );
    assert_eq!(reg.with(|s| s.blobs_asked.len()), 0);
    let (ok, out) = output(BIN, &w, &e, &["store", OTHER, "--to", "usb"]);
    assert!(!ok && out.contains("/nonexistent"), "an image not stored there has no catalog to fall back on: {out}");

    eprintln!("=== a run cut short goes on: the blobs there are not fetched again ===");
    let (gone, kept) = (&image.blobs[1].0, &image.blobs[2].0);
    fs::remove_file(dir.join("index.json")).unwrap();
    fs::remove_file(dir.join(format!("blobs/sha256/{}", &gone[7..]))).unwrap();
    fs::write(dir.join(format!("blobs/sha256/{}", &kept[7..])), b"cut short").unwrap();
    let (ok, out) = store("vfat", IMAGE);
    assert!(ok, "{out}");
    let mut want = vec![gone.clone(), kept.clone()];
    want.sort();
    assert_eq!(blobs_asked(&reg), want);
    st::check(&dir, &image.digest).unwrap();

    eprintln!("=== a layout without its catalog, as skopeo copies one: the catalog put beside it ===");
    fs::remove_file(dir.join("catalog.json")).unwrap();
    let (ok, out) = store("vfat", IMAGE);
    assert!(ok && out.contains("without a catalog; the catalog put beside it"), "{out}");
    assert_eq!(fs::read_to_string(dir.join("catalog.json")).unwrap(), catalog(Some(&image), &runtime));
    assert!(blobs_asked(&reg).is_empty());

    eprintln!("=== a second image by a later catalog: both found, each by its own ===");
    let other = Oci::new("test/ps5-other", "latest", &[layer(MIB)]);
    let later = catalog_of(Some(&image), Some(&other), &runtime);
    serve_all(&reg, &[&image, &other, &runtime], later.clone());
    let (ok, out) = store("vfat", OTHER);
    assert!(ok, "{out}");
    let other_dir = images.join(format!("other-latest-{}", &other.digest[7..19]));
    assert_eq!(fs::read_to_string(other_dir.join("catalog.json")).unwrap(), later);
    assert_eq!(fs::read_to_string(dir.join("catalog.json")).unwrap(), catalog(Some(&image), &runtime));
    let s = Store::open(&top, "test").unwrap();
    assert_eq!(pick(&[("/dev/sdb1", &s)], IMAGE, None).image.map(|i| i.1), Some(dir.clone()));
    assert_eq!(pick(&[("/dev/sdb1", &s)], OTHER, None).image.map(|i| i.1), Some(other_dir.clone()));

    eprintln!("=== the same image again by a newer catalog: what it shares moved, the rest downloaded ===");
    let shared = image.blobs[1].clone();
    let (newer, rt2) = (
        Oci::new("test/ps5-test", "latest", &[shared.1.clone(), layer(MIB)]),
        Oci::new("test/psboot-install-runtime", "2", &[layer(MIB)]),
    );
    let newest = catalog_of(Some(&newer), Some(&other), &rt2);
    serve_all(&reg, &[&newer, &other, &rt2], newest.clone());
    // A copy of the runtime in a directory of another name, and a directory of someone's.
    let old_rt = images.join(&names[0]);
    fs::create_dir_all(images.join("my-runtime/blobs/sha256")).unwrap();
    for f in ["oci-layout", "index.json"] {
        fs::copy(old_rt.join(f), images.join("my-runtime").join(f)).unwrap();
    }
    fs::create_dir_all(images.join("notes")).unwrap();
    let (ok, out) = store("exfat", IMAGE);
    assert!(ok, "{out}");
    let new_dir = images.join(format!("test-latest-{}", &newer.digest[7..19]));
    st::check(&new_dir, &newer.digest).unwrap();
    assert!(out.contains("2 files (3 MiB) moved from the earlier copy, not downloaded again"), "{out}");
    let mut want = vec![newer.blobs[2].0.clone(), rt2.blobs[0].0.clone(), rt2.blobs[1].0.clone()];
    want.sort();
    assert_eq!(blobs_asked(&reg), want, "the new layer and the new runtime only");
    assert!(out.contains(&format!("{}: the earlier copy of {IMAGE}, removed", dir.display())), "{out}");
    assert!(!dir.exists());
    // The runtime OTHER's catalog names stays.
    assert!(old_rt.join("index.json").exists());
    let s = Store::open(&top, "test").unwrap();
    assert_eq!(pick(&[("/dev/sdb1", &s)], IMAGE, None).image.map(|i| i.1), Some(new_dir.clone()));
    assert_eq!(fs::read_to_string(new_dir.join("catalog.json")).unwrap(), newest);

    eprintln!("=== OTHER again: its earlier copy gone, then the runtime no catalog names; other names stay ===");
    let other2 = Oci::new("test/ps5-other", "latest", &[layer(MIB)]);
    serve_all(&reg, &[&newer, &other2, &rt2], catalog_of(Some(&newer), Some(&other2), &rt2));
    let (ok, out) = store("exfat", OTHER);
    assert!(ok, "{out}");
    assert!(!other_dir.exists() && !old_rt.exists(), "{out}");
    assert!(out.contains(&format!("psboot/images/{}: a runtime no stored image's catalog names, removed", names[0])));
    assert!(images.join("my-runtime/index.json").exists() && images.join("notes").exists());
    let names: Vec<String> = st::layouts(&images).into_iter().map(|l| l.name).collect();
    assert_eq!(
        names,
        [
            "my-runtime".to_string(),
            format!("other-latest-{}", &other2.digest[7..19]),
            format!("runtime-{}", &rt2.digest[7..19]),
            format!("test-latest-{}", &newer.digest[7..19]),
        ]
    );

    eprintln!("=== a blob FAT cannot hold: refused before anything is fetched ===");
    let mut big = Oci::new("test/ps5-test", "latest", &[layer(1000)]);
    let text = String::from_utf8(big.manifest.clone()).unwrap().replace("\"size\":1000", "\"size\":5368709120");
    (big.manifest, big.digest) = (text.clone().into_bytes(), sha256(text.as_bytes()));
    serve(&reg, &big, &rt2);
    let (ok, out) = store("vfat", IMAGE);
    assert!(!ok && out.contains("5120 MiB, more than a file on Fat holds (4095 MiB)"), "{out}");
    assert!(out.contains("an exFAT or ext4 file system holds it"));
    assert_eq!(reg.with(|s| s.blobs_asked.len()), 0);
    assert_eq!(fs::read_to_string(new_dir.join("catalog.json")).unwrap(), newest);

    eprintln!("=== an image without a digest, or one the catalog does not name ===");
    reg.with(|s| s.images = catalog(None, &rt2));
    let (ok, out) = store("vfat", IMAGE);
    assert!(!ok && out.contains(&format!("{IMAGE}: the catalog has no digest for it yet")), "{out}");
    let (ok, out) = store("vfat", "ghcr.io/test/ps5-none:latest");
    assert!(!ok && out.contains("the catalog does not name ghcr.io/test/ps5-none:latest"), "{out}");
    let (ok, out) = store("ntfs", IMAGE);
    assert!(!ok && out.contains("PSBOOT_INSTALL_STORE_FS=ntfs"), "{out}");
    assert_eq!(fs::read_to_string(new_dir.join("catalog.json")).unwrap(), newest);
}

/// The runtime as images publishes it, named by its index's digest: the index, its amd64 manifest and that one's
/// blobs stored, nothing of arm64's; found and checked by the index's digest; a tampered index refused.
#[test]
fn a_runtime_named_by_its_index() {
    let w = Work::new("psboot-install-store-index");
    let reg = Registry::start(vec![], None);
    let image = Oci::new("test/ps5-test", "latest", &[layer(MIB)]);
    let rt = Oci::runtime_index("1", layer(MIB));
    let (amd64, arm64) = (&rt.children[0], &rt.children[1]);
    serve(&reg, &image, &rt);
    fs::create_dir(w.p("usb")).unwrap();
    let cat = format!("{}/images.json", reg.url);
    let e = [
        ("PSBOOT_REGISTRY", reg.url.as_str()),
        ("PSBOOT_INSTALL_CATALOG", cat.as_str()),
        ("PSBOOT_INSTALL_STORE_FS", "vfat"),
    ];
    let (ok, out) = output(BIN, &w, &e, &["store", IMAGE, "--to", "usb"]);
    assert!(ok, "{out}");
    assert!(out.contains(&format!("an index; its linux/amd64 manifest {}", amd64.digest)), "{out}");
    let mut want: Vec<String> = image.blobs.iter().chain(&amd64.blobs).map(|b| b.0.clone()).collect();
    want.sort();
    want.dedup();
    assert_eq!(blobs_asked(&reg), want, "the image's and the amd64 runtime's blobs only");
    let top = w.p("usb");
    let dir = top.join(format!("psboot/images/runtime-{}", &rt.digest[7..19]));
    let blob = |d: &str| dir.join(format!("blobs/sha256/{}", &d[7..]));
    for d in [&rt.digest, &amd64.digest].into_iter().chain(amd64.blobs.iter().map(|b| &b.0)) {
        assert!(blob(d).exists(), "{d}");
    }
    assert!(!blob(&arm64.digest).exists() && !blob(&arm64.blobs[1].0).exists());
    let s = Store::open(&top, "test").unwrap();
    let p = pick(&[("/dev/sdb1", &s)], IMAGE, None);
    assert_eq!(p.runtime, Some(format!("ghcr.io/{RUNTIME_REPO}@{}", rt.digest)));
    assert_eq!((p.runtime_layout.map(|r| r.1), p.runtime_note), (Some(dir.clone()), None));
    st::check(&dir, &rt.digest).unwrap();

    eprintln!("=== again: left as it is ===");
    let (ok, out) = output(BIN, &w, &e, &["store", IMAGE, "--to", "usb"]);
    assert!(ok && out.matches("already; left as it is").count() == 2, "{out}");
    assert!(blobs_asked(&reg).is_empty());

    eprintln!("=== a tampered index is refused ===");
    let i = fs::read_to_string(blob(&rt.digest)).unwrap();
    fs::write(blob(&rt.digest), i.replace("arm64", "amd64")).unwrap();
    assert!(st::check(&dir, &rt.digest).unwrap_err().contains("the data's digest is"));
}
