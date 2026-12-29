//! The shared objects: loaded, started, their hooks called, and what psboot exports to them.
use super::FILES;
use super::calls::answer;
use crate::{log, so, ui};
use psboot_plugin::{self as abi, Answer, DIR, FromPlugin, Hook, Host, ToPlugin, VERSION};
use std::alloc::{Layout, alloc, dealloc};
use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

type Start = unsafe extern "C" fn(*const Host);
type HookFn = unsafe extern "C" fn(*const u8, usize, *mut usize) -> *mut u8;

pub(super) struct Object {
    pub(super) name: String,
    pub(super) hook: HookFn,
}

static HOST: Host =
    Host { version: VERSION, size: size_of::<Host>() as u32, alloc: host_alloc, free: host_free, call: host_call };

/// The plugin psboot is in, and whether one of its items was picked.
pub(super) struct In {
    pub(super) k: usize,
    pub(super) picked: bool,
    pub(super) busy: Option<ui::Busy>,
    /// What a file it had another plugin open brought.
    pub(super) brought: Option<Answer>,
}

thread_local! {
    pub(super) static IN: RefCell<Option<In>> = const { RefCell::new(None) };
}

unsafe extern "C" fn host_alloc(n: usize, align: usize) -> *mut u8 {
    Layout::from_size_align(n.max(1), align).map_or(std::ptr::null_mut(), |l| unsafe { alloc(l) })
}

unsafe extern "C" fn host_free(p: *mut u8, n: usize, align: usize) {
    if let Ok(l) = Layout::from_size_align(n.max(1), align) {
        unsafe { dealloc(p, l) }
    }
}

unsafe extern "C" fn host_call(p: *const u8, n: usize, len: *mut usize) -> *mut u8 {
    let line = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    let answer = match FromPlugin::parse(&line) {
        Some(m) => answer(m),
        None => {
            log!("a plugin said: {line}");
            ToPlugin::Unknown
        }
    };
    let answer = answer.line();
    let out = unsafe { host_alloc(answer.len(), 1) };
    if !out.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(answer.as_ptr(), out, answer.len());
            *len = answer.len();
        }
    }
    out
}

static STACK_GUARD: OnceLock<usize> = OnceLock::new();

/// A canary for code built with a stack protector; its low byte 0, as glibc's, ends a string overflow.
fn stack_guard() -> &'static usize {
    STACK_GUARD.get_or_init(|| {
        let mut b = [0u8; 8];
        if fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
            log!("no /dev/urandom: the plugins' stack guard is the clock's");
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            b = (now.as_nanos() as u64).to_le_bytes();
        }
        u64::from_le_bytes(b) as usize & !0xff
    })
}

/// What psboot exports to plugins, besides [`Host`]: [`abi::IMPORTS`], what core and alloc call for.
fn export(name: &str) -> Option<usize> {
    unsafe extern "C" fn never() -> ! {
        std::process::abort()
    }
    Some(match name {
        "memcpy" => libc::memcpy as *const () as usize,
        "memmove" => libc::memmove as *const () as usize,
        "memset" => libc::memset as *const () as usize,
        "memcmp" | "bcmp" => libc::memcmp as *const () as usize,
        "strlen" => libc::strlen as *const () as usize,
        // getrandom's; ring's on arm64; C code built with a stack protector.
        "syscall" => libc::syscall as *const () as usize,
        "__errno_location" => libc::__errno_location as *const () as usize,
        "getauxval" => libc::getauxval as *const () as usize,
        "__stack_chk_fail" => never as *const () as usize,
        "__stack_chk_guard" => stack_guard() as *const usize as usize,
        // core's prebuilt landing pads name these; a plugin never unwinds.
        "_Unwind_Resume" | "rust_eh_personality" => never as *const () as usize,
        _ => return None,
    })
}

