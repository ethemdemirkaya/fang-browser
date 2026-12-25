//! The colors of the frame. A private window has others, so that nobody mixes them up.

use crate::State;
use fang_css::Color;

pub struct Palette {
    pub strip: Color,
    pub toolbar: Color,
    pub line: Color,
    pub field: Color,
    /// Between two tabs.
    pub separator: Color,
    /// Around the address bar while typing.
    pub ring: Color,
}

const NORMAL: Palette = Palette {
    strip: Color::rgb(0x1f1f23),
    toolbar: Color::rgb(0x39393b),
    line: Color::rgb(0x303032),
    field: Color::rgb(0x1c1c1d),
    separator: Color::rgb(0x3c3c3f),
    ring: crate::draw::ACCENT,
};

const PRIVATE: Palette = Palette {
    strip: Color::rgb(0x20172f),
    toolbar: Color::rgb(0x3a2b57),
    line: Color::rgb(0x2f2348),
    field: Color::rgb(0x1a1328),
    separator: Color::rgb(0x46366a),
    ring: Color::rgb(0xa78bfa),
};

impl State<'_> {
    pub(crate) fn palette(&self) -> &'static Palette {
        match self.private {
            Some(_) => &PRIVATE,
            None => &NORMAL,
        }
    }
}
