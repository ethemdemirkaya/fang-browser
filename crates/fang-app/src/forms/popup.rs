//! The open list of a `<select>` and messages about wrong input. Both lie above the page, but
//! never reach out of its area.

use super::{ARROW, EDGE, View, areas, named};
use fang_dom::{Document, NodeId};
use fang_forms::{is_disabled, option_text, options};
use fang_layout::{Page, Rect, font};
use fang_text::Font;

/// The most rows that an open list shows at once.
const MAX_ROWS: usize = 20;
const MIN_ROW: f32 = 20.0;
/// Pages can set the size of this text, but not hide a list with it.
const FONT_SIZES: std::ops::RangeInclusive<f32> = 11.0..=28.0;
const BUBBLE_WIDTH: f32 = 280.0;

/// A line of a list: an option, or the heading of a group.
pub struct Row {
    pub option: Option<NodeId>,
    pub text: String,
    pub enabled: bool,
}

pub struct Popup {
    pub select: NodeId,
    pub rows: Vec<Row>,
    /// The row that Enter would choose.
    pub marked: Option<usize>,
    /// The first row that is visible.
    pub top: usize,
}

/// Where a list is, in CSS pixels from the top left of the visible part of the page.
pub struct Place {
    pub area: Rect,
    pub row: f32,
    pub font: Font,
    /// The rows that are visible.
    pub shown: std::ops::Range<usize>,
}

pub fn rows(doc: &Document, select: NodeId) -> Vec<Row> {
    let heading = |group: NodeId| Row {
        option: None,
        text: doc
            .element(group)
            .and_then(|group| group.attr("label"))
            .unwrap_or("")
            .to_owned(),
        enabled: false,
    };
    let mut rows = Vec::new();
    let mut group = None;
    for option in options(doc, select) {
        let around = doc.parent(option).filter(|id| named(doc, *id, "optgroup"));
        if around != group {
            rows.extend(around.map(heading));
            group = around;
        }
        let indent = if group.is_some() { "    " } else { "" };
        rows.push(Row {
            option: Some(option),
            text: format!("{indent}{}", option_text(doc, option)),
            enabled: !is_disabled(doc, option),
        });
    }
    rows
}

/// The next row from `from` on that can be chosen.
pub fn next(rows: &[Row], from: Option<usize>, forward: bool) -> Option<usize> {
    let enabled = |index: &usize| rows[*index].enabled;
    if forward {
        (from.map_or(0, |from| from + 1)..rows.len()).find(enabled)
    } else {
        (0..from.unwrap_or(rows.len())).rfind(enabled)
    }
}

/// The row that begins with these letters, looking from `from` on.
pub fn starting_with(rows: &[Row], typed: &str, from: usize) -> Option<usize> {
    let typed = typed.to_lowercase();
    let fits = |index: &usize| {
        let row = &rows[*index];
        row.enabled && row.text.trim_start().to_lowercase().starts_with(&typed)
    };
    let from = from.min(rows.len());
    (from..rows.len())
        .find(fits)
        .or_else(|| (0..from).find(fits))
}

impl Popup {
    /// Scrolls so that the marked row is visible.
    pub fn follow(&mut self) {
        let Some(marked) = self.marked else { return };
        // The place does not depend on the page here; an honest maximum is enough.
        self.top = self.top.min(marked);
        self.top = self.top.max((marked + 1).saturating_sub(self.count()));
    }

    pub fn count(&self) -> usize {
        self.rows.len().min(MAX_ROWS)
    }

    pub fn scroll(&mut self, rows: isize) {
        let end = self.rows.len() - self.count();
        self.top = self.top.saturating_add_signed(rows).min(end);
    }
}

impl View<'_> {
    /// Where the open list is. `None` if its control cannot be seen.
    pub fn popup_place(
        &self,
        popup: &Popup,
        layout: &Page,
        scroll: f32,
        size: (f32, f32),
    ) -> Option<Place> {
        let control = areas(layout, popup.select).last()?;
        let y = control.y - scroll;
        let view = Rect {
            x: 0.0,
            y: 0.0,
            width: size.0,
            height: size.1,
        };
        if y + control.height < 0.0 || y > view.height {
            return None;
        }
        let mut font = font(self.styles.get(popup.select));
        font.size = font.size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        let row = (font.size * 1.5).round().max(MIN_ROW);
        let below = view.height - y - control.height;
        let room = below.max(y) - 2.0;
        let count = popup.count().min((room / row).floor().max(1.0) as usize);
        let height = count as f32 * row + 2.0;
        let widest = popup
            .rows
            .iter()
            .map(|row| self.fonts.width(font, &row.text));
        let widest = widest.fold(0.0, f32::max) + 4.0 * EDGE + ARROW / 2.0;
        let width = widest.max(control.width).min(view.width);
        let area = Rect {
            x: control.x.min(view.width - width).max(0.0),
            y: if height <= below || below >= y {
                y + control.height
            } else {
                y - height
            },
            width,
            height,
        };
        // With less room than expected, the marked row still has to be visible.
        let mut top = popup
            .top
            .min(popup.rows.len() - count.min(popup.rows.len()));
        if let Some(marked) = popup.marked
            && count < popup.count()
        {
            top = top.min(marked).max((marked + 1).saturating_sub(count));
        }
        Some(Place {
            area: area.intersect(&view),
            row,
            font,
            shown: top..top + count.min(popup.rows.len()),
        })
    }

    /// The lines of the open message and where it is, in the same units.
    pub fn bubble_place(
        &self,
        node: NodeId,
        text: &str,
        layout: &Page,
        scroll: f32,
        size: (f32, f32),
    ) -> Option<(Rect, Font, Vec<String>)> {
        let control = areas(layout, node).last()?;
        let y = control.y - scroll;
        if y + control.height < 0.0 || y > size.1 {
            return None;
        }
        let mut font = font(&fang_css::Style::initial());
        font.family = fang_css::Family::Sans;
        font.size = 14.0;
        let text = super::text::Text {
            text: text.into(),
            secret: false,
            font,
            fonts: self.fonts,
        };
        let room = BUBBLE_WIDTH.min(size.0 - 40.0).max(20.0);
        let lines = text.lines(Some(room));
        let widest = lines.iter().map(|line| text.width(line.clone()));
        let width = widest.fold(0.0, f32::max) + 46.0;
        let height = lines.len() as f32 * 20.0 + 16.0;
        let below = y + control.height + 8.0;
        let area = Rect {
            x: control.x.min(size.0 - width).max(0.0),
            y: if below + height <= size.1 || y - 8.0 < height {
                below
            } else {
                y - 8.0 - height
            },
            width,
            height,
        };
        let lines = lines.into_iter().map(|line| text.text[line].to_owned());
        Some((area, font, lines.collect()))
    }
}
