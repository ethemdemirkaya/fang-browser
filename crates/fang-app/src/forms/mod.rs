//! Forms in the page process: which control has the focus, what is typed into it, and the lists
//! and messages that open above the page. What is entered lives in `fang-forms`.
//!
//! Everything here is painted inside the page area, so a page can only imitate itself.

mod draw;
mod input;
mod popup;
mod target;
#[cfg(test)]
mod tests;
mod text;

pub use input::{Deed, Desk};

use crate::pictures::Pictures;
use crate::select::Selection;
use crate::strings::strings;
use fang_css::{State, States, Style, Styles};
use fang_dom::{Document, NodeId};
use fang_forms::{Controls, Fault, Kind, is_disabled};
use fang_layout::{Control, Page, Rect, font, line};
use fang_sandbox::message::Look;
use fang_text::Fonts;
use popup::Popup;
use std::collections::HashMap;
use std::time::Instant;
use text::Text;

/// Larger numbers in `size`, `rows` and `cols` are not useful.
const MAX_COUNT: f32 = 1000.0;
/// Size of check boxes, in CSS pixels.
const BOX: f32 = 13.0;
/// Room for the arrow of a closed list.
const ARROW: f32 = 20.0;
/// Space around the options of an open list.
const EDGE: f32 = 4.0;
/// Space on both sides of the text on the button of a file field.
const BUTTON_EDGE: f32 = 8.0;

/// What changed, and so what has to be done again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub paint: bool,
    pub layout: bool,
    /// Also find the styles again.
    pub styles: bool,
}

impl Change {
    pub const PAINT: Self = Self {
        paint: true,
        layout: false,
        styles: false,
    };
    pub const STYLES: Self = Self {
        paint: true,
        layout: true,
        styles: true,
    };

    fn add(&mut self, other: Self) {
        self.paint |= other.paint;
        self.layout |= other.layout;
        self.styles |= other.styles;
    }
}

pub struct Forms {
    pub controls: Controls,
    pub focus: Option<NodeId>,
    /// The focus came from the keyboard, so it has to be easy to see.
    ring: bool,
    /// The clickable element under the mouse, and the one that is pressed.
    hover: Option<NodeId>,
    active: Option<NodeId>,
    /// The mouse selects text here.
    selecting: bool,
    /// Selected text of the page itself.
    pub selection: Selection,
    popup: Option<Popup>,
    /// What is wrong with a control.
    bubble: Option<(NodeId, String)>,
    /// How far text and lists are scrolled.
    scrolls: HashMap<NodeId, f32>,
    /// The same for boxes of the page with `overflow`, to the side and down.
    boxes: HashMap<NodeId, (f32, f32)>,
    /// The scroll bar that is pulled: its box, whether it goes down, and where it is held.
    bar: Option<(NodeId, bool, f32)>,
    /// Where the cursor wants to be when it moves up and down.
    goal: Option<f32>,
    /// Letters that were typed to find an option, and when.
    typed: Option<(String, Instant)>,
    /// The field that waits for files.
    picking: Option<NodeId>,
    /// Keys go to the page.
    pub is_active: bool,
    /// Whether `autofocus` was already looked for.
    looked: bool,
}

impl Default for Forms {
    fn default() -> Self {
        Self {
            controls: Controls::default(),
            focus: None,
            ring: false,
            hover: None,
            active: None,
            selecting: false,
            selection: Selection::default(),
            popup: None,
            bubble: None,
            scrolls: HashMap::new(),
            boxes: HashMap::new(),
            bar: None,
            goal: None,
            typed: None,
            picking: None,
            is_active: true,
            looked: false,
        }
    }
}

fn named(doc: &Document, id: NodeId, name: &str) -> bool {
    doc.element(id)
        .is_some_and(|element| &*element.name == name)
}

fn has(doc: &Document, id: NodeId, attribute: &str) -> bool {
    doc.element(id)
        .is_some_and(|element| element.attr(attribute).is_some())
}

fn kind(doc: &Document, id: NodeId) -> Option<Kind> {
    Kind::of(doc.element(id)?)
}

/// A node and everything around it.
fn chain(doc: &Document, id: Option<NodeId>) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(id, |id| doc.parent(*id))
}

/// A `<select>` that shows several options at once.
fn is_list(doc: &Document, select: NodeId) -> bool {
    has(doc, select, "multiple") || rows(doc, select) > 1.0
}

fn count(doc: &Document, id: NodeId, attribute: &str) -> Option<f32> {
    let number: f32 = doc.element(id)?.attr(attribute)?.trim().parse().ok()?;
    (number >= 1.0).then(|| number.floor().min(MAX_COUNT))
}

fn rows(doc: &Document, select: NodeId) -> f32 {
    let normal = if has(doc, select, "multiple") {
        4.0
    } else {
        1.0
    };
    count(doc, select, "size").unwrap_or(normal)
}

