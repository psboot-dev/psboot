//! `psbootctl theme import-burg`: a BURG theme as a psboot one, in psboot/themes/<name>/ on the ESP.
//!
//! BURG's `theme` file and those it includes are a tree (lib/uitree.c): `name { key = "value" ... }`, `#` to the
//! line's end left out; `+name {` adds to a node there is, `-name {` empties it first, `name {` adds another (at
//! the top: empties the one there is); `include "file"` (`-include`: if it is there) reads a file into the node,
//! from the one's directory; `$$` in a value is that directory.
//!
//! What carries over: the screen's background, the menu text's colour, the progress bar's as the selection's, and
//! each OS class's icon, its grey one as the icon and its coloured one as `icons/selected/`. Not BURG's panels,
//! frames, progress bar, menus or PF2 fonts: psboot draws its own menu.
use std::fs;
use std::path::{Path, PathBuf};

/// BURG's colour names, in VGA order (menu/ext/data_type.c).
const NAMED: &[(&str, &str)] = &[
    ("black", "#000000"),
    ("blue", "#0000aa"),
    ("green", "#00aa00"),
    ("cyan", "#00aaaa"),
    ("red", "#aa0000"),
    ("magenta", "#aa00aa"),
    ("brown", "#aa5500"),
    ("light-gray", "#aaaaaa"),
    ("dark-gray", "#555555"),
    ("light-blue", "#5555ff"),
    ("light-green", "#55ff55"),
    ("light-cyan", "#55ffff"),
    ("light-red", "#ff5555"),
    ("light-magenta", "#ff55ff"),
    ("yellow", "#ffff55"),
    ("white", "#ffffff"),
];

/// BURG's class names (burg.cfg's `--class`) whose systems psboot calls otherwise: os-release IDs, psboot's own.
const CLASSES: &[(&str, &[&str])] = &[
    ("macosx", &["macos"]),
    ("osx", &["macos"]),
    ("mac", &["macos"]),
    ("suse", &["opensuse", "suse"]),
    ("opensuse", &["opensuse", "suse"]),
    ("archlinux", &["arch"]),
    ("mint", &["linuxmint"]),
    ("shutdown", &["power"]),
    ("restart", &["restart"]),
];

/// Files included in files included in ... at most.
const DEPTH: usize = 16;

#[derive(Default, Debug)]
struct Node {
    name: String,
    props: Vec<(String, String)>,
    children: Vec<Node>,
}

impl Node {
    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    fn prop(&self, key: &str) -> Option<&str> {
        self.props.iter().find(|p| p.0 == key).map(|p| p.1.as_str())
    }

    fn set(&mut self, key: &str, value: String) {
        match self.props.iter_mut().find(|p| p.0 == key) {
            Some(p) => p.1 = value,
            None => self.props.push((key.into(), value)),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Open,
    Close,
    Eq,
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = vec![];
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            c if c.is_whitespace() => {}
            '#' => {
                for c in it.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '{' => out.push(Token::Open),
            '}' => out.push(Token::Close),
            '=' => out.push(Token::Eq),
            '"' => {
                let mut w = String::new();
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => w.extend(it.next()),
                        c => w.push(c),
                    }
                }
                out.push(Token::Word(w));
            }
            c => {
                let mut w = String::from(c);
                while let Some(&c) = it.peek() {
                    if c.is_whitespace() || "{}=\"".contains(c) {
                        break;
                    }
                    w.push(c);
                    it.next();
                }
                out.push(Token::Word(w));
            }
        }
    }
    out
}

/// `path` read into `node`; `top`: `node` is the tree's root.
fn load(path: &Path, node: &mut Node, top: bool, depth: usize, warn: &mut Vec<String>) {
    if depth > DEPTH {
        warn.push(format!("{}: included too deep", path.display()));
        return;
    }
    let text = match fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => return warn.push(format!("{}: {e}", path.display())),
    };
    let here = path.parent().unwrap_or(Path::new("."));
    let t = tokens(&text);
    let mut i = 0;
    block(&t, &mut i, node, top, here, depth, warn);
}

