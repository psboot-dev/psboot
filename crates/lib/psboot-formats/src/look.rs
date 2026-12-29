//! How an entry looks in the menu.
use crate::uki::osrel;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use alloc::{format, vec};

#[derive(Clone, Default, PartialEq)]
pub struct Look {
    /// os-release NAME.
    pub name: String,
    /// 0xRRGGBB, from ANSI_COLOR.
    pub color: Option<u32>,
    /// A PNG, SVG or ICNS file's bytes.
    pub icon: Option<Arc<[u8]>>,
    /// The icon is the file system's own (.VolumeIcon), before a theme's.
    pub own: bool,
    /// Names a theme's icons go by: os-release ID with VARIANT_ID, ID, ID_LIKE; or "network", "locked".
    pub ids: Vec<String>,
}

impl Look {
    /// What the os-release `rel` says, with no picture of its own.
    pub fn of(rel: &str) -> Look {
        let key = |k| osrel(rel, k).unwrap_or_default();
        let id = key("ID");
        let ids = [(!key("VARIANT_ID").is_empty()).then(|| format!("{id}-{}", key("VARIANT_ID")))]
            .into_iter()
            .flatten()
            .chain(
                [id].into_iter().chain(key("ID_LIKE").split_whitespace()).filter(|s| !s.is_empty()).map(String::from),
            )
            .collect();
        Look { name: key("NAME").into(), color: osrel(rel, "ANSI_COLOR").and_then(ansi), ids, ..Default::default() }
    }

    /// A theme's icon, else a letter on `color`.
    pub fn system(id: &str, name: &str, color: u32) -> Look {
        Look { name: name.into(), color: Some(color), ids: vec![id.into()], ..Default::default() }
    }
}

/// "0;38;2;R;G;B" or a plain ANSI colour such as "1;34".
fn ansi(s: &str) -> Option<u32> {
    let n: Vec<u32> = s.split(';').filter_map(|x| x.trim().parse().ok()).collect();
    if let Some(i) = n.windows(2).position(|w| w == [38, 2]) {
        let [r, g, b] = n.get(i + 2..i + 5)?.try_into().ok()?;
        return Some((r.min(255) << 16) | (g.min(255) << 8) | b.min(255));
    }
    const BASIC: [u32; 8] = [0x555555, 0xd03a3a, 0x3fae49, 0xc9a227, 0x3a6fd0, 0xa347c2, 0x2fa8b5, 0xb0b0b0];
    n.iter().rev().find(|&&c| (30..38).contains(&c) || (90..98).contains(&c)).map(|c| BASIC[(c % 10) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(ansi("0;38;2;138;43;226"), Some(0x8a2be2));
        assert_eq!(ansi("1;34"), Some(0x3a6fd0));
        assert_eq!(ansi("0"), None);
    }
}
