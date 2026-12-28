//! Plugins, and how to talk to them. The rest of the program only knows `Plugin`, `Event` and `Reply`; what goes over
//! the pipe is up to `Api`. A plugin interface that bootc gets one day is one more `Api` here, beside the ones that
//! existing plugins speak. docs/plugins.md describes v0.
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

/// The first one with a file of that name wins; a link to /dev/null turns a plugin off.
const DIRS: [&str; 3] =
    ["/etc/bootc-ext/plugins", "/var/lib/bootc-ext/plugins", "/usr/lib/bootc-ext/plugins"];
/// These come with this program, and are called like any other.
const BUILT_IN: [&str; 1] = ["mkdir"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// An image is ready to boot next. The reply is awaited before it may, if bootc can hold it back.
    Staged,
    /// Is there anything new for the running image? Only look.
    Check,
    /// The same, and have it for the next boot.
    Update,
    Status,
    /// Which scripts should the initramfs run?
    Initramfs,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Reply {
    pub message: String,
    /// To `Check`: there is something new.
    pub pending: bool,
    /// To `Initramfs`: files to copy.
    pub scripts: Vec<PathBuf>,
    /// To `Status`: goes into `status --json` as it is.
    pub status: Value,
}

/// In order of preference.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Api {
    V0,
}
const APIS: [Api; 1] = [Api::V0];

impl Api {
    fn name(self) -> &'static str {
        match self {
            Api::V0 => "v0",
        }
    }

    fn event(self, event: Event) -> &'static str {
        match (self, event) {
            (Api::V0, Event::Staged) => "staged",
            (Api::V0, Event::Check) => "check",
            (Api::V0, Event::Update) => "update",
            (Api::V0, Event::Status) => "status",
            (Api::V0, Event::Initramfs) => "initramfs",
        }
    }

    fn request(self, event: Event, host: &Value) -> Value {
        match self {
            Api::V0 => json!({ "api": "v0", "event": self.event(event), "host": host }),
        }
    }

    fn reply(self, text: &str) -> Result<Reply> {
        match self {
            // Text that is not JSON is a message, for the sake of shell scripts.
            Api::V0 if !text.trim_start().starts_with('{') => {
                Ok(Reply { message: text.trim().into(), ..Reply::default() })
            }
            Api::V0 => Ok(serde_json::from_str(text)?),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Info {
    api: Vec<String>,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default)]
    commands: BTreeMap<String, String>,
}

pub struct Plugin {
    pub name: String,
    command: Vec<OsString>,
    api: Api,
    events: Vec<String>,
    /// With a line of help each.
    pub commands: BTreeMap<String, String>,
}

impl Plugin {
    fn load(name: &str, command: Vec<OsString>) -> Result<Self> {
        let info: Info =
            serde_json::from_str(&call(&command, &["info"], "")?).context("what `info` says")?;
        let Some(api) = APIS.into_iter().find(|a| info.api.iter().any(|i| i == a.name())) else {
            bail!(
                "it speaks {}, and this program {}",
                info.api.join(", "),
                APIS.map(Api::name).join(", ")
            );
        };
        Ok(Self { name: name.into(), command, api, events: info.events, commands: info.commands })
    }

    pub fn wants(&self, event: Event) -> bool {
        self.events.iter().any(|e| e == self.api.event(event))
    }

    /// `host` is what `bootc status --json` says.
    pub fn send(&self, event: Event, host: &Value) -> Result<Reply> {
        let request = self.api.request(event, host).to_string();
        call(&self.command, &[self.api.event(event)], &request)
            .and_then(|text| self.api.reply(&text))
            .with_context(|| format!("plugin {}, {}", self.name, self.api.event(event)))
    }

    /// One of its commands, on the terminal.
    pub fn run(&self, args: &[String]) -> Result<ExitStatus> {
        let c = &self.command;
        Command::new(&c[0]).args(&c[1..]).arg("run").args(args).status().context(self.name.clone())
    }

    pub fn describe(&self) -> String {
        format!("{} ({}): {}", self.name, self.api.name(), self.events.join(", "))
    }
}

/// Its standard error is for people, and goes where ours goes.
fn call(command: &[OsString], args: &[&str], input: &str) -> Result<String> {
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {}", command[0].display()))?;
    // It need not read this.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("failed with {}", out.status);
    }
    Ok(String::from_utf8(out.stdout)?)
}

/// All that work. One that does not is reported and left out.
pub fn all() -> Vec<Plugin> {
    let mut found = files(&DIRS.map(Path::new));
    for name in BUILT_IN {
        let me = std::env::current_exe().unwrap_or_else(|_| "/proc/self/exe".into());
        found.entry(name.into()).or_insert_with(|| vec![me.into(), "built-in".into(), name.into()]);
    }
    let load = |(name, command): (String, Vec<OsString>)| match Plugin::load(&name, command) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("warning: plugin {name} is left out: {e:#}");
            None
        }
    };
    found.into_iter().filter(|(_, c)| c[0] != "/dev/null").filter_map(load).collect()
}

fn files(dirs: &[&Path]) -> BTreeMap<String, Vec<OsString>> {
    let mut found = BTreeMap::new();
    for entry in dirs.iter().filter_map(|d| d.read_dir().ok()).flatten().flatten() {
        let Ok(path) = entry.path().canonicalize() else { continue };
        let runs =
            path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        if runs || path == Path::new("/dev/null") {
            found
                .entry(entry.file_name().to_string_lossy().into_owned())
                .or_insert_with(|| vec![path.into()]);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn plugin(script: &str) -> Result<Plugin> {
        Plugin::load("t", ["/bin/sh", "-c", script, "t"].map(OsString::from).into())
    }

    #[test]
    fn talks() {
        let p = plugin(
            r#"case $1 in
            info) echo '{"api":["v9","v0"],"events":["check","status"],"new":1,"commands":{"c":"help"}}' ;;
            check) grep -q '"event":"check".*"host":{"a":1}' && echo '{"pending":true,"new":{}}' ;;
            status) echo fine ;;
            *) exit 3 ;;
            esac"#,
        )
        .unwrap();
        assert!(p.wants(Event::Check) && !p.wants(Event::Staged));
        let host = json!({ "a": 1 });
        assert_eq!(
            p.send(Event::Check, &host).unwrap(),
            Reply { pending: true, ..Reply::default() }
        );
        assert_eq!(p.send(Event::Status, &host).unwrap().message, "fine");
        assert!(p.send(Event::Staged, &host).is_err());
        assert_eq!(p.run(&["c".into()]).unwrap().code(), Some(3));
    }

    #[test]
    fn refuses_what_it_does_not_speak() {
        let e = plugin(r#"echo '{"api":["v9"]}'"#).err().unwrap();
        assert_eq!(e.to_string(), "it speaks v9, and this program v0");
    }

    #[test]
    fn the_first_directory_wins() {
        let dir = std::env::temp_dir().join(format!("bootc-ext-test-{}", std::process::id()));
        let (a, b) = (dir.join("a"), dir.join("b"));
        for (d, name, mode) in
            [(&a, "x", 0o755), (&b, "x", 0o755), (&b, "y", 0o755), (&b, "README", 0o644)]
        {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join(name), "").unwrap();
            fs::set_permissions(d.join(name), fs::Permissions::from_mode(mode)).unwrap();
        }
        std::os::unix::fs::symlink("/dev/null", a.join("y")).unwrap();
        let found = files(&[&a, &b]);
        let a = a.canonicalize().unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found["x"], [a.join("x")]);
        assert_eq!(found["y"], ["/dev/null"]);
    }
}
