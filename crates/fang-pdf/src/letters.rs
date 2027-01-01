//! The letters of all sheets, from which the fonts of the file are made at the end.

use crate::pack;
use crate::pen::Pen;
use fang_sandbox::paper::{Font, Glyphs};
use fang_text::{Curve, Typeface};
use std::collections::HashMap;

/// Fonts with fixed outlines keep them, and have numbers with two bytes. Glyph 0 stays free.
const MANY: usize = 60_000;
const FEW: usize = 256;
/// A longer text for a single glyph is left out.
const MAX_TEXT: usize = 256;
/// Marks glyphs without an outline. Numbers of glyphs are never so large. Letters that are
/// drawn by instructions cannot be hidden in another way.
const EMPTY: u32 = 1 << 31;

struct Face {
    face: Typeface,
    /// Whether a part of the font file can be used.
    is_file: bool,
    codes: HashMap<(u32, Box<str>), u32>,
    /// Glyph and text by number.
    letters: Vec<(u32, Box<str>)>,
    /// One font can only have so many letters, so there can be several.
    ids: Vec<u32>,
}

#[derive(Default)]
pub struct Letters {
    faces: Vec<Face>,
    known: HashMap<Typeface, usize>,
    fonts: u32,
}

/// Where a letter is in the file.
#[derive(Clone, Copy, PartialEq)]
pub struct Code {
    pub font: u32,
    pub code: u32,
    /// The code has two bytes, not one.
    pub wide: bool,
}

impl Letters {
    pub fn code(&mut self, face: &Typeface, glyph: u32, text: &str, hidden: bool) -> Code {
        let place = match self.known.get(face) {
            Some(place) => *place,
            None => {
                self.faces.push(Face {
                    face: face.clone(),
                    is_file: face.subset(&[]).is_some(),
                    codes: HashMap::new(),
                    letters: Vec::new(),
                    ids: Vec::new(),
                });
                self.known.insert(face.clone(), self.faces.len() - 1);
                self.faces.len() - 1
            }
        };
        let own = &mut self.faces[place];
        let glyph = match hidden && !own.is_file {
            true => glyph | EMPTY,
            false => glyph,
        };
        let text = if text.len() > MAX_TEXT { "" } else { text };
        let count = if own.is_file { MANY } else { FEW };
        let letters = &mut own.letters;
        let number = *own.codes.entry((glyph, text.into())).or_insert_with(|| {
            letters.push((glyph, text.into()));
            letters.len() as u32 - 1
        }) as usize;
        if number / count >= own.ids.len() {
            self.fonts += 1;
            own.ids.push(self.fonts);
        }
        Code {
            font: own.ids[number / count],
            code: (number % count) as u32 + u32::from(own.is_file),
            wide: own.is_file,
        }
    }

    /// Takes out one font after the other.
    pub fn font(&mut self) -> Option<Font> {
        loop {
            let own = self.faces.last_mut()?;
            let Some(id) = own.ids.pop() else {
                self.faces.pop();
                continue;
            };
            let count = if own.is_file { MANY } else { FEW };
            let letters = own.letters.split_off(own.ids.len() * count);
            let glyphs: Vec<u32> = letters.iter().map(|letter| letter.0).collect();
            let face = &own.face;
            let glyphs = if own.is_file {
                let file = face.subset(&glyphs).or_else(|| face.subset(&[]));
                let file = file.unwrap_or_default();
                Glyphs::File(pack(&file), file.len() as u32)
            } else {
                Glyphs::Drawn(glyphs.iter().map(|glyph| drawn(face, *glyph)).collect())
            };
            let letters = letters.into_iter();
            let letters = letters.map(|(glyph, text)| (width(face, glyph & !EMPTY), text.into()));
            let part = |em: f32| (em * 1000.0).clamp(0.0, 10_000.0) as u32;
            let (ascent, descent) = face.line();
            return Some(Font {
                id,
                name: face.name(),
                glyphs,
                letters: letters.collect(),
                ascent: part(ascent),
                descent: part(descent),
            });
        }
    }
}

/// In thousandths of an em, as in the file.
pub fn width(face: &Typeface, glyph: u32) -> u32 {
    (face.width(glyph) * 1000.0).round() as u32
}

/// The outline of a letter as drawing instructions, in thousandths of an em.
fn drawn(face: &Typeface, glyph: u32) -> Vec<u8> {
    let curves = match glyph & EMPTY {
        0 => face.outline(glyph),
        _ => Vec::new(),
    };
    let glyph = glyph & !EMPTY;
    let (mut least, mut most) = ([0.0f32; 2], [0.0f32; 2]);
    let mut reach = |x: f32, y: f32| {
        least = [least[0].min(x), least[1].min(y)];
        most = [most[0].max(x), most[1].max(y)];
    };
    for curve in &curves {
        match curve {
            Curve::Move(x, y) | Curve::Line(x, y) => reach(*x, *y),
            Curve::Cubic(all) => all.chunks(2).for_each(|at| reach(at[0], at[1])),
            Curve::Close => {}
        }
    }
    let mut pen = Pen::plain();
    let (extra, thousand) = (face.extra() * 1000.0, |part: f32| part * 1000.0);
    pen.numbers(&[width(face, glyph) as f32, 0.0]);
    pen.numbers(&least.map(|at| thousand(at) - extra));
    pen.numbers(&most.map(|at| thousand(at) + extra));
    pen.raw("d1\n");
    if extra > 0.0 {
        pen.number(extra);
        pen.raw("w ");
    }
    for curve in &curves {
        match curve {
            Curve::Move(x, y) => {
                pen.numbers(&[x, y].map(|at| thousand(*at)));
                pen.raw("m ");
            }
            Curve::Line(x, y) => {
                pen.numbers(&[x, y].map(|at| thousand(*at)));
                pen.raw("l ");
            }
            Curve::Cubic(all) => {
                pen.numbers(&all.map(thousand));
                pen.raw("c ");
            }
            Curve::Close => pen.raw("h "),
        }
    }
    if !curves.is_empty() {
        pen.raw(if extra > 0.0 { "B" } else { "f" });
    }
    pack(&pen.finish())
}
