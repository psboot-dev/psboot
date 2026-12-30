//! psboot's own icons: the pictures built in, and what is under each.

/// A disc's colours, top to bottom.
type Gradient = (&'static str, &'static str);

const BLUE: Gradient = ("#5ab0f0", "#2463b5");
const GREY: Gradient = ("#8b929c", "#4b5058");

/// What is under an icon's picture.
enum Under {
    /// A soft disc like a Mac's, the picture white on it.
    Disc(Gradient),
    /// Nothing: a mark alone, in the colour asked for (the theme's text).
    Ink,
    /// Nothing, its colours its own.
    Own,
}

/// psboot's own icons: their ids, what is under the picture, and the picture.
const BUILTIN: &[(&[&str], Under, &str)] = &[
    (&["network"], Under::Disc(("#4aa3df", "#1f5f9e")), include_str!("../../icons/network.svg")),
    (&["wifi"], Under::Disc(BLUE), include_str!("../../icons/wifi.svg")),
    (&["bluetooth"], Under::Disc(BLUE), include_str!("../../icons/bluetooth.svg")),
    (&["wired"], Under::Disc(BLUE), include_str!("../../icons/wired.svg")),
    (&["folder"], Under::Disc(BLUE), include_str!("../../icons/folder.svg")),
    (&["kernel"], Under::Disc(BLUE), include_str!("../../icons/kernel.svg")),
    (&["power"], Under::Disc(GREY), include_str!("../../icons/power.svg")),
    (&["refresh", "restart"], Under::Disc(GREY), include_str!("../../icons/refresh.svg")),
    (&["locked"], Under::Disc(GREY), include_str!("../../icons/locked.svg")),
    (&["advanced"], Under::Disc(GREY), include_str!("../../icons/advanced.svg")),
    (&["terminal", "efi-shell"], Under::Disc(GREY), include_str!("../../icons/terminal.svg")),
    (&["file"], Under::Disc(GREY), include_str!("../../icons/file.svg")),
    (&["disk"], Under::Disc(GREY), include_str!("../../icons/disk.svg")),
    (&["back"], Under::Disc(GREY), include_str!("../../icons/back.svg")),
    (&["check"], Under::Disc(GREY), include_str!("../../icons/check.svg")),
    (&["signal-1"], Under::Disc(GREY), include_str!("../../icons/signal-1.svg")),
    (&["signal-2"], Under::Disc(GREY), include_str!("../../icons/signal-2.svg")),
    (&["signal-3"], Under::Disc(GREY), include_str!("../../icons/signal-3.svg")),
    (&["theme"], Under::Disc(GREY), include_str!("../../icons/theme.svg")),
    (&["clock"], Under::Disc(GREY), include_str!("../../icons/clock.svg")),
    (&["keyboard"], Under::Disc(GREY), include_str!("../../icons/keyboard.svg")),
    (&["rotate"], Under::Disc(GREY), include_str!("../../icons/rotate.svg")),
    (&["remove"], Under::Disc(GREY), include_str!("../../icons/remove.svg")),
    (&["disc"], Under::Disc(GREY), include_str!("../../icons/disc.svg")),
    (&["play"], Under::Disc(GREY), include_str!("../../icons/play.svg")),
    (&["install"], Under::Disc(GREY), include_str!("../../icons/install.svg")),
    (&["edit"], Under::Disc(GREY), include_str!("../../icons/edit.svg")),
    (&["user"], Under::Disc(GREY), include_str!("../../icons/user.svg")),
    (&["pad"], Under::Disc(GREY), include_str!("../../icons/pad.svg")),
    (&["macos"], Under::Ink, include_str!("../../icons/macos.svg")),
    (&["windows"], Under::Ink, include_str!("../../icons/windows.svg")),
    (&["warning"], Under::Own, include_str!("../../icons/warning.svg")),
];

/// The box of an icon's mark alone, without the disc's room.
const MARK_BOX: &str = r#"viewBox="22 22 84 84""#;

/// Icon `id` as its mark alone in `ink`; one with its own colours as it is.
pub(super) fn mark(id: &str, ink: u32) -> Option<Vec<u8>> {
    let (_, under, svg) = BUILTIN.iter().find(|b| b.0.contains(&id))?;
    if let Under::Own = under {
        return Some(svg.as_bytes().to_vec());
    }
    let svg = svg.replace("#fff", &format!("#{ink:06x}"));
    Some(svg.replacen(r#"viewBox="0 0 128 128""#, MARK_BOX, 1).into_bytes())
}

pub(super) fn builtin(id: &str, ink: u32) -> Option<Vec<u8>> {
    let (_, under, svg) = BUILTIN.iter().find(|b| b.0.contains(&id))?;
    let (top, bottom) = match under {
        Under::Disc(g) => g,
        Under::Ink => return Some(svg.replace(r##"fill="#fff""##, &format!(r##"fill="#{ink:06x}""##)).into_bytes()),
        Under::Own => return Some(svg.as_bytes().to_vec()),
    };
    // The disc goes under the picture: first after the <svg> tag.
    let at = svg.find('>')? + 1;
    let disc = format!(
        concat!(
            r#"<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1">"#,
            r#"<stop offset="0" stop-color="{}"/><stop offset="1" stop-color="{}"/></linearGradient></defs>"#,
            r#"<circle cx="64" cy="64" r="58" fill="url(#g)"/>"#,
        ),
        top, bottom
    );
    Some(format!("{}{disc}{}", &svg[..at], &svg[at..]).into_bytes())
}