fn can_edit(doc: &Document, id: NodeId) -> bool {
    kind(doc, id).is_some_and(Kind::is_text) && !has(doc, id, "readonly") && !is_disabled(doc, id)
}

/// What a button says.
fn label(doc: &Document, id: NodeId) -> &str {
    let own = doc.element(id).and_then(|button| button.attr("value"));
    own.unwrap_or(match kind(doc, id) {
        Some(Kind::Submit) => strings().submit,
        Some(Kind::Reset) => strings().reset,
        _ => "",
    })
}

fn message(fault: &Fault) -> String {
    let text = strings();
    let with = |text: &str, value: &str| text.replace("{}", value);
    match fault {
        Fault::Missing => text.field_missing.into(),
        Fault::Unchecked => text.field_unchecked.into(),
        Fault::Unchosen => text.field_unchosen.into(),
        Fault::Email => text.field_email.into(),
        Fault::Url => text.field_url.into(),
        Fault::Number => text.field_number.into(),
        Fault::Small(min) => with(text.field_small, min),
        Fault::Large(max) => with(text.field_large, max),
        Fault::Step => text.field_step.into(),
        Fault::Short(min) => with(text.field_short, &min.to_string()),
        Fault::Pattern(title) if title.is_empty() => text.field_pattern.into(),
        Fault::Pattern(title) => format!("{} {title}", text.field_pattern),
        Fault::Custom(text) => text.clone(),
    }
}

impl States for Forms {
    fn is(&self, doc: &Document, id: NodeId, state: State) -> bool {
        let inside = |inner| chain(doc, inner).any(|around| around == id);
        let control = || {
            kind(doc, id).is_some_and(|kind| kind != Kind::Hidden)
                || ["option", "optgroup", "fieldset"]
                    .into_iter()
                    .any(|name| named(doc, id, name))
        };
        let field = || {
            let kind = kind(doc, id);
            kind.is_some_and(|kind| !kind.is_button() && kind != Kind::Hidden)
        };
        let faulty = || match kind(doc, id) {
            Some(_) => self.controls.fault(doc, id).is_some(),
            None => self.controls.first_fault(doc, id).is_some(),
        };
        match state {
            State::Hover => inside(self.hover),
            State::Active => inside(self.active),
            State::Focus => self.focus == Some(id),
            State::FocusVisible => self.focus == Some(id) && self.shows_focus(doc, id),
            State::FocusWithin => inside(self.focus),
            State::Checked => match kind(doc, id) {
                Some(Kind::Check | Kind::Radio) => self.controls.is_checked(doc, id),
                None if named(doc, id, "option") => chain(doc, Some(id))
                    .find(|around| named(doc, *around, "select"))
                    .is_some_and(|select| self.controls.chosen(doc, select).contains(&id)),
                _ => false,
            },
            State::Disabled => control() && is_disabled(doc, id),
            State::Enabled => control() && !is_disabled(doc, id),
            State::Required => field() && has(doc, id, "required"),
            State::Optional => field() && !has(doc, id, "required"),
            State::ReadWrite => can_edit(doc, id),
            State::ReadOnly => !can_edit(doc, id),
            State::PlaceholderShown => {
                has(doc, id, "placeholder")
                    && kind(doc, id).is_some_and(Kind::is_text)
                    && self.controls.text(doc, id).is_empty()
            }
            State::Valid => (field() || named(doc, id, "form")) && !faulty(),
            State::Invalid => (field() || named(doc, id, "form")) && faulty(),
        }
    }
}

impl Forms {
    /// Whether an open list or a message is there.
    pub fn has_popup(&self) -> bool {
        self.popup.is_some() || self.bubble.is_some()
    }

    /// Text fields always show that they have the focus.
    fn shows_focus(&self, doc: &Document, id: NodeId) -> bool {
        self.ring || kind(doc, id).is_some_and(Kind::is_text)
    }

    /// Forgets everything about nodes that do not exist any more.
    pub fn prune(&mut self, doc: &Document) {
        self.controls.prune(doc);
        let own = [
            &mut self.focus,
            &mut self.hover,
            &mut self.active,
            &mut self.picking,
        ];
        for id in own {
            *id = id.filter(|id| doc.contains(*id));
        }
        self.popup.take_if(|popup| {
            let mut options = popup.rows.iter().filter_map(|row| row.option);
            !doc.contains(popup.select) || options.any(|id| !doc.contains(id))
        });
        self.bubble.take_if(|(id, _)| !doc.contains(*id));
        self.scrolls.retain(|id, _| doc.contains(*id));
        self.boxes.retain(|id, _| doc.contains(*id));
    }

    /// The nodes that must stay.
    pub fn holds(&self) -> impl Iterator<Item = NodeId> + '_ {
        let popup = self.popup.as_ref().map(|popup| popup.select);
        let own = [self.focus, self.active, self.picking, popup];
        own.into_iter().flatten()
    }

    /// Puts everything that scrolls on its own to where it belongs, for a page that is scrolled
    /// to `look`.
    pub fn place(&self, layout: &mut Page, look: Look) {
        for (node, at) in &self.boxes {
            layout.scroll_box(*node, *at);
        }
        layout.follow(look.scroll, look.width, look.height);
    }
}

