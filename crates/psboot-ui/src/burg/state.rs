//! psboot's run-time data on a native tree's nodes: the states that `key@state` values follow, a `when` that
//! leaves a node out, and the part a bound progress widget shows. BURG trees never have any of it.
use super::tree::Node;

/// The pointer is over it.
pub const HOVER: u8 = 1;
/// The keyboard's focus is on it, away from the items (a theme's button reached by its anchors).
pub const FOCUS: u8 = 2;
/// Held down. psboot's boot menu has nothing held; the on-screen keyboard's Shift is (step 7).
pub const PRESSED: u8 = 4;
/// Not connected: a grey corner tool.
pub const OFF: u8 = 8;
/// Not to be trusted: an entry with the warning mark.
pub const WARN: u8 = 16;
/// Cannot be used. Nothing in psboot is so today.
pub const DISABLED: u8 = 32;

/// The states a value may name after `@`, first the one that wins. `selected` is BURG's SELECTED flag.
const ORDER: [(&str, u8); 7] = [
    ("disabled", DISABLED),
    ("off", OFF),
    ("pressed", PRESSED),
    ("focus", FOCUS),
    ("selected", 0),
    ("hover", HOVER),
    ("warn", WARN),
];

/// What psboot sets on a node of a native tree for one picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Run {
    /// [`HOVER`], [`FOCUS`] and the others.
    pub states: u8,
    /// Its `when` does not hold: it is no widget, takes no room and is not drawn.
    pub dropped: bool,
    /// What a progress widget bound to something else than the countdown shows, of 1.
    pub part: Option<f32>,
}

/// The states `node` is in, first the one that wins.
pub fn held(node: &Node) -> impl Iterator<Item = &'static str> + '_ {
    ORDER.iter().filter(|(_, bit)| if *bit == 0 { node.selected } else { node.run.states & bit != 0 }).map(|s| s.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_go_by_precedence() {
        let mut n = Node::named("text");
        n.selected = true;
        n.run.states = HOVER | OFF | WARN;
        assert_eq!(held(&n).collect::<Vec<_>>(), ["off", "selected", "hover", "warn"]);
        n.selected = false;
        n.run.states = FOCUS;
        assert_eq!(held(&n).collect::<Vec<_>>(), ["focus"]);
    }
}
