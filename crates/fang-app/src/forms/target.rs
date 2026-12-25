//! Selected text of the page itself, and what the menu of the right mouse button is about.

use super::input::Desk;
use super::{Change, can_edit, hit, kind, named};
use crate::select;
use fang_forms::{Kind, Text};
use fang_layout::Item;
use fang_sandbox::forms::{Key, Private};
use fang_sandbox::message::{FromPage, MAX_COPY};
use fang_sandbox::target::{Field, MAX_SELECTED, Target};
use std::ops::Range;

impl Desk<'_> {
    fn place(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x, y + self.look.scroll)
    }

    fn choose_text(&mut self, range: Range<usize>) {
        self.forms.selection.set(range);
        self.change.add(Change::PAINT);
    }

    pub(super) fn unselect(&mut self) {
        self.forms.selection.mouse = None;
        if !self.forms.selection.is_empty() {
            self.choose_text(0..0);
        }
    }

    /// The mouse button went down next to everything that can be clicked.
    pub(super) fn press_text(&mut self, mouse: (f32, f32), clicks: u8, shift: bool) {
        let place = self.place(mouse);
        let Some(at) = select::at(self.layout, self.fonts, place) else {
            return;
        };
        match clicks {
            0 | 1 if shift && !self.forms.selection.is_empty() => {
                self.forms.selection.extend(at);
                self.change.add(Change::PAINT);
            }
            0 | 1 => self.choose_text(at..at),
            // Only for what is really there, and not for the nearest text.
            _ if !select::is_text(self.layout, self.fonts, place) => self.unselect(),
            2 => self.choose_text(select::word(self.layout, self.fonts, at)),
            _ => self.choose_text(select::paragraph(self.layout, self.fonts, at)),
        }
        self.forms.selection.mouse = (clicks < 2).then_some(mouse);
    }

    /// The mouse, or the page under it, moved with the button down.
    pub(super) fn drag_text(&mut self, mouse: (f32, f32)) {
        if self.forms.selection.mouse.is_none() {
            return;
        }
        self.forms.selection.mouse = Some(mouse);
        if let Some(at) = select::at(self.layout, self.fonts, self.place(mouse))
            && self.forms.selection.extend(at)
        {
            self.change.add(Change::PAINT);
        }
    }

    /// Extends the selection after the page was scrolled under the mouse.
    pub fn follow_mouse(&mut self) {
        if let Some(mouse) = self.forms.selection.mouse {
            self.drag_text(mouse);
        }
    }

    /// Keys for the text of the page. Returns whether it was one.
    pub(super) fn select_key(&mut self, key: Key) -> bool {
        match key {
            Key::SelectAll => self.choose_text(select::all(self.layout)),
            Key::Copy => {
                let text = self.selected_text();
                self.copy(text);
            }
            _ => return false,
        }
        true
    }

    fn selected_text(&self) -> String {
        if self.forms.selection.is_empty() {
            return String::new();
        }
        select::copy(self.layout, self.fonts, self.forms.selection.range())
    }

    pub(super) fn copy(&mut self, mut text: String) {
        if !text.is_empty() {
            text.truncate(text.floor_char_boundary(MAX_COPY));
            self.out.push(FromPage::Copy(Private(text)));
        }
    }

    pub(super) fn is_text(&self, place: (f32, f32)) -> bool {
        select::is_text(self.layout, self.fonts, self.place(place))
    }

    /// The right mouse button went down. Looks at what is there, and prepares it for what can
    /// be chosen in the menu.
    pub(super) fn menu(&mut self, number: u32, mouse: (f32, f32)) {
        self.close();
        let place = self.place(mouse);
        let found = hit(self.layout, place.0, place.1);
        let field = found.filter(|id| kind(self.doc, *id).is_some_and(Kind::is_text));
        let range = self.forms.selection.range();
        if field.is_some() || !select::contains(self.layout, self.fonts, range, place) {
            self.unselect();
        }
        let mut target = Target {
            field: field.map(|id| self.menu_field(id, mouse)),
            ..Target::default()
        };
        let mut selected = self.selected_text();
        selected.truncate(selected.floor_char_boundary(MAX_SELECTED));
        target.selected = Private(selected);
        if let Some(link) = found.filter(|id| named(self.doc, *id, "a")) {
            let link = self.doc.element(link);
            let link = link.and_then(|link| Some((link.attr("href")?, link.attr("download"))));
            if let Some((href, save)) = link {
                target.link = self.base.join(href.trim()).ok().map(String::from);
                target.save = save.map(str::to_owned);
            }
        }
        // The upper one of two pictures.
        let mut items = self.layout.items.iter().rev();
        let picture = items.find_map(|item| match item {
            Item::Image { rect, clip, node } if rect.intersect(clip).contains(place.0, place.1) => {
                Some(*node)
            }
            _ => None,
        });
        let picture = picture.and_then(|node| self.pictures.url(node));
        target.picture = picture.map(|url| url.as_str().to_owned());
        self.out.push(FromPage::Target { number, target });
    }

    /// Gives a field the focus, as every click does, but keeps what is selected in it.
    fn menu_field(&mut self, id: fang_dom::NodeId, (x, y): (f32, f32)) -> Field {
        if self.can_focus(id) {
            self.focus(Some(id), false);
        }
        let at = self.position(id, x, y);
        if let Some(editor) = self.forms.controls.edit(self.doc, id) {
            if let Some(at) = at.filter(|at| !editor.selection().contains(at)) {
                editor.place(at, false);
            }
            self.change.add(Change::PAINT);
        }
        let editor = self.forms.controls.editor(id);
        Field {
            editable: can_edit(self.doc, id),
            filled: !self.forms.controls.text(self.doc, id).is_empty(),
            selected: editor.is_some_and(|editor| !editor.selected().is_empty()),
            secret: kind(self.doc, id) == Some(Kind::Text(Text::Password)),
        }
    }
}