/// Opens or closes the `<details>` around a `<summary>`.
fn toggle(doc: &mut Document, summary: NodeId, open: bool) {
    if let Some(details) = doc.parent(summary) {
        if open {
            doc.set_attribute(details, "open", "");
        } else {
            doc.remove_attribute(details, "open");
        }
    }
}

/// A page with its forms, to measure and paint it.
pub struct View<'a> {
    pub doc: &'a Document,
    pub styles: &'a Styles,
    pub fonts: &'a Fonts,
    pub forms: &'a Forms,
    pub pictures: &'a Pictures,
    /// Scripts may ask where elements are.
    pub boxes: bool,
}

impl View<'_> {
    /// What a field shows, without its placeholder.
    fn text(&self, id: NodeId) -> Text<'_> {
        Text {
            text: self.forms.controls.text(self.doc, id),
            secret: kind(self.doc, id) == Some(Kind::Text(fang_forms::Text::Password)),
            font: font(self.styles.get(id)),
            fonts: self.fonts,
        }
    }

    /// The options of a list, with those that are headings of groups.
    fn rows(&self, select: NodeId) -> Vec<popup::Row> {
        popup::rows(self.doc, select)
    }

    fn row_height(&self, id: NodeId) -> f32 {
        let (above, below) = line(self.fonts, self.styles.get(id));
        (above + below).max(1.0)
    }

    /// What a file field says next to its button.
    fn files(&self, id: NodeId) -> String {
        match self.forms.controls.files(id) {
            [] => strings().no_file.into(),
            [file] => file.name.clone(),
            files => strings()
                .files_chosen
                .replace("{}", &files.len().to_string()),
        }
    }

    fn file_button(&self, id: NodeId) -> &'static str {
        if has(self.doc, id, "multiple") {
            strings().choose_files
        } else {
            strings().choose_file
        }
    }
}

impl fang_layout::Images for View<'_> {
    fn size(&self, node: NodeId) -> Option<(f32, f32)> {
        self.pictures.size(node)
    }

    fn background(&self, url: &str) -> Option<(f32, f32)> {
        self.pictures.background(url)
    }

    fn wants_boxes(&self) -> bool {
        self.boxes
    }

    fn control(&self, node: NodeId, style: &Style, fonts: &Fonts) -> Option<Control> {
        let doc = self.doc;
        let own = font(style);
        let (above, below) = line(fonts, style);
        let height = above + below;
        let columns = |name, normal| {
            let count = count(doc, node, name).unwrap_or(normal);
            count * fonts.advance(own, '0')
        };
        let widest = || {
            let rows = popup::rows(doc, node);
            let widths = rows.iter().map(|row| fonts.width(own, &row.text));
            widths.fold(0.0, f32::max)
        };
        let (width, height, is_line) = match kind(doc, node)? {
            Kind::Hidden | Kind::Image => return None,
            Kind::Text(_) => (columns("size", 20.0), height, true),
            Kind::Area => {
                let rows = count(doc, node, "rows").unwrap_or(2.0);
                (columns("cols", 20.0), rows * height, false)
            }
            Kind::Check | Kind::Radio => (BOX, BOX, false),
            Kind::Submit | Kind::Reset | Kind::Button => {
                (fonts.width(own, label(doc, node)), height, true)
            }
            Kind::File => {
                let button = fonts.width(own, self.file_button(node)) + 2.0 * BUTTON_EDGE;
                let width = button + 6.0 + fonts.width(own, strings().no_file);
                (width.max(20.0 * own.size), height + 6.0, true)
            }
            Kind::Select if is_list(doc, node) => {
                let width = widest() + 2.0 * EDGE + ARROW / 2.0;
                (width, rows(doc, node) * height, false)
            }
            Kind::Select => (widest() + ARROW, height, true),
        };
        Some(Control {
            width: width.ceil(),
            height,
            is_line,
        })
    }
}

/// Where the inside of a control is on the page.
fn inside(layout: &Page, id: NodeId) -> Option<Rect> {
    layout.items.iter().find_map(|item| match item {
        fang_layout::Item::Image { rect, node, .. } if *node == id => Some(*rect),
        _ => None,
    })
}

/// All areas of an element on the page.
fn areas(layout: &Page, id: NodeId) -> impl Iterator<Item = Rect> + '_ {
    let own = layout.areas().filter(move |(_, node)| *node == id);
    own.map(|(area, _)| area)
}

/// The clickable element at this place of the page.
fn hit(layout: &Page, x: f32, y: f32) -> Option<NodeId> {
    let mut areas = layout.areas();
    Some(areas.rfind(|(area, _)| area.contains(x, y))?.1)
}
