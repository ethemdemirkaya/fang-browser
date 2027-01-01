//! Drawing instructions. Places are in CSS pixels from the upper left corner.

use fang_css::Color;
use fang_layout::{Matrix, Rect, Rounded};
use std::fmt::Write;

/// Hostile pages have boxes at any place. Programs only need to know places on the sheet.
const FAR: f32 = 1e6;
/// How far the controls of a curve are from its ends, for a quarter of a circle.
const ROUND: f32 = 0.552_284_8;

/// What the instructions so far have set.
#[derive(Clone, Copy)]
struct State {
    color: Color,
    /// Everything is drawn with this opacity, before that of its colour.
    opacity: f32,
    alpha: u8,
    mode: u8,
}

pub struct Pen {
    out: String,
    state: State,
    outer: Vec<State>,
    /// All opacities that were used.
    pub alphas: Vec<u8>,
}

impl Pen {
    /// For a sheet with this height.
    pub fn new(height: f32) -> Self {
        let mut pen = Self::plain();
        // One pixel is 3/4 of a point, and places in PDF files begin at the bottom.
        pen.numbers(&[0.75, 0.0, 0.0, -0.75, 0.0, height * 0.75]);
        pen.out.push_str("cm\n");
        pen
    }

    /// Without a sheet, for the outline of a letter.
    pub fn plain() -> Self {
        Self {
            out: String::new(),
            state: State {
                color: Color::BLACK,
                opacity: 1.0,
                alpha: 255,
                mode: 0,
            },
            outer: Vec::new(),
            alphas: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.out.len()
    }

    pub fn finish(self) -> Vec<u8> {
        self.out.into_bytes()
    }

    pub fn number(&mut self, value: f32) {
        let value = if value.is_finite() {
            value.clamp(-FAR, FAR)
        } else {
            0.0
        };
        let start = self.out.len();
        let _ = write!(self.out, "{value:.4}");
        let kept = self.out[start..].trim_end_matches('0').trim_end_matches('.');
        let kept = kept.len();
        self.out.truncate(start + kept);
        if &self.out[start..] == "-0" {
            self.out.truncate(start);
            self.out.push('0');
        }
        self.out.push(' ');
    }

    pub fn numbers(&mut self, values: &[f32]) {
        values.iter().for_each(|value| self.number(*value));
    }

    pub fn raw(&mut self, text: &str) {
        self.out.push_str(text);
    }

    /// Everything until [`Pen::close`] is drawn in the same place or with the same opacity.
    pub fn open(&mut self) {
        self.outer.push(self.state);
        self.raw("q\n");
    }

    pub fn close(&mut self) {
        if let Some(state) = self.outer.pop() {
            self.state = state;
            self.raw("Q\n");
        }
    }

    pub fn fade(&mut self, opacity: f32) {
        self.state.opacity *= opacity.clamp(0.0, 1.0);
    }

    pub fn change(&mut self, matrix: Matrix) {
        self.numbers(&matrix.0);
        self.raw("cm\n");
    }

    /// Only what is inside of the path can be seen until the next [`Pen::close`].
    pub fn clip(&mut self) {
        self.raw("W n\n");
    }

    /// The opacity that a picture gets, or a colour with this one.
    pub fn alpha(&mut self, alpha: u8) {
        let alpha = (f32::from(alpha) * self.state.opacity).round() as u8;
        if self.state.alpha != alpha {
            self.state.alpha = alpha;
            if !self.alphas.contains(&alpha) {
                self.alphas.push(alpha);
            }
            let _ = writeln!(self.out, "/G{alpha} gs");
        }
    }

    pub fn color(&mut self, color: Color) {
        self.alpha(color.a);
        let color = Color { a: 255, ..color };
        if self.state.color != color {
            self.state.color = color;
            let parts = [color.r, color.g, color.b].map(|part| f32::from(part) / 255.0);
            self.numbers(&parts);
            self.raw("rg ");
            // For letters that are made bolder.
            self.numbers(&parts);
            self.raw("RG\n");
        }
    }

    /// 0 fills letters, 2 makes them bolder, and 3 shows nothing.
    pub fn mode(&mut self, mode: u8) {
        if self.state.mode != mode {
            self.state.mode = mode;
            let _ = writeln!(self.out, "{mode} Tr");
        }
    }

    pub fn rect(&mut self, rect: Rect) {
        self.numbers(&[rect.x, rect.y, rect.width, rect.height]);
        self.raw("re ");
    }

    pub fn polygon(&mut self, points: &[(f32, f32)]) {
        for (at, (x, y)) in points.iter().enumerate() {
            self.numbers(&[*x, *y]);
            self.raw(if at == 0 { "m " } else { "l " });
        }
        self.raw("h ");
    }

    pub fn rounded(&mut self, area: &Rounded) {
        let Rect {
            x,
            y,
            width,
            height,
        } = area.rect;
        if area.radii.iter().all(|(x, y)| *x <= 0.0 || *y <= 0.0) {
            return self.rect(area.rect);
        }
        let [(ax, ay), (bx, by), (cx, cy), (dx, dy)] =
            area.radii.map(|(x, y)| (x.max(0.0), y.max(0.0)));
        let (right, bottom) = (x + width, y + height);
        let rest = 1.0 - ROUND;
        self.numbers(&[x + ax, y]);
        self.raw("m ");
        let corners = [
            (
                (right - bx, y),
                [right - bx * rest, y, right, y + by * rest, right, y + by],
            ),
            (
                (right, bottom - cy),
                [
                    right,
                    bottom - cy * rest,
                    right - cx * rest,
                    bottom,
                    right - cx,
                    bottom,
                ],
            ),
            (
                (x + dx, bottom),
                [x + dx * rest, bottom, x, bottom - dy * rest, x, bottom - dy],
            ),
            ((x, y + ay), [x, y + ay * rest, x + ax * rest, y, x + ax, y]),
        ];
        for ((x, y), curve) in corners {
            self.numbers(&[x, y]);
            self.raw("l ");
            self.numbers(&curve);
            self.raw("c ");
        }
        self.raw("h ");
    }
}
