//! The button of the shields at the right end of the address bar: a shield with the letter of
//! the logo, and how much was blocked on the page.

use crate::draw::{ACCENT, DIM, ICON, Pen, center, lit};
use crate::icons::{self, Icon};
use crate::{Hit, State, rect};
use fang_css::{Color, Family};
use fang_layout::Rect;
use fang_text::Font;
use std::borrow::Cow;

/// Room for the button in the address bar.
pub const WIDTH: f32 = 36.0;
const DOWN: Color = Color::rgb(0x55555a);
const BADGE: Color = Color::rgb(0x4d4d52);

/// The letter of the logo with its fang, drawn after assets/brand/icon.png.
#[rustfmt::skip]
const FANG: Icon = &[
    &[(-41, -44), (-37, -48), (-27, -49), (33, -48), (44, -44), (45, -36), (44, -27), (38, -24), (0, -24), (-2, -20), (0, -16), (19, -15), (32, -9), (35, 0), (33, 8), (29, 13), (25, 8), (18, 1), (8, 1), (0, 4), (-2, 11), (3, 19), (4, 27), (2, 34), (-14, 35), (-33, 35), (-41, 32), (-41, 24), (-36, 16), (-31, 0), (-32, -22), (-40, -33)],
];

/// The shields of the page in the current tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShieldsView {
    pub on: bool,
    /// Requests blocked on this page.
    pub count: u32,
}

impl ShieldsView {
    /// A page can make the number as large as it wants, but not the badge.
    fn label(self) -> Option<Cow<'static, str>> {
        match self.count {
            0 => None,
            _ if !self.on => None,
            count @ 1..100 => Some(count.to_string().into()),
            _ => Some("99+".into()),
        }
    }
}

impl State<'_> {
    pub(crate) fn shields_button(&self) -> Option<Rect> {
        self.shields?;
        let area = self.address();
        let x = area.x + area.width - WIDTH + 1.0;
        Some(rect(x, area.y + 3.0, WIDTH - 4.0, area.height - 6.0))
    }
}

pub fn draw(state: &State, pen: &mut Pen) {
    let (Some(view), Some(area)) = (state.shields, state.shields_button()) else {
        return;
    };
    let glow = if state.shields_open {
        1.0
    } else {
        state.glow(Hit::Shields)
    };
    pen.rounded(area, 6.0, lit(glow));
    let (x, y) = center(area);
    let label = view.label();
    // The shield makes room for the number.
    let place = if label.is_some() {
        (x - 4.0, y + 1.0)
    } else {
        (x, y)
    };
    shield(pen, place, 20.0, view.on);
    if let Some(label) = label {
        let font = Font {
            weight: 700,
            ..Font::new(Family::System, 9.0)
        };
        let width = pen.fonts.width(font, &label);
        let right = area.x + area.width - 1.0;
        let badge = rect(right - width - 6.0, area.y + 1.0, width + 6.0, 12.0);
        pen.rounded(badge, 6.0, BADGE);
        pen.text(badge.x + 3.0, badge.y + 9.3, &label, font, ICON);
    }
}

/// The shield itself, red while it protects.
pub fn shield(pen: &mut Pen, place: (f32, f32), size: f32, on: bool) {
    let (back, letter) = if on { (ACCENT, ICON) } else { (DOWN, DIM) };
    // Without its inner outline the icon is filled.
    pen.icon(&icons::SHIELD[1..2], place, size, back);
    pen.icon(FANG, place, size, letter);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_a_badge_that_fits() {
        let label = |on, count| ShieldsView { on, count }.label();
        assert_eq!(label(true, 0), None);
        assert_eq!(label(true, 7).as_deref(), Some("7"));
        assert_eq!(label(true, 99).as_deref(), Some("99"));
        assert_eq!(label(true, u32::MAX).as_deref(), Some("99+"));
        assert_eq!(label(false, 7), None);
    }
}
