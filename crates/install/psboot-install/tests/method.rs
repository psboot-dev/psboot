//! `psboot-install method` against a stand-in runtime whose method is a shell script: the method contract that both
//! speak, the environment, and the platform's steps the method runs. Chroots, so: root,
//! `cargo test -- --include-ignored`.

use psboot_test::standin::*;
use std::fs;
use std::path::Path;

const BIN: &str = env!("CARGO_BIN_EXE_psboot-install");

/// A runtime with method, and psboot-install's libraries for the platform's copy.
fn runtime(w: &Work, name: &str, method: &str) -> Vec<u8> {
    psboot_test::standin::runtime(w, name, method, &[], &[BIN], None)
}

#[test]
#[ignore = "needs root"]
fn method() {
    let w = Work::new("psboot-install-method");
    // `contract` runs `speaks`.
    let script = |speaks: &str| {
        format!(
            "#!/bin/sh\n[ \"$1\" = contract ] && {{ {speaks}; exit 0; }}\n\
             echo \"args: $*\"\necho \"contract: $METHOD_CONTRACT\"\necho \"command: $METHOD_COMMAND\"\n\
             env=$(\"$METHOD_PLATFORM\" env) && echo \"env: [$env]\"\n\
             \"$METHOD_PLATFORM\" devices /dev/null && echo 'devices: done'\n\
             \"$METHOD_PLATFORM\" frobnicate || echo 'frobnicate: refused'\nexit 3\n"
        )
    };
    let reg = Registry::start(runtime(&w, "rt", &script("echo 5")), None);
    fs::write(w.p("install.conf"), "").unwrap();
    let conf = w.p("install.conf").to_string_lossy().into_owned();
    // The runtime by its digest, as an installer names it.
    let run = |args: &[&str]| {
        let runtime = format!("ghcr.io/test/runtime@{}", reg.with(|s| sha256(&s.manifest())));
        let env = [
            ("PSBOOT_REGISTRY", reg.url.as_str()),
            ("PSBOOT_INSTALL_RUNTIME", runtime.as_str()),
            ("PSBOOT_INSTALL_PLATFORM", conf.as_str()),
        ];
        output(BIN, &w, &env, &[&["method"], args].concat())
    };
    let speaking = |name: &str, speaks: &str| {
        let method = runtime(&w, name, &script(speaks));
        reg.with(|s| {
            s.digest = sha256(&method);
            s.blob = method;
        });
    };

    let (ok, out) = run(&["convert", "-y"]);
    assert!(!ok && out.contains("failed (exit status: 3)"), "the method's exit status is psboot-install's failure");
    assert!(out.contains("\nargs: convert -y\n"), "{out}");
    assert!(out.contains("\ncontract: 5\n") && out.contains("\nenv: []\n"), "{out}");
    assert!(out.contains("\ncommand: sudo psboot-install method convert\n"));
    assert!(out.contains("\ndevices: done\n") && out.contains("\nfrobnicate: refused\n"));
    assert!(out.contains("psboot-install: unknown step: frobnicate"));
    assert!(!Path::new("/run/psboot-install-runtime").exists());

    eprintln!("=== any command's --image is looked for in the image stores ===");
    let (_, out) = run(&["frob", "--image", "ghcr.io/test/x:1", "-y"]);
    assert!(out.contains("psboot-install: image ghcr.io/test/x:1 from ghcr.io\n"), "{out}");
    assert!(out.contains("\nargs: frob --image ghcr.io/test/x:1 -y\n"), "{out}");

    for (name, speaks, theirs) in [("rt4", "echo 4", "4"), ("rt6", "echo 6", "6"), ("rtnone", "exit 64", "none")] {
        eprintln!("=== a runtime whose method speaks {theirs} ===");
        speaking(name, speaks);
        let (ok, out) = run(&["convert", "-y"]);
        let why = format!("method speaks method contract {theirs}, this psboot-install 5: the runtime");
        assert!(!ok && out.contains(&why), "{out}");
        assert!(!out.contains("args:"), "the method is not run");
    }
}
