//! Plugins in `.psb` files ([`psboot_psb`]) from psboot's directory: drivers and firmware, and shared objects
//! ([`psboot_plugin`]) loaded into psboot that get its hooks, show what they ask for and hand over what to boot.
mod calls;
mod files;
mod objects;
pub use files::FILES;
#[cfg(feature = "net")]
pub use files::{address, get};
pub use objects::notes;
#[cfg(feature = "net")]
pub(crate) use objects::others;

#[cfg(all(test, feature = "net"))]
mod tests {
    use super::FILES;
    use super::calls::download;
    use super::objects::{Object, name_of};
    use psboot_plugin::{self as abi, ToPlugin};
    use std::io::Read;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn a_refusal_keeps_its_status() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v2/", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let answers = ["401 No\r\nWWW-Authenticate: Bearer realm=\"http://r/token\"\r\n", "404 No\r\n"];
            for (s, a) in l.incoming().zip(answers) {
                let mut s = s.unwrap();
                let mut b = [0u8; 512];
                let _ = s.read(&mut b);
                let _ = s.write_all(format!("HTTP/1.0 {a}\r\n").as_bytes());
            }
        });
        let to = std::env::temp_dir().join(format!("psboot-plugins-{}", std::process::id()));
        let get = || download(&url, to.to_str().unwrap(), 100, &[]);
        let asks = abi::Status { code: 401, authenticate: Some("Bearer realm=\"http://r/token\"".into()) };
        assert_eq!(get(), ToPlugin::Status(asks));
        assert_eq!(get(), ToPlugin::Status(abi::Status { code: 404, authenticate: None }));
        assert!(matches!(download("http://u@h/", to.to_str().unwrap(), 100, &[]), ToPlugin::Error(_)));
    }

    #[test]
    fn a_plugin_by_its_name() {
        unsafe extern "C" fn hook(_: *const u8, _: usize, _: *mut usize) -> *mut u8 {
            std::ptr::null_mut()
        }
        let k = {
            let mut loaded = FILES.objects.lock().unwrap();
            loaded.push(Object { name: "named".into(), hook });
            loaded.len() - 1
        };
        assert_eq!((name_of(k), name_of(usize::MAX)), ("named".to_string(), "unknown".to_string()));
        // One that panics in its start is not loaded yet.
        *FILES.starting.lock().unwrap() = Some("starting".into());
        assert_eq!(name_of(usize::MAX), "starting");
        *FILES.starting.lock().unwrap() = None;
        FILES.objects.lock().unwrap().retain(|p| p.name != "named");
    }
}