/// Tokens from `i` into `node`, to the `}` that closes it or the end.
fn block(t: &[Token], i: &mut usize, node: &mut Node, top: bool, here: &Path, depth: usize, warn: &mut Vec<String>) {
    while *i < t.len() {
        let next = t.get(*i + 1);
        match (&t[*i], next) {
            (Token::Close, _) => {
                *i += 1;
                return;
            }
            (Token::Word(w), Some(Token::Word(f))) if w == "include" || w == "-include" => {
                let p = here.join(f);
                if p.is_file() {
                    load(&p, node, top, depth + 1, warn);
                } else if w == "include" {
                    warn.push(format!("{}: not there", p.display()));
                }
                *i += 2;
            }
            (Token::Word(k), Some(Token::Eq)) => {
                let v = match t.get(*i + 2) {
                    Some(Token::Word(v)) => {
                        *i += 3;
                        v.replace("$$", &here.to_string_lossy())
                    }
                    _ => {
                        *i += 2;
                        String::new()
                    }
                };
                node.set(k, v);
            }
            (Token::Word(n), Some(Token::Open)) => {
                let (name, merge, replace) = match (n.strip_prefix('+'), n.strip_prefix('-')) {
                    (Some(m), _) => (m, true, false),
                    (_, Some(r)) => (r, false, true),
                    _ => (n.as_str(), false, top),
                };
                let found = (merge || replace).then(|| node.children.iter().position(|c| c.name == name)).flatten();
                let at = match found {
                    Some(at) => {
                        if replace {
                            node.children[at] = Node { name: name.into(), ..Default::default() };
                        }
                        at
                    }
                    None => {
                        node.children.push(Node { name: name.into(), ..Default::default() });
                        node.children.len() - 1
                    }
                };
                *i += 2;
                block(t, i, &mut node.children[at], false, here, depth, warn);
            }
            _ => *i += 1,
        }
    }
}

/// A colour field's colour as #rrggbb: `#rgb`, `#rrggbb` or a name; of `graphics/text fg/text bg`, the first.
fn color(spec: &str) -> Option<String> {
    let s = spec.split('/').next()?.trim().to_ascii_lowercase().replace("grey", "gray");
    let s = if s == "gray" { "light-gray".to_string() } else { s };
    if let Some((_, c)) = NAMED.iter().find(|n| n.0 == s) {
        return Some(c.to_string());
    }
    let h = s.strip_prefix('#')?;
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match h.len() {
        3 => Some(format!("#{}", h.chars().flat_map(|c| [c, c]).collect::<String>())),
        6 => Some(format!("#{h}")),
        _ => None,
    }
}

/// `normal:selected`.
fn pair(spec: &str) -> (&str, Option<&str>) {
    match spec.split_once(':') {
        Some((a, b)) => (a, Some(b)),
        None => (spec, None),
    }
}

/// An image field's file (`file[,scale[,colour]]`), when it is one.
fn image(spec: &str) -> Option<PathBuf> {
    let f = spec.split(',').next()?.trim();
    (!f.is_empty() && f != "none").then(|| PathBuf::from(f)).filter(|p| p.is_file())
}

/// A PNG's width, from its header.
fn png_width(b: &[u8]) -> Option<u32> {
    if !b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some(u32::from_be_bytes(b.get(16..20)?.try_into().ok()?))
}

/// What an import did and did not carry over.
#[derive(Default, Debug)]
pub struct Report {
    pub classes: Vec<String>,
    pub warnings: Vec<String>,
    pub left_out: Vec<String>,
}

