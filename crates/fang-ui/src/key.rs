//! The button of the password manager in the address bar, left of the shields. It is only there
//! while a password waits to be saved.

use crate::draw::{ICON, Pen, center, lit};
use crate::icons::Icon;
use crate::{Hit, State, rect, shields};
use fang_layout::Rect;

/// Room for the button in the address bar.
pub const WIDTH: f32 = 30.0;

/// A key.
#[rustfmt::skip]
pub const KEY: Icon = &[
    &[(5, 10), (2, 19), (-3, 27), (-9, 34), (-17, 40), (-26, 44), (-35, 46), (-45, 46), (-54, 44), (-63, 40), (-71, 34), (-77, 27), (-82, 19), (-85, 10), (-86, 0), (-85, -10), (-82, -19), (-77, -27), (-71, -34), (-63, -40), (-54, -44), (-45, -46), (-35, -46), (-26, -44), (-17, -40), (-9, -34), (-3, -27), (2, -19), (5, -10), (88, -10), (88, 30), (68, 30), (68, 10), (52, 10), (52, 26), (32, 26), (32, 10)],
    &[(-14, 0), (-15, 8), (-19, 15), (-25, 21), (-32, 25), (-40, 26), (-48, 25), (-55, 21), (-61, 15), (-65, 8), (-66, 0), (-65, -8), (-61, -15), (-55, -21), (-48, -25), (-40, -26), (-32, -25), (-25, -21), (-19, -15), (-15, -8)],
];

impl State<'_> {
    pub(crate) fn key_button(&self) -> Option<Rect> {
        self.key?;
        let area = self.address();
        let shields = match self.shields {
            Some(_) => shields::WIDTH - 2.0,
            None => 0.0,
        };
        let x = area.x + area.width - shields - WIDTH;
        Some(rect(x, area.y + 3.0, WIDTH - 2.0, area.height - 6.0))
    }
}

pub(crate) fn draw(state: &State, pen: &mut Pen) {
    let (Some(open), Some(area)) = (state.key, state.key_button()) else {
        return;
    };
    let glow = if open { 1.0 } else { state.glow(Hit::Key) };
    pen.rounded(area, 6.0, lit(glow));
    pen.icon(KEY, center(area), 18.0, ICON);
}