/// Loads the shared objects in DIR, each once: one left out is not looked at again.
pub(super) fn load() {
    static LOADING: Mutex<()> = Mutex::new(());
    let _loading = LOADING.lock().unwrap_or_else(|e| e.into_inner());
    let dir = fs::read_dir(Path::new("/").join(DIR)).into_iter().flatten().flatten().map(|e| e.path());
    let mut files: Vec<PathBuf> = dir.filter(|p| p.extension().is_some_and(|e| e == "so")).collect();
    files.sort();
    for f in files {
        let name = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let loaded = FILES.objects.lock().unwrap().iter().any(|p| p.name == name);
        if loaded || FILES.refused.lock().unwrap().contains(&name) {
            continue;
        }
        if let Err(e) = add(&f, &name) {
            log!("plugin {name}.so: {e}");
            FILES.refused.lock().unwrap().push(name);
            continue;
        }
        log!("plugin {name}.so");
        let k = FILES.objects.lock().unwrap().len() - 1;
        call(k, false, Hook::Early);
    }
}

/// Starts the plugin in the file `f` and puts it among [`FILES`]' as `name`; why it is none for this psboot.
fn add(f: &Path, name: &str) -> Result<(), String> {
    let o = fs::read(f).and_then(|b| so::map(&b)).map_err(|e| e.to_string())?;
    let found = (o.symbol("psboot_plugin_start"), o.symbol("psboot_plugin_hook"));
    let (Some(start), Some(hook)) = found else { return Err("not a psboot plugin".into()) };
    // Before anything of it is linked or runs.
    made_for(o.number("psboot_plugin_version")).inspect_err(|_| FILES.others.lock().unwrap().push(name.into()))?;
    o.link(&export).map_err(|e| e.to_string())?;
    let (start, hook) =
        unsafe { (std::mem::transmute::<usize, Start>(start), std::mem::transmute::<usize, HookFn>(hook)) };
    let k = FILES.objects.lock().unwrap().len();
    *FILES.starting.lock().unwrap() = Some(name.into());
    inside(k, false, || unsafe { start(&HOST) });
    *FILES.starting.lock().unwrap() = None;
    o.keep();
    FILES.objects.lock().unwrap().push(Object { name: name.into(), hook });
    Ok(())
}

/// Whether psboot runs a plugin of version `v`, None: one from before 6.0, which says none; why not.
fn made_for(v: Option<u32>) -> Result<(), String> {
    let (hm, hn) = abi::split(VERSION);
    let Some(v) = v else { return Err(format!("made for plugin version 5 or older; this psboot has {hm}.{hn}")) };
    let (m, n) = abi::split(v);
    match abi::fits(VERSION, v) {
        true => Ok(()),
        false => Err(format!("made for plugin version {m}.{n}; this psboot has {hm}.{hn}")),
    }
}

/// For the menu: the .psb files left out and why, and the plugins made for another psboot.
pub fn notes() -> Vec<String> {
    let others = FILES.others.lock().unwrap();
    let left = "Plugins for another version of psboot, left out";
    let others = (!others.is_empty())
        .then(|| format!("{left}: {}. Replace their .psb files with this release's", others.join(", ")));
    let files = psboot_psb::left_out().into_iter().map(|(name, why)| format!("{name} left out: {why}"));
    files.chain(others).collect()
}

/// The .psb files with a plugin made for another psboot, as [`psboot_psb::left_out`] has those left out.
#[cfg(feature = "net")]
pub(crate) fn others() -> Vec<(String, String)> {
    let others = FILES.others.lock().unwrap();
    others.iter().map(|n| (crate::network::psb(n), "it is for another version of psboot".into())).collect()
}

/// The name of plugin `k`, for a message.
pub(super) fn name_of(k: usize) -> String {
    let loaded = FILES.objects.lock().unwrap().get(k).map(|p| p.name.clone());
    loaded.or_else(|| FILES.starting.lock().unwrap().clone()).unwrap_or_else(|| "unknown".into())
}

/// Plugin `k` panicked: its hook is called no more, as a lock it held then stays held.
pub(super) fn silence(k: usize) {
    unsafe extern "C" fn none(_: *const u8, _: usize, _: *mut usize) -> *mut u8 {
        std::ptr::null_mut()
    }
    if let Some(p) = FILES.objects.lock().unwrap().get_mut(k) {
        p.hook = none;
    }
}

