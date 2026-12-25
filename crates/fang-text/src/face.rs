//! One font in one style.

use harfrust::{Direction, Feature, Language, Script, ShapePlan, Tag};
use read_fonts::model::attribute::Style;
use read_fonts::model::{Blob, Font};
use read_fonts::types::GlyphId;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

/// Shaping rules are prepared per script and language, and a page uses few of them.
const MAX_PLANS: usize = 8;
const WEIGHT: Tag = Tag::new(b"wght");

/// A number that was never used before, for the keys of caches.
pub(crate) fn unique() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// An opened font file.
#[derive(Clone)]
pub(crate) struct Source {
    pub id: u32,
    pub font: Font,
    /// Place in a file with several fonts.
    pub index: u32,
    /// Lightest and boldest weight it can show.
    pub weight: (u16, u16),
    pub italic: bool,
}

/// Which weight a variable font is set to, and what must be imitated.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FaceStyle {
    weight: u16,
    bold: bool,
    slanted: bool,
}

impl Source {
    pub fn new(data: Blob, index: u32) -> Option<Self> {
        let font = Font::new(data, index)?;
        let attributes = font.default_attributes();
        let round = |weight: f32| weight.clamp(1.0, 1000.0) as u16;
        let weight = round(attributes.weight.value());
        let axis = font.axes().iter().find(|axis| axis.tag() == WEIGHT);
        let weight = axis.map_or((weight, weight), |axis| {
            (round(axis.min_value()), round(axis.max_value()))
        });
        Some(Self {
            id: unique(),
            italic: attributes.style != Style::Normal,
            weight,
            font,
            index,
        })
    }

    pub fn style(&self, weight: u16, italic: bool) -> FaceStyle {
        let (light, bold) = self.weight;
        FaceStyle {
            weight: if light < bold {
                weight.clamp(light, bold)
            } else {
                light
            },
            bold: weight >= 600 && bold < 600,
            slanted: italic && !self.italic,
        }
    }
}

/// Script, direction and language, and whether ligatures are allowed.
type PlanKey = (Option<Script>, bool, fang_css::Lang, bool);

pub(crate) struct Face {
    /// Number of the font file, and how it is used. The same after the file was closed and
    /// opened again.
    pub id: (u32, FaceStyle),
    pub font: Font,
    pub index: u32,
    /// Some glyphs may have several colours.
    pub has_color: bool,
    plans: RefCell<Vec<(PlanKey, Rc<ShapePlan>)>>,
}

impl Face {
    pub fn new(source: &Source, style: FaceStyle) -> Self {
        let font = if source.weight.0 < source.weight.1 {
            let weight = [(WEIGHT, f32::from(style.weight))];
            source.font.instance_builder().variations(weight).build()
        } else {
            source.font.clone()
        };
        Self {
            id: (source.id, style),
            has_color: !font.color_glyphs().is_empty(),
            font,
            index: source.index,
            plans: RefCell::default(),
        }
    }

    pub fn is(&self, source: &Source, style: FaceStyle) -> bool {
        self.id == (source.id, style)
    }

    /// The font has no bold style, so its letters must be thickened.
    pub fn bold(&self) -> bool {
        self.id.1.bold
    }

    /// The font has no italic style, so its letters must be slanted.
    pub fn slanted(&self) -> bool {
        self.id.1.slanted
    }

    pub fn glyph(&self, char: char) -> Option<GlyphId> {
        let glyph = self.font.charmap().map_unicode(char)?;
        (glyph != GlyphId::new(0)).then_some(glyph)
    }

    /// Ascent, descent and line gap in em.
    pub fn line(&self) -> Option<(f32, f32, f32)> {
        let line = self.font.metrics().h_line()?;
        let em = f32::from(self.font.units_per_em());
        let part = |value: f64| (value as f32 / em).clamp(0.0, 3.0);
        Some((
            part(line.ascender.to_f64()),
            part(-line.descender.to_f64()),
            part(line.line_gap.to_f64()),
        ))
    }

    pub fn plan(&self, key: PlanKey) -> Rc<ShapePlan> {
        let mut plans = self.plans.borrow_mut();
        if let Some((_, plan)) = plans.iter().find(|(known, _)| *known == key) {
            return plan.clone();
        }
        let (script, rtl, lang, ligatures) = key;
        let direction = if rtl {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        };
        let off = |tag| Feature::new(Tag::new(tag), 0, ..);
        let off = [off(b"liga"), off(b"clig")];
        let features = if ligatures { &[][..] } else { &off[..] };
        let language = Language::new(lang.tag());
        let plan = ShapePlan::new(&self.font, direction, script, language.as_ref(), features);
        let plan = Rc::new(plan);
        if plans.len() >= MAX_PLANS {
            plans.remove(0);
        }
        plans.push((key, plan.clone()));
        plan
    }
}
