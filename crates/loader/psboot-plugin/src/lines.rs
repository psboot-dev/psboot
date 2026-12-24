//! The lines as JSON: each message written and parsed, and a hook line run on a plugin.
use crate::types::{ROLES, SYSTEMS};
use crate::{
    Answer, Boot, Disk, Drive, FromPlugin, GetError, Hook, Item, Kernel, Launch, Os, Part, Picked, Place, Plugin, Role,
    Root, Status, ToPlugin,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use psboot_json::{Json, quote};

fn fields(pairs: &[(&str, String)]) -> String {
    let v: Vec<String> = pairs.iter().map(|(k, v)| format!("{}:{v}", quote(k))).collect();
    format!("{{{}}}", v.join(","))
}

/// A message's one key, which says what it is, and the object.
fn message(line: &str) -> Option<(String, Json)> {
    let j = Json::parse(line)?;
    let Json::Obj(m) = &j else { return None };
    let k = (m.len() == 1).then(|| m.keys().next().cloned())??;
    Some((k, j))
}

impl Item {
    fn json(&self) -> String {
        let mut f = vec![("id", quote(&self.id)), ("title", quote(&self.title))];
        for (k, v) in [("sub", &self.sub), ("value", &self.value), ("icon", &self.icon)] {
            if !v.is_empty() {
                f.push((k, quote(v)));
            }
        }
        if self.off {
            f.push(("off", "true".into()));
        }
        f.extend(ROLES.iter().find(|r| r.0 == self.role).map(|r| ("role", quote(r.1))));
        f.extend(SYSTEMS.iter().find(|o| o.0 == self.os).map(|o| ("os", quote(o.1))));
        fields(&f)
    }

    fn from(j: &Json) -> Item {
        let s = |k| str_of(j, k);
        Item {
            id: s("id"),
            title: s("title"),
            sub: s("sub"),
            value: s("value"),
            icon: s("icon"),
            off: j.get("off") == Some(&Json::Bool(true)),
            role: ROLES.iter().find(|r| j.str("role") == Some(r.1)).map_or(Role::None, |r| r.0),
            os: SYSTEMS.iter().find(|o| j.str("os") == Some(o.1)).map_or(Os::None, |o| o.0),
        }
    }
}

fn str_of(j: &Json, k: &str) -> String {
    j.str(k).unwrap_or_default().to_string()
}

fn list<T>(v: &[T], f: impl Fn(&T) -> String) -> String {
    format!("[{}]", v.iter().map(f).collect::<Vec<_>>().join(","))
}

fn words(j: &Json, k: &str) -> Vec<String> {
    j.list(k).iter().filter_map(|w| if let Json::Str(s) = w { Some(s.clone()) } else { None }).collect()
}

fn get_json(url: &str, to: &str, max: u64, headers: &[String]) -> String {
    let mut f = vec![("url", quote(url)), ("to", quote(to)), ("max", max.to_string())];
    if !headers.is_empty() {
        f.push(("headers", list(headers, |h| quote(h))));
    }
    fields(&f)
}

fn get_from(v: &Json) -> (String, String, u64, Vec<String>) {
    (str_of(v, "url"), str_of(v, "to"), v.num("max").unwrap_or(0.0) as u64, words(v, "headers"))
}

impl Root {
    fn json(&self) -> String {
        fields(&[
            ("dev", quote(&self.dev)),
            ("spec", quote(&self.spec)),
            ("name", quote(&self.name)),
            ("icon", quote(&self.icon)),
        ])
    }

    fn from(j: &Json) -> Root {
        Root { dev: str_of(j, "dev"), spec: str_of(j, "spec"), name: str_of(j, "name"), icon: str_of(j, "icon") }
    }
}

impl Boot {
    fn json(&self) -> String {
        fields(&[
            ("dev", quote(&self.dev)),
            ("spec", quote(&self.spec)),
            ("id", quote(&self.id)),
            ("title", quote(&self.title)),
            ("kernel", quote(&self.kernel)),
            ("initrd", quote(&self.initrd)),
            ("options", list(&self.options, |w| quote(w))),
            ("extra", list(&self.extra, |w| quote(w))),
        ])
    }

    fn from(j: &Json) -> Boot {
        let s = |k| str_of(j, k);
        Boot {
            dev: s("dev"),
            spec: s("spec"),
            id: s("id"),
            title: s("title"),
            kernel: s("kernel"),
            initrd: s("initrd"),
            options: words(j, "options"),
            extra: words(j, "extra"),
        }
    }
}

impl Launch {
    fn json(&self) -> String {
        let words = |v: &[String]| list(v, |w| quote(w));
        let kernel = match &self.kernel {
            Kernel::File(f) => fields(&[("file", quote(f))]),
            Kernel::Own => quote("own"),
            Kernel::Running => quote("running"),
        };
        let mut f = vec![("title", quote(&self.title)), ("kernel", kernel), ("initrd", words(&self.initrd))];
        if let Some(o) = &self.options {
            f.push(("options", words(o)));
        }
        f.push(("root", quote(&self.root)));
        fields(&f)
    }

    /// None for a kernel this version does not know: another is not booted in its place.
    fn from(j: &Json) -> Option<Launch> {
        let kernel = match j.str("kernel") {
            Some("own") => Kernel::Own,
            Some("running") => Kernel::Running,
            Some(_) => return None,
            None => Kernel::File(j.get("kernel")?.str("file")?.into()),
        };
        let options = j.get("options").map(|_| words(j, "options"));
        Some(Launch { title: str_of(j, "title"), kernel, initrd: words(j, "initrd"), options, root: str_of(j, "root") })
    }
}

impl Hook {
    pub fn line(&self) -> String {
        let roots = |r: &[Root]| list(r, Root::json);
        match self {
            Hook::Early => fields(&[("early", "true".into())]),
            Hook::Scanning { dev, root } => {
                fields(&[("scanning", fields(&[("dev", quote(dev)), ("root", quote(root))]))])
            }
            Hook::Scanned(r) => fields(&[("scanned", roots(r))]),
            Hook::Roots => fields(&[("roots", "true".into())]),
            Hook::Arguments(r) => fields(&[("arguments", roots(r))]),
            Hook::Start => fields(&[("start", "true".into())]),
            Hook::Items(p) => fields(&[("items", quote(p.name()))]),
            Hook::Picked(p, id) => fields(&[("picked", fields(&[("place", quote(p.name())), ("id", quote(id))]))]),
            Hook::Prepare(b) => fields(&[("prepare", b.json())]),
            Hook::Stop => fields(&[("stop", "true".into())]),
            Hook::Kexec => fields(&[("kexec", "true".into())]),
            Hook::Thread(id) => fields(&[("thread", quote(id))]),
            Hook::Get { url, to, max, headers } => fields(&[("get", get_json(url, to, *max, headers))]),
            Hook::Address(t) => fields(&[("address", quote(t))]),
            Hook::Offers(f) => fields(&[("offers", quote(f))]),
            Hook::Open(f) => fields(&[("open", quote(f))]),
        }
    }

    pub fn parse(line: &str) -> Option<Hook> {
        let (k, j) = message(line)?;
        let v = j.get(&k)?;
        let roots = || match v {
            Json::List(l) => l.iter().map(Root::from).collect(),
            _ => vec![],
        };
        let text = || if let Json::Str(t) = v { t.clone() } else { String::new() };
        Some(match k.as_str() {
            "early" => Hook::Early,
            "scanning" => Hook::Scanning { dev: str_of(v, "dev"), root: str_of(v, "root") },
            "scanned" => Hook::Scanned(roots()),
            "roots" => Hook::Roots,
            "arguments" => Hook::Arguments(roots()),
            "start" => Hook::Start,
            "items" => Hook::Items(Place::from(text().as_str())),
            "picked" => Hook::Picked(Place::from(str_of(v, "place").as_str()), str_of(v, "id")),
            "prepare" => Hook::Prepare(Boot::from(v)),
            "stop" => Hook::Stop,
            "kexec" => Hook::Kexec,
            "thread" => Hook::Thread(text()),
            "get" => {
                let (url, to, max, headers) = get_from(v);
                Hook::Get { url, to, max, headers }
            }
            "address" => Hook::Address(text()),
            "offers" => Hook::Offers(text()),
            "open" => Hook::Open(text()),
            _ => return None,
        })
    }

    pub fn call(self, p: &dyn Plugin) -> Answer {
        match self {
            Hook::Early => p.early(),
            Hook::Scanning { dev, root } => p.scanning(&dev, &root),
            Hook::Scanned(r) => p.scanned(&r),
            Hook::Roots => return Answer::Roots(p.roots()),
            Hook::Arguments(r) => return Answer::Words(p.arguments(&r)),
            Hook::Start => p.start(),
            Hook::Items(place) => return Answer::Items(p.items(place)),
            Hook::Picked(place, id) => {
                return brought(p.picked(place, &id));
            }
            Hook::Prepare(mut b) => {
                p.prepare(&mut b);
                return Answer::Boot(b);
            }
            Hook::Stop => p.stop(),
            Hook::Kexec => p.kexec(),
            Hook::Thread(id) => p.thread(&id),
            Hook::Get { url, to, max, headers } => {
                return match p.get(&url, &to, max, &headers) {
                    None => Answer::None,
                    Some(Ok(n)) => Answer::Size(n),
                    Some(Err(GetError::Status(s))) => Answer::Status(s),
                    Some(Err(GetError::Other(e))) => Answer::Error(e),
                };
            }
            Hook::Address(t) => return p.address(&t).map_or(Answer::None, brought),
            Hook::Offers(f) => return p.offers(&f).map_or(Answer::None, |i| Answer::Items(vec![i])),
            Hook::Open(f) => return p.open(&f).map_or(Answer::None, brought),
        }
        Answer::Done
    }
}

fn brought(p: Picked) -> Answer {
    match p {
        Picked::Nothing => Answer::Done,
        Picked::Roots(r) => Answer::Roots(r),
        Picked::Rescan => Answer::Rescan,
    }
}

impl Answer {
    pub fn line(&self) -> String {
        match self {
            Answer::None => fields(&[("none", "true".into())]),
            Answer::Done => fields(&[("done", "true".into())]),
            Answer::Roots(r) => fields(&[("roots", list(r, Root::json))]),
            Answer::Words(w) => fields(&[("words", list(w, |w| quote(w)))]),
            Answer::Items(i) => fields(&[("items", list(i, Item::json))]),
            Answer::Rescan => fields(&[("rescan", "true".into())]),
            Answer::Boot(b) => fields(&[("boot", b.json())]),
            Answer::Size(n) => fields(&[("size", n.to_string())]),
            Answer::Error(e) => fields(&[("error", quote(e))]),
            Answer::Status(s) => fields(&[("status", s.json())]),
        }
    }

    pub fn parse(line: &str) -> Option<Answer> {
        let (k, j) = message(line)?;
        Some(match k.as_str() {
            "none" => Answer::None,
            "done" => Answer::Done,
            "roots" => Answer::Roots(j.list("roots").iter().map(Root::from).collect()),
            "words" => Answer::Words(words(&j, "words")),
            "items" => Answer::Items(j.list("items").iter().map(Item::from).collect()),
            "rescan" => Answer::Rescan,
            "boot" => Answer::Boot(Boot::from(j.get("boot")?)),
            "size" => Answer::Size(j.num("size")? as u64),
            "error" => Answer::Error(j.str("error")?.into()),
            "status" => Answer::Status(Status::from(j.get("status")?)?),
            _ => return None,
        })
    }
}

impl Status {
    fn json(&self) -> String {
        let mut f = vec![("code", self.code.to_string())];
        if let Some(a) = &self.authenticate {
            f.push(("authenticate", quote(a)));
        }
        fields(&f)
    }

    fn from(v: &Json) -> Option<Status> {
        Some(Status { code: v.num("code")? as u16, authenticate: v.str("authenticate").map(Into::into) })
    }
}

impl Disk {
    fn json(&self) -> String {
        fields(&[
            ("dev", quote(&self.dev)),
            ("label", quote(&self.label)),
            ("fs", quote(&self.fs)),
            ("uuid", quote(&self.uuid)),
        ])
    }

    fn from(j: &Json) -> Disk {
        Disk { dev: str_of(j, "dev"), label: str_of(j, "label"), fs: str_of(j, "fs"), uuid: str_of(j, "uuid") }
    }
}

fn num(j: &Json, k: &str) -> u64 {
    j.num(k).unwrap_or(0.0) as u64
}

fn yes(j: &Json, k: &str) -> bool {
    j.get(k) == Some(&Json::Bool(true))
}

impl Drive {
    fn json(&self) -> String {
        fields(&[
            ("name", quote(&self.name)),
            ("size", self.size.to_string()),
            ("sector", self.sector.to_string()),
            ("removable", self.removable.to_string()),
            ("usb", self.usb.to_string()),
            ("model", quote(&self.model)),
            ("psboot", self.psboot.to_string()),
            ("table", quote(&self.table)),
            ("first", self.first.to_string()),
            ("end", self.end.to_string()),
            ("fs", quote(&self.fs)),
            ("label", quote(&self.label)),
            ("parts", list(&self.parts, Part::json)),
        ])
    }

    fn from(j: &Json) -> Drive {
        Drive {
            name: str_of(j, "name"),
            size: num(j, "size"),
            sector: num(j, "sector"),
            removable: yes(j, "removable"),
            usb: yes(j, "usb"),
            model: str_of(j, "model"),
            psboot: yes(j, "psboot"),
            table: str_of(j, "table"),
            first: num(j, "first"),
            end: num(j, "end"),
            fs: str_of(j, "fs"),
            label: str_of(j, "label"),
            parts: j.list("parts").iter().map(Part::from).collect(),
        }
    }
}

impl Part {
    fn json(&self) -> String {
        fields(&[
            ("n", self.n.to_string()),
            ("start", self.start.to_string()),
            ("size", self.size.to_string()),
            ("name", quote(&self.name)),
            ("type", quote(&self.kind)),
            ("fs", quote(&self.fs)),
            ("label", quote(&self.label)),
        ])
    }

    fn from(j: &Json) -> Part {
        Part {
            n: num(j, "n") as u32,
            start: num(j, "start"),
            size: num(j, "size"),
            name: str_of(j, "name"),
            kind: str_of(j, "type"),
            fs: str_of(j, "fs"),
            label: str_of(j, "label"),
        }
    }
}

impl ToPlugin {
    pub fn line(&self) -> String {
        match self {
            ToPlugin::Chose(n) => fields(&[("chose", n.to_string())]),
            ToPlugin::Typed(t) => fields(&[("typed", quote(t))]),
            ToPlugin::Back => fields(&[("back", "true".into())]),
            ToPlugin::Ok => fields(&[("ok", "true".into())]),
            ToPlugin::Error(e) => fields(&[("error", quote(e))]),
            ToPlugin::Status(s) => fields(&[("status", s.json())]),
            ToPlugin::Disks(d) => fields(&[("disks", list(d, Disk::json))]),
            ToPlugin::Drives(d) => fields(&[("drives", list(d, Drive::json))]),
            ToPlugin::Items(i) => fields(&[("items", list(i, Item::json))]),
            ToPlugin::Text(t) => fields(&[("text", quote(t))]),
            ToPlugin::Size(n) => fields(&[("size", n.to_string())]),
            ToPlugin::Unknown => fields(&[("unknown", "true".into())]),
        }
    }

    pub fn parse(line: &str) -> Option<ToPlugin> {
        let (k, j) = message(line)?;
        Some(match k.as_str() {
            "chose" => ToPlugin::Chose(j.num("chose")? as usize),
            "typed" => ToPlugin::Typed(j.str("typed")?.into()),
            "error" => ToPlugin::Error(j.str("error")?.into()),
            "status" => ToPlugin::Status(Status::from(j.get("status")?)?),
            "text" => ToPlugin::Text(j.str("text")?.into()),
            "size" => ToPlugin::Size(j.num("size")? as u64),
            "unknown" => ToPlugin::Unknown,
            "items" => ToPlugin::Items(j.list("items").iter().map(Item::from).collect()),
            "disks" => ToPlugin::Disks(j.list("disks").iter().map(Disk::from).collect()),
            "drives" => ToPlugin::Drives(j.list("drives").iter().map(Drive::from).collect()),
            "back" => ToPlugin::Back,
            "ok" => ToPlugin::Ok,
            _ => return None,
        })
    }
}

impl FromPlugin {
    pub fn line(&self) -> String {
        match self {
            FromPlugin::Spawn(id) => fields(&[("spawn", quote(id))]),
            FromPlugin::Resolve(h) => fields(&[("resolve", quote(h))]),
            FromPlugin::Disks => fields(&[("disks", "true".into())]),
            FromPlugin::Drives => fields(&[("drives", "true".into())]),
            FromPlugin::Mount(d) => fields(&[("mount", quote(d))]),
            FromPlugin::Uki(p) => fields(&[("uki", p.as_ref().map_or("true".into(), |p| quote(p)))]),
            FromPlugin::Panic(t) => fields(&[("panic", quote(t))]),
            FromPlugin::Choose { head, items, default } => {
                let c = fields(&[
                    ("head", quote(head)),
                    ("items", list(items, Item::json)),
                    ("default", default.to_string()),
                ]);
                fields(&[("choose", c)])
            }
            FromPlugin::Ask { label, note, text, secret } => {
                let a = fields(&[
                    ("label", quote(label)),
                    ("note", quote(note)),
                    ("text", quote(text)),
                    ("secret", secret.to_string()),
                ]);
                fields(&[("ask", a)])
            }
            FromPlugin::Busy { text, note } => {
                fields(&[("busy", fields(&[("text", quote(text)), ("note", quote(note))]))])
            }
            FromPlugin::Tell { label, note } => {
                fields(&[("tell", fields(&[("label", quote(label)), ("note", quote(note))]))])
            }
            FromPlugin::Boot(l) => fields(&[("boot", l.json())]),
            FromPlugin::Get { url, to, max, headers } => fields(&[("get", get_json(url, to, *max, headers))]),
            FromPlugin::Log(t) => fields(&[("log", quote(t))]),
            FromPlugin::Restart => fields(&[("restart", "true".into())]),
            FromPlugin::Offers(f) => fields(&[("offers", quote(f))]),
            FromPlugin::Open(f) => fields(&[("open", quote(f))]),
            FromPlugin::MayBoot => fields(&[("may_boot", "true".into())]),
        }
    }

    pub fn parse(line: &str) -> Option<FromPlugin> {
        let (k, j) = message(line)?;
        let v = j.get(&k)?;
        let s = |k| str_of(v, k);
        let text = || match v {
            Json::Str(t) => t.clone(),
            _ => String::new(),
        };
        Some(match k.as_str() {
            "spawn" => FromPlugin::Spawn(text()),
            "resolve" => FromPlugin::Resolve(text()),
            "disks" => FromPlugin::Disks,
            "drives" => FromPlugin::Drives,
            "mount" => FromPlugin::Mount(text()),
            "uki" => FromPlugin::Uki((*v != Json::Bool(true)).then(text)),
            "panic" => FromPlugin::Panic(text()),
            "choose" => FromPlugin::Choose {
                head: s("head"),
                items: v.list("items").iter().map(Item::from).collect(),
                default: v.num("default").unwrap_or(0.0) as usize,
            },
            "ask" => FromPlugin::Ask {
                label: s("label"),
                note: s("note"),
                text: s("text"),
                secret: v.get("secret") == Some(&Json::Bool(true)),
            },
            "busy" => FromPlugin::Busy { text: s("text"), note: s("note") },
            "tell" => FromPlugin::Tell { label: s("label"), note: s("note") },
            "boot" => FromPlugin::Boot(Launch::from(v)?),
            "get" => {
                let (url, to, max, headers) = get_from(v);
                FromPlugin::Get { url, to, max, headers }
            }
            "log" => FromPlugin::Log(text()),
            "restart" => FromPlugin::Restart,
            "offers" => FromPlugin::Offers(text()),
            "open" => FromPlugin::Open(text()),
            "may_boot" => FromPlugin::MayBoot,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn round_trips() {
        let item = Item { id: "a".into(), title: "Browse \"files\"".into(), ..Default::default() };
        let from = [
            FromPlugin::Spawn("scan".into()),
            FromPlugin::Resolve("boot.lan".into()),
            FromPlugin::Disks,
            FromPlugin::Drives,
            FromPlugin::Mount("/dev/vda1".into()),
            FromPlugin::Uki(Some("/a b.efi".into())),
            FromPlugin::Uki(None),
            FromPlugin::Panic("at x".into()),
            FromPlugin::Choose { head: "kroot: /".into(), items: vec![item.clone(), Item::default()], default: 1 },
            FromPlugin::Ask { label: "Arguments".into(), note: String::new(), text: "quiet".into(), secret: true },
            FromPlugin::Busy { text: "x".into(), note: "y".into() },
            FromPlugin::Tell { label: "x".into(), note: String::new() },
            FromPlugin::Boot(Launch {
                options: Some(vec!["c=1".into(), "a=\"b c\"".into()]),
                root: "/dev/vda".into(),
                ..Launch::new("t", Kernel::File("own".into()))
            }),
            FromPlugin::Boot(Launch {
                initrd: vec!["/usr/lib/a.img".into(), "/tmp/b\nc.cpio".into()],
                options: Some(vec![]),
                ..Launch::new("Install", Kernel::Own)
            }),
            FromPlugin::Boot(Launch::new("r", Kernel::Running)),
            FromPlugin::Get { url: "http://r/v2/".into(), to: "/x".into(), max: 9, headers: vec!["A: b".into()] },
            FromPlugin::Log("hi".into()),
            FromPlugin::Restart,
            FromPlugin::Offers("/run/a/b.iso".into()),
            FromPlugin::Open("/run/a/b.wim".into()),
            FromPlugin::MayBoot,
        ];
        // docs/plugin-abi.md has each line's key.
        let page = include_str!("../../../../docs/plugin-abi.md");
        let told = |line: &str| {
            let (k, _) = message(line).unwrap();
            assert!(
                [format!("`{k}`"), format!("`{{\"{k}\":")].iter().any(|k| page.contains(k)),
                "docs/plugin-abi.md does not say what `{k}` is"
            );
        };
        for m in from {
            told(&m.line());
            assert_eq!(FromPlugin::parse(&m.line()), Some(m));
        }
        let to = [
            ToPlugin::Chose(3),
            ToPlugin::Typed("a b".into()),
            ToPlugin::Back,
            ToPlugin::Ok,
            ToPlugin::Error("no".into()),
            ToPlugin::Status(Status { code: 404, authenticate: None }),
            ToPlugin::Disks(vec![Disk {
                dev: "/dev/vda".into(),
                label: "a".into(),
                fs: "ext4".into(),
                uuid: "u".into(),
            }]),
            ToPlugin::Drives(vec![]),
            ToPlugin::Drives(vec![
                Drive {
                    name: "nvme0n1".into(),
                    size: 2_000_398_934_016,
                    sector: 4096,
                    model: "Disk \"A\"".into(),
                    psboot: true,
                    table: "gpt".into(),
                    first: 24576,
                    end: 2_000_398_913_536,
                    parts: vec![
                        Part {
                            n: 1,
                            start: 1 << 20,
                            size: 512 << 20,
                            name: "EFI system".into(),
                            kind: "c12a7328-f81f-11d2-ba4b-00a0c93ec93b".into(),
                            fs: "vfat".into(),
                            label: "ESP".into(),
                        },
                        Part { n: 3, start: 513 << 20, size: 1 << 30, ..Default::default() },
                    ],
                    ..Default::default()
                },
                Drive {
                    name: "sdb".into(),
                    size: 8 << 30,
                    sector: 512,
                    removable: true,
                    usb: true,
                    fs: "iso9660".into(),
                    label: "LIVE".into(),
                    table: "mbr".into(),
                    parts: vec![Part { n: 5, kind: "0c".into(), ..Default::default() }],
                    ..Default::default()
                },
            ]),
            ToPlugin::Items(vec![item.clone()]),
            ToPlugin::Text("/run/x".into()),
            ToPlugin::Size((1 << 53) - 1),
            ToPlugin::Unknown,
        ];
        for m in to {
            told(&m.line());
            assert_eq!(ToPlugin::parse(&m.line()), Some(m));
        }
        assert_eq!(FromPlugin::parse("{\"what\":1}"), None);
        // One key, which says what it is.
        assert_eq!(FromPlugin::parse(r#"{"log":"a","restart":true}"#), None);
        assert_eq!(Hook::parse(r#"{"early":true,"stop":true}"#), None);
        assert_eq!(ToPlugin::parse(r#"{"back":true,"ok":true}"#), None);
        assert_eq!((Answer::parse("{}"), Answer::parse(r#"{"what":1}"#)), (None, None));
        let root = Root { dev: "/run/net".into(), spec: "net".into(), name: "a \"b\"".into(), icon: "net".into() };
        let boot = Boot {
            kernel: "/k".into(),
            options: vec!["quiet".into(), "a=\"b c\"".into()],
            extra: vec![],
            ..Default::default()
        };
        let hooks = [
            Hook::Early,
            Hook::Scanning { dev: "/dev/vda1".into(), root: "/mnt".into() },
            Hook::Scanned(vec![root.clone(), Root::default()]),
            Hook::Roots,
            Hook::Arguments(vec![]),
            Hook::Start,
            Hook::Items(Place::Corner),
            Hook::Picked(Place::Advanced, "browse".into()),
            Hook::Prepare(boot.clone()),
            Hook::Stop,
            Hook::Thread("t".into()),
            Hook::Get { url: "https://a/b".into(), to: "/run/x".into(), max: 1 << 40, headers: vec![] },
            Hook::Get { url: "https://a".into(), to: "/x".into(), max: 1, headers: vec!["Accept: a/b".into()] },
            Hook::Items(Place::Menu(Place::NETWORK.into())),
            Hook::Address("quay.io/fedora/fedora-bootc:43".into()),
            Hook::Offers("/run/a/b.iso".into()),
            Hook::Open("/run/a/b.vhdx".into()),
        ];
        for h in hooks {
            told(&h.line());
            assert_eq!(Hook::parse(&h.line()), Some(h));
        }
        let answers = [
            Answer::None,
            Answer::Done,
            Answer::Roots(vec![root]),
            Answer::Words(vec!["ip=dhcp".into()]),
            Answer::Items(vec![item]),
            Answer::Rescan,
            Answer::Boot(boot),
            Answer::Size(5 << 30),
            Answer::Error("no".into()),
            Answer::Status(Status { code: 401, authenticate: Some("Bearer realm=\"https://r/t\"".into()) }),
        ];
        for a in answers {
            told(&a.line());
            assert_eq!(Answer::parse(&a.line()), Some(a));
        }
        for (role, os) in ROLES.map(|r| (r.0, Os::None)).into_iter().chain(SYSTEMS.map(|o| (Role::None, o.0))) {
            let a = Answer::Items(vec![Item { role, os, ..Default::default() }]);
            assert_eq!(Answer::parse(&a.line()), Some(a));
        }
    }
}
