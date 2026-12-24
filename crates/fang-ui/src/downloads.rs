//! The button for downloads in the toolbar, and icons that are not in assets/brand/icons.png.

use crate::draw::{ACCENT, DIM, ICON, Pen, WARNING, center, lit};
use crate::icons::{self, Icon};
use crate::{Hit, State};
use fang_css::Color;
use fang_layout::Rect;

/// A folder.
#[rustfmt::skip]
pub const FOLDER: Icon = &[
    &[(-86, -48), (-84, -58), (-78, -64), (-68, -67), (-42, -67), (-31, -66), (-21, -63), (-14, -56), (-7, -49), (3, -45), (14, -44), (68, -46), (78, -44), (84, -38), (86, -28), (85, 50), (83, 60), (77, 66), (67, 68), (-67, 67), (-77, 65), (-83, 59), (-85, 49)],
    &[(-65, -37), (-64, -42), (-61, -45), (-56, -46), (-42, -47), (-36, -46), (-31, -44), (-27, -40), (-19, -31), (-15, -27), (-10, -25), (-4, -24), (56, -25), (61, -24), (64, -21), (65, -16), (64, 38), (63, 43), (60, 46), (55, 47), (-55, 46), (-60, 45), (-63, 42), (-64, 37)],
];

/// Two bars.
#[rustfmt::skip]
pub const PAUSE: Icon = &[
    &[(-52, -52), (-50, -60), (-46, -65), (-38, -67), (-30, -67), (-22, -66), (-18, -62), (-16, -54), (-16, 53), (-18, 61), (-22, 65), (-30, 67), (-37, 66), (-45, 65), (-50, 60), (-51, 52)],
    &[(16, -53), (18, -61), (22, -65), (30, -67), (38, -66), (46, -65), (50, -60), (52, -52), (51, 53), (50, 61), (45, 65), (37, 67), (30, 66), (22, 65), (18, 60), (16, 52)],
];

/// A triangle.
#[rustfmt::skip]
pub const PLAY: Icon = &[
    &[(-48, -52), (-46, -63), (-40, -66), (-29, -62), (53, -11), (62, -3), (62, 5), (53, 12), (-30, 63), (-41, 67), (-47, 63), (-49, 52)],
];

/// What the button tells. It is only there if something was downloaded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DownloadsView {
    /// How much of everything is there, from 0 to 1. Nothing while no file arrives.
    pub progress: Option<f32>,
    /// A file waits for a decision or has failed.
    pub alert: bool,
    /// The bubble under the button is open.
    pub open: bool,
}

impl State<'_> {
    pub(crate) fn downloads_button(&self) -> Option<Rect> {
        self.downloads?;
        Some(self.button(self.width - 50.0))
    }
}

pub(crate) fn draw(state: &State, pen: &mut Pen) {
    let (Some(view), Some(area)) = (state.downloads, state.downloads_button()) else {
        return;
    };
    let glow = if view.open {
        1.0
    } else {
        state.glow(Hit::Downloads)
    };
    pen.rounded(area, 8.0, lit(glow));
    let (x, y) = center(area);
    let Some(part) = view.progress else {
        pen.icon(icons::DOWNLOAD, (x, y), 19.0, ICON);
        if view.alert {
            pen.dot((x + 8.0, y - 8.0), 3.5, WARNING);
        }
        return;
    };
    pen.icon(icons::DOWNLOAD, (x, y), 12.0, ICON);
    let track = Color { a: 90, ..DIM };
    pen.ring((x, y), 11.0, None, track);
    let part = part.clamp(0.0, 1.0) * std::f32::consts::TAU;
    let top = -std::f32::consts::FRAC_PI_2;
    pen.ring((x, y), 11.0, Some((top, part)), ACCENT);
}
