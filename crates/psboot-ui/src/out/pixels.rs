//! A picture's way to the screen: fb0 or KMS.
use crate::turn::Turn;
use crate::{fb, gfx, kms};
use std::fs::File;
use std::io;

/// A picture's way to the screen.
pub(crate) enum Pixels {
    Fb(fb::Fb),
    /// The KMS buffer goes first: the console's own is on the screen again before it draws.
    Kms {
        kms: kms::Kms,
        _on: fb::Graphics,
    },
}

impl Pixels {
    pub(super) fn open(how: &str, tty: &File) -> io::Result<Pixels> {
        match how {
            "fb" => fb::Fb::open(tty).map(Pixels::Fb),
            _ => {
                let k = kms::Kms::open()?;
                Ok(Pixels::Kms { kms: k, _on: fb::Graphics::on(tty)? })
            }
        }
    }

    pub(super) fn size(&self) -> (usize, usize) {
        match self {
            Pixels::Fb(f) => (f.w, f.h),
            Pixels::Kms { kms: k, .. } => (k.w, k.h),
        }
    }

    /// How the kernel says a picture is turned for the panel.
    pub(super) fn panel(&self) -> Turn {
        match self {
            Pixels::Fb(_) => kms::panel(),
            Pixels::Kms { kms: k, .. } => k.turn,
        }
    }

    /// The parts `areas` of `c` to the screen.
    pub(super) fn show(&mut self, c: &gfx::Canvas, turn: Turn, areas: &[gfx::Area]) {
        match self {
            Pixels::Fb(f) => areas.iter().for_each(|&a| f.show(c, turn, a)),
            Pixels::Kms { kms: k, .. } => k.show(c, turn, areas),
        }
    }
}