/// Calls the hook of plugin `k`; `picked`: it may show things.
pub(super) fn call(k: usize, picked: bool, h: Hook) -> Answer {
    let Some(f) = FILES.objects.lock().unwrap().get(k).map(|p| p.hook) else { return Answer::None };
    let line = h.line();
    inside(k, picked, || {
        let mut n = 0;
        let p = unsafe { f(line.as_ptr(), line.len(), &mut n) };
        if p.is_null() {
            return Answer::None;
        }
        let a = std::str::from_utf8(unsafe { std::slice::from_raw_parts(p, n) }).ok().and_then(Answer::parse);
        unsafe { host_free(p, n, 1) };
        match a.unwrap_or(Answer::None) {
            Answer::Done => IN.with(|i| i.borrow_mut().as_mut()?.brought.take()).unwrap_or(Answer::Done),
            a => a,
        }
    })
}

/// Calls the hook of every plugin, in the order they loaded.
pub(super) fn all(h: impl Fn() -> Hook) -> Vec<(usize, Answer)> {
    let n = FILES.objects.lock().unwrap().len();
    (0..n).map(|k| (k, call(k, false, h()))).collect()
}

/// Runs `f` as plugin `k`.
fn inside<T>(k: usize, picked: bool, f: impl FnOnce() -> T) -> T {
    let outer = IN.with(|i| i.borrow_mut().replace(In { k, picked, busy: None, brought: None }));
    let r = f();
    IN.with(|i| *i.borrow_mut() = outer);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::so::tests::{PAGE, built};

    /// Its version is read before it is linked: `needs` nothing psboot exports, and nothing in it could run.
    #[test]
    fn another_version_is_refused_before_it_runs() {
        let file = std::env::temp_dir().join(format!("psboot-another-{}.so", std::process::id()));
        let at = |n: usize| Some(PAGE + n);
        let add = |name: &str, version: Option<u32>| {
            let mut symbols =
                vec![("psboot_plugin_start", at(8)), ("psboot_plugin_hook", at(8)), ("of a later libc", None)];
            symbols.extend(version.map(|_| ("psboot_plugin_version", at(0))));
            fs::write(&file, built(&symbols, &[], &version.unwrap_or(0).to_le_bytes())).unwrap();
            super::add(&file, name).unwrap_err()
        };
        let (m, n) = abi::split(VERSION);
        assert_eq!(add("old", None), format!("made for plugin version 5 or older; this psboot has {m}.{n}"));
        let newer = add("newer", Some(abi::version(m, n + 1)));
        assert_eq!(newer, format!("made for plugin version {m}.{}; this psboot has {m}.{n}", n + 1));
        assert!(add("next", Some(abi::version(m + 1, 0))).starts_with(&format!("made for plugin version {}.0", m + 1)));
        assert!(notes().iter().any(|n| n.contains(": old, newer, next. ")));
        fs::write(&file, built(&[("f", at(0))], &[], &[0])).unwrap();
        assert_eq!(super::add(&file, "none"), Err("not a psboot plugin".into()));
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn what_a_plugin_may_need_is_exported() {
        assert!(abi::IMPORTS.iter().all(|n| export(n).is_some()) && export("malloc").is_none());
        let page = include_str!("../../../../../docs/plugin-abi.md");
        assert!(abi::IMPORTS.iter().all(|n| page.contains(&format!("`{n}`"))));
    }

    #[test]
    fn a_call_this_psboot_does_not_have_is_answered() {
        let line = r#"{"later":{"a":1}}"#;
        let mut n = 0;
        let p = unsafe { host_call(line.as_ptr(), line.len(), &mut n) };
        let said = unsafe { std::slice::from_raw_parts(p, n) }.to_vec();
        unsafe { host_free(p, n, 1) };
        assert_eq!(said, br#"{"unknown":true}"#);
    }
}
