//! The built-in plugin for directories at the top of the image's read-only root, such as /nix.
use anyhow::{Result, bail};
use serde_json::json;
use std::fs;
use std::path::Path;

const LIST: &str = "/etc/bootc-ext/mkdir";
const SCRIPT: &str = "/run/bootc-ext/mkdir.sh";

pub fn main(args: &[String]) -> Result<()> {
    let names = fs::read_to_string(LIST).unwrap_or_default();
    let names: Vec<&str> = names.lines().collect();
    match args.first().map(String::as_str) {
        Some("info") => {
            let help = "DIR...: have directories at the top of the root, from the next boot on; --remove DIR...: no more";
            println!(
                "{}",
                json!({ "api": ["v0"], "events": ["status", "initramfs"], "commands": { "mkdir": help } })
            );
        }
        Some("status") => {
            let say = |n: &&str| match Path::new("/").join(n).is_dir() {
                true => format!("/{n}"),
                false => format!("/{n} (from the next boot on)"),
            };
            let message = names.iter().map(say).collect::<Vec<_>>().join(", ");
            println!("{}", json!({ "message": message, "status": { "directories": names } }));
        }
        Some("initramfs") if names.is_empty() => println!("{{}}"),
        Some("initramfs") => {
            fs::create_dir_all("/run/bootc-ext")?;
            fs::write(
                SCRIPT,
                format!("names='{}'\n{}", names.join(" "), include_str!("mkdir.sh")),
            )?;
            println!("{}", json!({ "scripts": [SCRIPT] }));
        }
        Some("run") => return run(&args[2..], names),
        _ => bail!("no such event"),
    }
    Ok(())
}

fn run<'a>(args: &'a [String], mut names: Vec<&'a str>) -> Result<()> {
    let (remove, dirs) = match args {
        [first, rest @ ..] if first == "--remove" => (true, rest),
        all => (false, all),
    };
    if dirs.is_empty() || dirs.iter().any(|d| d.starts_with('-')) {
        bail!("usage: bootc-ext mkdir [--remove] DIR...");
    }
    for dir in dirs {
        let name = top(dir)?;
        names.retain(|n| *n != name);
        if !remove {
            names.push(name);
        }
    }
    fs::create_dir_all("/etc/bootc-ext")?;
    fs::write(LIST, names.iter().map(|n| format!("{n}\n")).collect::<String>())?;
    Ok(())
}

fn top(dir: &str) -> Result<&str> {
    let name = dir.trim_matches('/');
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    if name.is_empty() || name.starts_with('.') || !name.chars().all(plain) {
        bail!("{dir} is not a directory at the top, such as /nix");
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn top() {
        assert_eq!(super::top("/nix/").unwrap(), "nix");
        for bad in ["/", "/a/b", "..", "/a b", "/a'", ""] {
            assert!(super::top(bad).is_err(), "{bad}");
        }
    }
}
