//! The screen through the firmware's Graphics Output Protocol.
use super::{handles, protocol, table};
use crate::gfx::{Area, Canvas};
use crate::turn::Turn;
use uefi_raw::Boolean;
use uefi_raw::protocol::console::{GraphicsOutputBltOperation, GraphicsOutputProtocol};

pub(crate) struct Pixels {
    gop: *mut GraphicsOutputProtocol,
    w: usize,
    h: usize,
    /// Where a turned picture is turned, the screen's size.
    turned: Vec<u8>,
}

/// The console's screen, which goes to every one there is, else the first.
fn gop() -> Option<(*mut GraphicsOutputProtocol, usize, usize)> {
    let console = [table().stdout_handle].into_iter().filter(|h| !h.is_null());
    console.chain(handles(&GraphicsOutputProtocol::GUID)).find_map(|h| {
        let gop = protocol::<GraphicsOutputProtocol>(h, &GraphicsOutputProtocol::GUID)?;
        // A GPU without a display may have no mode, whatever the current one says.
        let mode = unsafe { (*gop).mode.as_ref() }.filter(|m| m.max_mode != 0)?;
        let info = unsafe { mode.info.as_ref()? };
        let (w, h) = (info.horizontal_resolution as usize, info.vertical_resolution as usize);
        (w != 0 && h != 0).then_some((gop, w, h))
    })
}

pub(crate) fn connected() -> bool {
    gop().is_some()
}

impl Pixels {
    pub(crate) fn open() -> Option<Pixels> {
        let (gop, w, h) = gop()?;
        // The text console's cursor would blink in the picture.
        let out = table().stdout;
        if !out.is_null() {
            let _ = unsafe { ((*out).enable_cursor)(out, Boolean::FALSE) };
        }
        Some(Pixels { gop, w, h, turned: vec![] })
    }

    pub(crate) fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }

    /// The firmware does not say how a panel is mounted.
    pub(crate) fn panel(&self) -> Turn {
        Turn::default()
    }

    /// The parts `areas` of `c` to the screen.
    pub(crate) fn show(&mut self, c: &Canvas, turn: Turn, areas: &[Area]) {
        for &a in areas.iter().filter(|a| a.w != 0 && a.h != 0) {
            if turn == Turn::default() {
                self.blt(c.px.as_ptr().cast(), a);
            } else {
                self.turned.resize(self.w * self.h * 4, 0);
                let to = c.show(turn, a, &mut self.turned, self.w * 4);
                self.blt(self.turned.as_ptr(), to);
            }
        }
    }

    /// `a` of `px`, a picture the screen's size in XRGB8888, as GOP takes it whatever the screen's own format is.
    fn blt(&self, px: *const u8, a: Area) {
        let op = GraphicsOutputBltOperation::BLT_BUFFER_TO_VIDEO;
        let px = px.cast_mut().cast();
        let _ = unsafe { ((*self.gop).blt)(self.gop, px, op, a.x, a.y, a.x, a.y, a.w, a.h, self.w * 4) };
    }
}
