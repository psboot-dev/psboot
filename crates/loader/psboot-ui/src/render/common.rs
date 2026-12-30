//! What psboot's own parts (widgets.rs) and the theme's sheet (styled.rs) both draw with: the words a field shows, text
//! in rows, and the part of a long line around the caret.
use crate::gfx::Fonts;

/// What a field says while Caps Lock is on.
pub(crate) const CAPS: &str = "Caps Lock";

/// `text` in rows no wider than `max`, broken anywhere, as the console's and a page's are.
pub(crate) fn wrap(f: &mut Fonts, bold: bool, size: f32, text: &str, max: f32) -> Vec<String> {
    let mut rows = vec![];
    for l in text.lines() {
        let (mut row, mut w) = (String::new(), 0.0);
        for ch in l.replace('\t', "    ").chars().filter(|c| !c.is_control()) {
            let a = f.width(bold, size, ch.encode_utf8(&mut [0; 4]));
            if w + a > max && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                w = 0.0;
            }
            row.push(ch);
            w += a;
        }
        rows.push(row);
    }
    rows
}

/// As much of `s` as fits in `max`, by `width`, around char `at`, with … where it is cut; and `at` in it.
pub(crate) fn window(s: &str, at: usize, max: f32, width: &mut dyn FnMut(&str) -> f32) -> (String, usize) {
    if width(s) <= max {
        return (s.to_string(), at);
    }
    let cs: Vec<char> = s.chars().collect();
    let at = at.min(cs.len());
    let room = max - 2.0 * width("…");
    let mut adv = |i: usize| width(cs[i].encode_utf8(&mut [0; 4]));
    let (mut a, mut b, mut w) = (at, at, 0.0);
    // Most of the room before the caret, the rest after; then whatever is left before it.
    for (share, right) in [(0.7, false), (1.0, true), (1.0, false)] {
        loop {
            let i = if right { b } else { a.wrapping_sub(1) };
            if i >= cs.len() || w + adv(i) > room * share {
                break;
            }
            w += adv(i);
            if right { b += 1 } else { a -= 1 }
        }
    }
    let cut = |c: bool| if c { "…" } else { "" };
    let shown = format!("{}{}{}", cut(a > 0), cs[a..b].iter().collect::<String>(), cut(b < cs.len()));
    (shown, at - a + usize::from(a > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret() {
        let mut f = Fonts::new();
        let s = "root=UUID=1234 rw quiet splash ostree=/ostree/boot.1/default/0 amdgpu.dc=1 console=tty0";
        let window = |f: &mut Fonts, s, at, max| window(s, at, max, &mut |s| f.width(true, 30.0, s));
        assert_eq!(window(&mut f, "short", 2, 900.0), ("short".into(), 2));
        for at in [0, 40, 60, s.len()] {
            let (shown, i) = window(&mut f, s, at, 400.0);
            assert!(f.width(true, 30.0, &shown) <= 400.0, "{shown}");
            let (cut, edge) = (shown.starts_with('…'), usize::from(shown.starts_with('…')));
            assert_eq!(shown.chars().skip(edge).take(i - edge).collect::<String>(), s[at - (i - edge)..at]);
            assert_eq!(cut, at > 0);
        }
    }
}
