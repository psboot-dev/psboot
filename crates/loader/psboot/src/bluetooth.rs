//! A Bluetooth game pad in the menu, with the pairings handed over ([`crate::connection`]); psboot makes none.
use crate::connection::{HANDOFF, texts};
use crate::{Picked, Place, Plugin, has_modules, load_modules, ui};
use psboot_bt as bt;
use psboot_json::Json;
use std::sync::Mutex;

pub struct Bluetooth {
    kmsg: Mutex<Option<bt::Kmsg>>,
}

pub static BT: Bluetooth = Bluetooth { kmsg: Mutex::new(None) };

/// The pairings in a connection.json: `{"devices": [{"peer": .., "name": .., "type": .., "key": ..}]}`.
fn keys(text: &str) -> Vec<bt::Key> {
    let Some(j) = Json::parse(text) else { return vec![] };
    let key = |d: &Json| {
        let kind = match d.num("type") {
            None => 4,
            Some(n) => u8::try_from(n as i64).ok().filter(|_| n.fract() == 0.0)?,
        };
        bt::Key::parse(d.str("peer")?, d.str("key")?, kind, d.str("name").unwrap_or_default())
    };
    j.list("devices").iter().filter_map(key).collect()
}

/// How a paired pad connects.
const WAITS: &str = "Turn it on, and it connects by itself";

/// The menu's rows: `peers`, then Details.
fn rows(peers: &[(String, bool)]) -> Vec<ui::Item> {
    let look = |icon, name: &str| ui::Look::system(icon, name, ui::accent::DEVICE);
    let row = |(name, on): &(String, bool)| ui::Item {
        title: name.clone(),
        root: if *on { "" } else { WAITS }.into(),
        value: if *on { "Connected" } else { "Not connected" }.into(),
        look: look("pad", name),
        on: *on,
        ..Default::default()
    };
    let more = ui::Item {
        title: "Details".into(),
        root: "What Bluetooth is doing, and where pairings come from".into(),
        look: look("file", "Details"),
        ..Default::default()
    };
    peers.iter().map(row).chain([more]).collect()
}

impl Bluetooth {
    /// Started once, when there are drivers.
    fn up(&self) {
        let mut kmsg = self.kmsg.lock().unwrap();
        if kmsg.is_none() && has_modules("bt") {
            *kmsg = Some(bt::Kmsg::open());
            bt::start(|| load_modules("bt"));
        }
    }

    fn details(&self) -> String {
        let from = format!("Pairings come from connection.json in psboot's directory, or {HANDOFF} in memory.");
        [vec![from, String::new()], self.notes()].concat().join("\n")
    }

    /// What it is doing, on its screens.
    fn notes(&self) -> Vec<String> {
        let mut k = self.kmsg.lock().unwrap();
        let Some(k) = k.as_mut() else { return vec![] };
        k.read();
        let (status, failed) = (bt::status(), bt::failed());
        (!status.is_empty())
            .then(|| format!("Bluetooth: {status}"))
            .into_iter()
            .chain(k.lines.iter().filter(|_| failed).cloned())
            .chain(bt::trace())
            .collect()
    }
}

impl Plugin for Bluetooth {
    fn name(&self) -> &'static str {
        "bt"
    }

    /// With pairings in memory: a pad may be switched on already.
    fn menu(&self) {
        bt::pair(keys(&texts()[0]));
        if bt::paired() > 0 {
            self.up();
        }
    }

    fn start(&self) {
        texts().iter().for_each(|t| bt::pair(keys(t)));
        self.up();
    }

    fn items(&self, place: Place) -> Vec<ui::Item> {
        if place != Place::Corner || self.kmsg.lock().unwrap().is_none() {
            return vec![];
        }
        let (root, off) = if bt::pads() > 0 {
            ("Connected", false)
        } else if bt::paired() == 0 {
            ("No pad paired", true)
        } else if bt::failed() {
            ("Not connected", true)
        } else {
            ("Waiting for a pad", true)
        };
        let look = ui::Look::system("bluetooth", "Bluetooth", ui::accent::DEVICE);
        let (title, root) = ("Bluetooth".into(), root.into());
        vec![ui::Item { title, root, look, tool: true, off, ..Default::default() }]
    }

    /// The paired devices, until Esc; what it is doing, and where pairings come from, under Details.
    fn picked(&self, _place: Place, _n: usize) -> Picked {
        let mut at = 0;
        loop {
            let peers = bt::peers();
            let shown = rows(&peers);
            let notes = || match (peers.is_empty(), bt::failed()) {
                (_, true) => vec!["Bluetooth is not working: Details says why".to_string()],
                (true, false) => vec!["No game pad is paired".to_string()],
                (false, false) => vec![],
            };
            let news = || bt::peers() != peers;
            let menu = ui::Menu {
                title: "Bluetooth",
                entries: &shown,
                default: at,
                notes: &notes,
                back: true,
                news: &news,
                ..Default::default()
            };
            at = match ui::choose(menu) {
                ui::Choice::News(i, ..) => i,
                ui::Choice::Boot(i) => {
                    match peers.get(i) {
                        Some((name, true)) => ui::tell("Bluetooth", name, "It is connected"),
                        Some((name, false)) => ui::tell("Bluetooth", name, WAITS),
                        None => ui::show("Bluetooth", "Details", &self.details()),
                    }
                    i
                }
                _ => return Picked::Nothing,
            };
        }
    }

    fn stop(&self) {
        bt::stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_say_what_is_connected() {
        let r = rows(&[("Wireless Controller".into(), true), ("Xbox".into(), false)]);
        let said: Vec<_> = r.iter().map(|i| (i.title.as_str(), i.value.as_str(), i.on)).collect();
        assert_eq!(
            said,
            [("Wireless Controller", "Connected", true), ("Xbox", "Not connected", false), ("Details", "", false)]
        );
    }

    #[test]
    fn devices() {
        let loader = r#"{"version":2,"adapter":null,"devices":[{"peer":"A0:5A:5E:01:02:03","name":"Wireless Controller","class":9480,"type":4,"key":"00112233445566778899AABBCCDDEEFF"},{"peer": "bad","key":"00"},{"peer":"A0:5A:5E:01:02:04","type":9,"key":"00112233445566778899AABBCCDDEEFF"},{"peer":"A0:5A:5E:01:02:05","type":4.5,"key":"00112233445566778899AABBCCDDEEFF"}],"skipped":0,
            "networks":[{"ssid":"Home","psk":"a\"b"},{"ssid":"Cafe"}]}"#;
        let k = keys(loader);
        assert_eq!((k.len(), k[0].peer[5], k[0].val[15], k[0].kind), (1, 0xa0, 0xff, 4));
        assert_eq!(k[0].name, "Wireless Controller");
    }
}
