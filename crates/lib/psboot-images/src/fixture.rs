//! An image as a store holds one, for tests.
use crate::{oci, store};
use alloc::format;
use alloc::string::String;
use std::fs;
use std::path::Path;
use std::process::Command;

fn sh(dir: &Path, script: &str) {
    let r = Command::new("sh").arg("-ec").arg(script).current_dir(dir).output().unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
}

/// A layout of two layers, gzip then zstd, in dir/layout: its manifest's digest. `config` is its kernel's
/// configuration, if any; `linked`, that is a hard link to an object, as in a layer made from an ostree commit.
pub fn layout(dir: &Path, config: Option<&str>, linked: bool) -> String {
    let m = "usr/lib/modules/6.9.1";
    let config = config.map_or(String::new(), |c| format!("echo {c} > 1/{m}/config"));
    let _ = fs::create_dir_all(dir.join("1").join(m));
    sh(dir, &config);
    let members = if linked { "sysroot usr etc bin" } else { "." };
    if linked {
        sh(dir, &format!("o=1/sysroot/ostree/repo/objects/ab; mkdir -p $o; ln 1/{m}/config $o/cd.file"));
    }
    sh(
        dir,
        &(format!("MEMBERS='{members}'; ")
            + "m=usr/lib/modules/6.9.1; mkdir -p 1/$m/kernel/fs/squashfs 1/$m/kernel/lib/lz4 \
            1/$m/kernel/drivers/gpu 1/etc 1/bin 2/etc 2/usr/lib/bootc/kargs.d
        echo kernel > 1/$m/vmlinuz; echo sq > 1/$m/kernel/fs/squashfs/squashfs.ko.xz
        echo lz > 1/$m/kernel/lib/lz4/lz4_decompress.ko.xz; echo gpu > 1/$m/kernel/drivers/gpu/gpu.ko.xz
        printf '%s\\n' 'kernel/fs/squashfs/squashfs.ko.xz: kernel/lib/lz4/lz4_decompress.ko.xz' \
            'kernel/lib/lz4/lz4_decompress.ko.xz:' 'kernel/drivers/gpu/gpu.ko.xz:' > 1/$m/modules.dep
        echo old > 1/etc/gone; echo sh > 1/bin/sh; touch 2/etc/.wh.gone; echo new > 2/etc/new
        echo 'kargs = [\"psboot-test=live\", \"quiet\"]' > 2/usr/lib/bootc/kargs.d/10-test.toml
        tar --owner=0 --group=0 -C 1 -cf - $MEMBERS | gzip -n > l1
        tar --owner=0 --group=0 -C 2 -cf - . | zstd -q > l2"),
    );
    let blob = |name: &str| fs::read(dir.join(name)).unwrap();
    let (l1, l2, config) = (blob("l1"), blob("l2"), br#"{"architecture":"amd64","os":"linux"}"#.to_vec());
    let d = |b: &[u8]| oci::digest(b);
    let manifest = format!(
        r#"{{"schemaVersion":2,"mediaType":"{}","config":{{"mediaType":"{}","digest":"{}","size":{}}},"layers":[{{"mediaType":"application/vnd.oci.image.layer.v1.tar+gzip","digest":"{}","size":{}}},{{"mediaType":"application/vnd.oci.image.layer.v1.tar+zstd","digest":"{}","size":{}}}]}}"#,
        oci::MANIFEST,
        oci::CONFIG,
        d(&config),
        config.len(),
        d(&l1),
        l1.len(),
        d(&l2),
        l2.len()
    );
    let digest = d(manifest.as_bytes());
    let plan = store::Plan::new(manifest.as_bytes(), &digest).unwrap();
    let l = dir.join("layout");
    fs::create_dir_all(l.join("blobs/sha256")).unwrap();
    for b in [&config, &l1, &l2, &manifest.into_bytes()] {
        fs::write(l.join(oci::blob_path(&d(b)).unwrap()), b).unwrap();
    }
    fs::write(l.join("oci-layout"), store::LAYOUT_VERSION).unwrap();
    fs::write(l.join("index.json"), &plan.index_json).unwrap();
    digest
}