/// The files a psboot theme for the BURG theme in `src` has: their names under its directory, and their bytes.
fn convert(src: &Path, r: &mut Report) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let main = src.join("theme");
    if !main.is_file() {
        return Err(format!("{}: no BURG theme file (a GRUB 2 theme.txt is another format)", main.display()));
    }
    let mut root = Node::default();
    load(&main, &mut root, true, 0, &mut r.warnings);
    let none = Node::default();
    let class = root.child("class").unwrap_or(&none);
    let mut files = vec![];
    // PNG and SVG as they are; psboot reads no other.
    let mut take = |from: &Path, to: &str, r: &mut Report| -> Option<Vec<u8>> {
        let ext = from.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if ext != "png" && ext != "svg" {
            r.warnings.push(format!("{}: only PNG and SVG; convert it to PNG first", from.display()));
            return None;
        }
        let b = fs::read(from).map_err(|e| r.warnings.push(format!("{}: {e}", from.display()))).ok()?;
        files.push((PathBuf::from(format!("{to}.{ext}")), b.clone()));
        Some(b)
    };
    let mut toml = vec![format!("# The BURG theme {:?}, by psbootctl theme import-burg.", file_name(src))];
    toml.push("[background]".into());

    let bg = [root.child("screen"), class.child("screen")].into_iter().flatten().find_map(|n| n.prop("background"));
    if let Some(bg) = bg {
        let first = pair(bg).0;
        match image(first) {
            Some(f) => {
                if take(&f, "background", r).is_some() {
                    let ext = f.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
                    toml.push(format!("image = \"background.{ext}\""));
                }
                if let Some(s) = first.split(',').nth(1).map(str::trim).filter(|s| !s.is_empty()) {
                    r.left_out.push(format!("the background's scaling ({s}): psboot fills the screen"));
                }
            }
            None => {
                if let Some(c) = first.rsplit(',').find_map(color) {
                    toml.push(format!("color = \"{c}\""));
                }
            }
        }
    }
    toml.push("vignette = 0".into());

    // The menu text's class: a text's in template_menuitem, else `text`.
    let mut texts = vec![];
    fn walk<'a>(n: &'a Node, out: &mut Vec<&'a str>) {
        for c in &n.children {
            match (c.name.as_str(), c.prop("class")) {
                ("text", cls) => out.push(cls.unwrap_or("text")),
                ("panel", Some(cls)) => out.push(cls),
                _ => {}
            }
            walk(c, out);
        }
    }
    walk(root.child("template_menuitem").unwrap_or(&none), &mut texts);
    if !texts.iter().any(|&t| t == "text") && root.child("template_menuitem").is_some() {
        r.left_out.push("menu items without names (BURG draws icons alone there)".into());
    }
    toml.extend([String::new(), "[colors]".to_string()]);
    let colors = texts.iter().chain(&["text"]).filter_map(|n| class.child(n)?.prop("color")).next().map(pair);
    if let Some((normal, selected)) = colors {
        if let Some(c) = color(normal) {
            toml.push(format!("text = \"{c}\""));
        }
        if let Some(c) = selected.and_then(color).filter(|s| Some(s) != color(normal).as_ref()) {
            r.left_out.push(format!("the picked entry's text colour {c}: psboot has one"));
        }
    }
    if let Some(c) = class.child("progressbar").and_then(|p| p.prop("color")).and_then(|c| color(pair(c).0)) {
        toml.extend([format!("selection = \"{c}\""), "selection_alpha = 0.35".into()]);
    }

    let mut fonts: Vec<&str> = [class].into_iter().chain(&class.children).filter_map(|n| n.prop("font")).collect();
    fonts.sort();
    fonts.dedup();
    if !fonts.is_empty() {
        r.left_out.push(format!("PF2 fonts ({}): set [fonts] regular to a TTF or OTF", fonts.join(", ")));
    }

    let mut widths = vec![];
    for c in &class.children {
        let Some((normal, selected)) = c.prop("image").map(pair) else { continue };
        let (n, s) = (image(normal), selected.and_then(image));
        if n.is_none() && s.is_none() {
            r.warnings.push(format!("class {}: no picture at {}", c.name, c.prop("image").unwrap_or_default()));
            continue;
        }
        let name = c.name.as_str();
        let ids = CLASSES.iter().find(|m| m.0 == name).map_or(vec![name], |m| m.1.to_vec());
        if ids.iter().any(|id| id.is_empty() || id.contains('/') || id.starts_with('.')) {
            continue;
        }
        for id in ids {
            let main = n.as_ref().or(s.as_ref()).unwrap();
            if let Some(b) = take(main, &format!("icons/{id}"), r) {
                widths.extend(png_width(&b));
            }
            if let (Some(_), Some(s)) = (&n, &s) {
                take(s, &format!("icons/selected/{id}"), r);
            }
        }
        r.classes.push(c.name.clone());
    }
    if !widths.is_empty() {
        widths.sort();
        let w = widths[widths.len() / 2].clamp(48, 320);
        toml.extend(["".into(), "[layout]".into(), format!("icon = {w}")]);
    }
    files.push(("theme.toml".into(), (toml.join("\n") + "\n").into_bytes()));
    Ok(files)
}

