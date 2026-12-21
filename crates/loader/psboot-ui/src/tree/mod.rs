//! The theme trees that draw psboot's graphical screens: psboot's built-in and native themes, and BURG themes read
//! natively in the format of BURG's lib/uitree.c and menu/ext/*.c from a copied `themes/` tree. A tree is laid out
//! in theme pixels (a 1080-line screen's pixels; the caller scales).
//!
//! - `node`: the tree, read from files confined below the themes root, with caps.
//! - `native`: psboot's own dialect: the built-in files and the variables.
//! - `value`: property lookup through `class`, and the value kinds.
//! - `state`: the states, `when` and bound progress psboot sets on a native tree.
//! - `layout`: sizes and rectangles for every node.
//! - `metrics`: the sizes layout and drawing share: scale, text setting and wrapping, pad buttons, psboot's own
//!   screens' places.
//! - `menu`, `places`: the boot menu built from the templates, and psboot's own parts in a native tree.
//! - `screen`, `text`: the boot menu in graphics, and on a terminal.
//! - `dialog`, `prompt`, `ask`: psboot's dialogs, typed lines and questions in a theme.
//! - `draw`, `paint`: drawing a laid-out tree, a native tree's fills.
//! - `shape`: what the pixel and the cell painter work out alike: the walk, a panel, a ring's ticks.
//! - `source`, `sprites`: what a native picture source names; the pictures made for it and for paint, kept.
//! - `keys`: theme commands and key names mapped to psboot's actions.
//! - `cells`, `pf2`, `tga`: character cells, PF2 fonts and TGA pictures.

pub mod ask;
pub mod cells;
pub mod dialog;
pub mod draw;
pub mod keys;
pub mod layout;
pub mod menu;
pub mod metrics;
pub mod native;
pub mod node;
pub mod paint;
pub mod pf2;
pub mod places;
pub mod prompt;
pub mod screen;
pub mod shape;
#[cfg(test)]
mod shots;
pub mod source;
pub mod sprites;
pub mod state;
pub mod text;
pub mod tga;
pub mod value;

use std::fs;
use std::path::{Path, PathBuf};

/// The files BURG's gui.cfg loads for theme `name`, in order: `conf.d/*` by name, `<name>/theme`,
/// `custom/theme_<name>`. Relative to the themes root; missing ones are skipped by `node::load`.
pub fn theme_files(themes_root: &Path, name: &str) -> Vec<PathBuf> {
    if !crate::theme::name_ok(name) {
        return vec![];
    }
    let mut conf: Vec<PathBuf> = fs::read_dir(themes_root.join("conf.d"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| Path::new("conf.d").join(e.file_name()))
        .collect();
    conf.sort();
    conf.push(Path::new(name).join("theme"));
    conf.push(Path::new("custom").join(format!("theme_{name}")));
    conf
}

#[cfg(test)]
mod tests {
    use super::*;
    use node::tests::{put, scratch};

    #[test]
    fn theme_files_come_in_gui_cfg_order() {
        let r = scratch("files");
        put(&r, "conf.d/20_b", "");
        put(&r, "conf.d/10_a", "");
        fs::create_dir_all(r.join("conf.d/sub")).unwrap();
        let f = theme_files(&r, "t");
        let want: Vec<PathBuf> =
            ["conf.d/10_a", "conf.d/20_b", "t/theme", "custom/theme_t"].iter().map(PathBuf::from).collect();
        assert_eq!(f, want);
        assert!(theme_files(&r, "../x").is_empty());
        assert!(theme_files(&r, "..").is_empty());
        assert!(theme_files(&r, "two words").is_empty());
    }
}

#[cfg(test)]
mod whole;
