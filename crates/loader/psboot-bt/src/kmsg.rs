//! The kernel's Bluetooth messages, for the menu after a failure.
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;

const KEPT: usize = 3;

/// A line that names an adapter, hci<n>: not xhci's.
fn adapter(msg: &str) -> bool {
    msg.match_indices("hci").any(|(i, _)| {
        let before = msg[..i].chars().next_back().is_some_and(char::is_alphanumeric);
        !before && msg[i + 3..].starts_with(|c: char| c.is_ascii_digit())
    })
}

/// A line of hidp's: not one of hidpp's, Logitech's.
fn hidp(msg: &str) -> bool {
    msg.match_indices("hidp").any(|(i, w)| !msg[i + w.len()..].starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// A line that names a HID device on the Bluetooth bus, 0005:<vendor>:, whatever its driver: not a PCI device of
/// domain 5 (0005:01:00.0).
fn hid(msg: &str) -> bool {
    msg.match_indices("0005:").any(|(i, w)| {
        let (before, id) = (msg[..i].chars().next_back(), &msg.as_bytes()[i + w.len()..]);
        !before.is_some_and(char::is_alphanumeric)
            && id.get(4) == Some(&b':')
            && id[..4].iter().all(u8::is_ascii_hexdigit)
    })
}

/// A Bluetooth line: the subsystem's, a driver's ([`crate::DRIVERS`]), an adapter's or a device's.
fn wanted(msg: &str) -> bool {
    msg.contains("Bluetooth") || crate::DRIVERS.iter().any(|d| msg.contains(d)) || adapter(msg) || hidp(msg) || hid(msg)
}

pub struct Kmsg {
    file: Option<File>,
    /// The last few.
    pub lines: Vec<String>,
}

impl Kmsg {
    pub fn open() -> Kmsg {
        let f = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open("/dev/kmsg");
        Kmsg { file: f.ok(), lines: vec![] }
    }

    pub fn read(&mut self) {
        let Some(f) = self.file.as_mut() else { return };
        let mut b = [0u8; 2048];
        loop {
            match f.read(&mut b) {
                Ok(n) if n > 0 => {
                    let rec = String::from_utf8_lossy(&b[..n]);
                    let msg = rec.split_once(';').map_or("", |(_, m)| m).lines().next().unwrap_or("");
                    if wanted(msg) {
                        self.lines.push(msg.to_string());
                        let old = self.lines.len().saturating_sub(KEPT);
                        self.lines.drain(..old);
                    }
                }
                // EPIPE: records went by; the next read goes on.
                Err(e) if e.raw_os_error() == Some(libc::EPIPE) => {}
                _ => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn adapters() {
        assert!(super::adapter("usb 1-2: hci1: firmware loaded") && super::adapter("hci0 command 0x0c03 tx timeout"));
        assert!(!super::adapter("xhci_hcd 0000:00:14.0: xHCI Host Controller") && !super::adapter("ehci1 up"));
    }

    #[test]
    fn bluetooth_lines() {
        for l in [
            "playstation 0005:054C:0CE6.0003: hidraw2: BLUETOOTH HID v1.00 Gamepad",
            "hidp_session: timeout",
            "usbcore: registered new interface driver btusb",
            "Bluetooth: Core ver 2.22",
        ] {
            assert!(super::wanted(l), "{l}");
        }
        for l in [
            "logitech-hidpp-device 0003:046D:4082.0004: HID++ 4.5 device connected.",
            "pci 0005:01:00.0: [1af4:1041] type 00",
            "mem 0x80005:1234:",
        ] {
            assert!(!super::wanted(l), "{l}");
        }
    }
}