fn file_name(p: &Path) -> String {
    p.canonicalize().unwrap_or(p.into()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The BURG theme in `src` as the psboot theme `name` in `themes`; one there already only with `force`.
pub fn import(src: &Path, themes: &Path, name: &str, force: bool) -> Result<Report, String> {
    if name.is_empty() || name.starts_with('.') || name.contains('/') {
        return Err(format!("{name:?}: not a theme's name"));
    }
    let mut r = Report::default();
    let files = convert(src, &mut r)?;
    let dir = themes.join(name);
    if dir.exists() {
        if !force {
            return Err(format!("{}: there already (--force replaces it)", dir.display()));
        }
        fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    for (f, b) in files {
        super::put(&dir.join(f), &b)?;
    }
    Ok(r)
}

/// `psbootctl theme import-burg <dir> [<name>]`.
pub fn run(esp: &Path, src: &str, name: Option<&str>, force: bool) -> Result<(), String> {
    let src = Path::new(src);
    let name = name.map(String::from).unwrap_or_else(|| file_name(src));
    let themes = esp.join("psboot/themes");
    let r = import(src, &themes, &name, force)?;
    println!("{}: {} systems' icons ({})", themes.join(&name).display(), r.classes.len(), r.classes.join(" "));
    r.warnings.iter().for_each(|w| println!("  warning: {w}"));
    r.left_out.iter().for_each(|l| println!("  left out: {l}"));
    println!("psbootctl config set psboot.theme={name} uses it");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(w.to_be_bytes());
        b
    }

    #[test]
    fn tree() {
        let t = tokens("a { b = \"x y\" # no\n c = d }");
        assert_eq!(t.len(), 9);
        assert_eq!(t[4], Token::Word("x y".into()));
        assert_eq!(color("cyan/blue"), Some("#00aaaa".into()));
        assert_eq!(color("#FfF/light-gray"), Some("#ffffff".into()));
        assert_eq!(color("light-grey"), Some("#aaaaaa".into()));
        assert_eq!(color("#0x2550"), None);
        assert_eq!(png_width(&png(128)), Some(128));
    }

    #[test]
    fn imports() {
        let top = std::env::temp_dir().join(format!("psbootctl-burg-{}", std::process::id()));
        let (src, icons) = (top.join("themes/mine"), top.join("themes/icons"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&icons).unwrap();
        fs::write(src.join("bg.png"), png(1024)).unwrap();
        fs::write(src.join("desk.jpg"), b"jpg").unwrap();
        for f in ["grey_ubuntu", "large_ubuntu", "grey_osx", "large_osx"] {
            fs::write(icons.join(format!("{f}.png")), png(128)).unwrap();
        }
        fs::write(
            icons.join("hover"),
            "+class {\n -ubuntu { image = \"$$/grey_ubuntu.png:$$/large_ubuntu.png\" }\n \
             -macosx { image = \"$$/grey_osx.png:$$/large_osx.png\" }\n -gone { image = \"$$/no.png\" }\n}\n",
        )
        .unwrap();
        fs::write(
            src.join("style"),
            "+class {\n text { color = \"light-gray:black\" font = \"Sans Bold 16\" }\n \
             progressbar { color = \"#fff:#834668\" }\n}\n",
        )
        .unwrap();
        fs::write(
            src.join("theme"),
            "include \"style\"\ninclude \"../icons/hover\"\n-include \"nothing\"\n\
             screen { background = \"$$/bg.png,minfit\" }\ntemplate_menuitem { panel { image { } } }\n",
        )
        .unwrap();
        let out = top.join("esp/psboot/themes");
        let r = import(&src, &out, "mine", false).unwrap();
        assert_eq!(r.classes, ["ubuntu", "macosx"]);
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        assert_eq!(r.left_out.len(), 4, "{:?}", r.left_out);
        let toml = fs::read_to_string(out.join("mine/theme.toml")).unwrap();
        for l in ["image = \"background.png\"", "text = \"#aaaaaa\"", "selection = \"#ffffff\"", "icon = 128"] {
            assert!(toml.contains(l), "{toml}");
        }
        for f in ["background.png", "icons/ubuntu.png", "icons/selected/ubuntu.png", "icons/macos.png"] {
            assert!(out.join("mine").join(f).is_file(), "{f}");
        }
        assert!(import(&src, &out, "mine", false).is_err());
        assert!(import(&src, &out, "mine", true).is_ok());
        assert!(import(&src, &out, "../x", true).is_err());
        // A JPEG background: said, not taken.
        fs::write(src.join("theme"), "screen { background = \"$$/desk.jpg\" }\n").unwrap();
        let r = import(&src, &out, "jpeg", false).unwrap();
        assert!(r.warnings[0].contains("convert it to PNG"));
        assert!(!fs::read_to_string(out.join("jpeg/theme.toml")).unwrap().contains("image"));
        fs::remove_dir_all(top).unwrap();
    }
}
