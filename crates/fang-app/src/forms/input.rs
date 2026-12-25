//! What happens when the person uses the mouse and the keyboard on a page.

use super::popup::{self, Popup};
use super::text::{follow, line_of};
use super::{
    Change, Forms, View, areas, can_edit, chain, has, hit, inside, is_list, kind, message, named,
    toggle,
};
use crate::pictures::Pictures;
use crate::strings::strings;
use encoding_rs::Encoding;
use fang_css::{State, States, Styles};
use fang_dom::{Document, NodeId};
use fang_forms::{Kind, Method, Plan, Step, form_of, is_disabled, labelled};
use fang_layout::{Page, Rect};
use fang_net::Url;
use fang_sandbox::forms::{Input, Key, Pick, Status, Submission, Wants};
use fang_sandbox::message::{FromPage, Look};
use fang_text::Fonts;
use std::time::{Duration, Instant};

/// Letters that come faster are searched together in a list.
const TYPING: Duration = Duration::from_secs(1);
/// Space between the edge of the window and what is scrolled into it.
const MARGIN: f32 = 20.0;

/// What the person did, if scripts have to hear of it before it has an effect, or after.
#[derive(Clone, Debug, PartialEq)]
pub enum Deed {
    /// Clicked with the keyboard. The second one asks for a new tab.
    Click(NodeId, bool),
    Submit(NodeId),
    /// Pressed Enter in a field.
    Enter,
    /// Changed a control, by typing this text. The last one: the change is complete.
    Edited(NodeId, Option<String>, bool),
}

/// A page that is being used, with everything that this needs.
pub struct Desk<'a> {
    pub doc: &'a mut Document,
    pub forms: &'a mut Forms,
    pub styles: &'a Styles,
    pub pictures: &'a Pictures,
    pub fonts: &'a Fonts,
    pub layout: &'a Page,
    /// What the person sees. The scroll position is inside the page.
    pub look: Look,
    /// The address of the page, and the one that others are relative to.
    pub url: &'a Url,
    pub base: &'a Url,
    pub charset: &'static Encoding,
    /// Messages for the browser process.
    pub out: Vec<FromPage>,
    pub change: Change,
    /// Scripts hear of everything first. Then this only notes what would happen.
    pub scripted: bool,
    pub deeds: Vec<Deed>,
}

impl Desk<'_> {
    fn view(&self) -> View<'_> {
        View {
            doc: self.doc,
            styles: self.styles,
            fonts: self.fonts,
            forms: self.forms,
            pictures: self.pictures,
            boxes: false,
        }
    }

    fn size(&self) -> (f32, f32) {
        (self.look.width, self.look.height)
    }

    /// Finds the styles again if rules ask for this state of these elements.
    fn restyle(&mut self, state: State, ids: impl IntoIterator<Item = NodeId>) {
        if self.styles.reacts(self.doc, self.forms, state, ids) {
            self.change.add(Change::STYLES);
        }
    }

    pub fn input(&mut self, input: Input) {
        match input {
            Input::Press {
                x,
                y,
                clicks,
                shift,
            } => self.press(x, y, clicks, shift),
            Input::Drag { x, y } => self.drag(x, y),
            Input::Release { x, y, control } => self.release(x, y, control),
            Input::Menu { number, x, y } => self.menu(number, (x, y)),
            Input::Key {
                key,
                shift,
                control,
            } => self.key(key, shift, control),
            Input::Text(text) => self.typed(&text.0),
            Input::Wheel { x, y, by } => self.wheel(x, y, by),
            Input::Active(active) => {
                self.forms.is_active = active;
                if !active {
                    self.close();
                }
                self.change.add(Change::PAINT);
            }
            Input::Files(files) => {
                if let Some(field) = self.forms.picking.take() {
                    let one = !has(self.doc, field, "multiple");
                    let count = if one { 1 } else { files.len() };
                    let files = files.into_iter().take(count).collect();
                    self.edited(field, |desk| desk.forms.controls.set_files(field, files));
                }
            }
        }
    }

    /// Closes what is open above the page. Returns whether there was something.
    pub(super) fn close(&mut self) -> bool {
        let open = self.forms.popup.take().is_some() | self.forms.bubble.take().is_some();
        if open {
            self.change.add(Change::PAINT);
        }
        open
    }

    // The focus.

    pub fn can_focus(&self, id: NodeId) -> bool {
        let Some(element) = self.doc.element(id) else {
            return false;
        };
        match kind(self.doc, id) {
            Some(kind) => kind != Kind::Hidden && !is_disabled(self.doc, id),
            None => match &*element.name {
                "a" => element.attr("href").is_some(),
                "summary" => true,
                _ => self.scripted && element.attr("tabindex").is_some(),
            },
        }
    }

    pub fn focus(&mut self, id: Option<NodeId>, ring: bool) {
        let old = self.forms.focus;
        if old == id && self.forms.ring == ring {
            return;
        }
        (self.forms.focus, self.forms.ring) = (id, ring);
        self.forms.goal = None;
        self.forms.typed = None;
        if let Some(id) = id.filter(|id| old != Some(*id)) {
            // From now on it has a cursor.
            self.forms.controls.edit(self.doc, id);
        }
        self.change.add(Change::PAINT);
        let both = [old, id].into_iter().flatten();
        self.restyle(State::Focus, both.clone());
        self.restyle(State::FocusVisible, both.clone());
        let around: Vec<_> = both.flat_map(|id| chain(self.doc, Some(id))).collect();
        self.restyle(State::FocusWithin, around);
    }

    /// Goes to the next element that can have the focus. It goes round.
    fn tab(&mut self, forward: bool) {
        let shown: std::collections::HashSet<_> =
            self.layout.links.iter().map(|(_, node)| *node).collect();
        let doc = &*self.doc;
        let mut all: Vec<_> = doc
            .subtree(doc.root())
            .filter(|id| {
                let index = doc.element(*id).and_then(|e| e.attr("tabindex"));
                shown.contains(id)
                    && Some(*id) != self.forms.focus.filter(|focus| focus != id)
                    && self.can_focus(*id)
                    && !index.is_some_and(|index| index.trim().starts_with('-'))
                    && !self.forms.controls.is_skipped(doc, *id)
            })
            .collect();
        if !forward {
            all.reverse();
        }
        let order = |id: NodeId| doc.subtree(doc.root()).position(|other| other == id);
        let next = match self.forms.focus {
            None => all.first(),
            Some(focus) => match all.iter().position(|id| *id == focus) {
                Some(at) => all.get(at + 1).or(all.first()),
                // It is not in the list, so go on from its place in the document.
                None => {
                    let at = order(focus);
                    let after = |id: &&NodeId| (order(**id) > at) == forward;
                    all.iter().find(after).or(all.first())
                }
            },
        };
        if let Some(next) = next.copied() {
            self.focus(Some(next), true);
            if let Some(editor) = self.forms.controls.edit(self.doc, next)
                && kind(self.doc, next) != Some(Kind::Area)
            {
                editor.select_all();
            }
            self.reveal(next);
        }
    }

    /// Focuses the field with `autofocus`, once for every page.
    pub fn autofocus(&mut self) {
        if self.forms.looked || self.forms.focus.is_some() {
            return;
        }
        let mut wanted = self.layout.links.iter().map(|(_, node)| *node);
        let wanted = wanted.find(|id| has(self.doc, *id, "autofocus") && self.can_focus(*id));
        if wanted.is_some() {
            self.forms.looked = true;
            self.focus(wanted, false);
        }
    }

    /// Asks for this element to be scrolled into the window.
    pub fn reveal(&mut self, id: NodeId) {
        let own = self.layout.links.iter().find(|(_, node)| *node == id);
        let Some(mut area) = own.map(|(area, _)| *area) else {
            return;
        };
        if let Some((node, to)) = self.layout.uncover(id, area) {
            let old = self.forms.boxes.insert(node, to).unwrap_or_default();
            area.x -= to.0 - old.0;
            area.y -= to.1 - old.1;
            self.change.add(Change::PAINT);
        }
        let y = area.y - self.look.scroll;
        if y < 0.0 || y + area.height > self.look.height {
            self.out.push(FromPage::Reveal {
                y: (area.y - MARGIN).clamp(0.0, 1e9),
                height: (area.height + 2.0 * MARGIN).clamp(0.0, 1e9),
            });
        }
    }

    // The mouse.

    /// Which element is under the mouse. `quick`: finding the styles again takes no time.
    pub fn hover(&mut self, pointer: Option<(f32, f32)>, quick: bool) {
        let covered = pointer.is_some_and(|(x, y)| self.over_popup(x, y).is_some());
        let found = pointer
            .filter(|_| !covered)
            .and_then(|(x, y)| hit(self.layout, x, y + self.look.scroll));
        if let Some((x, y)) = pointer.filter(|_| covered) {
            self.mark_row(x, y);
        }
        let old = self.forms.hover;
        if old == found || !quick {
            return;
        }
        let before: Vec<_> = chain(self.doc, old).collect();
        let after: Vec<_> = chain(self.doc, found).collect();
        // What is around both stays as it is.
        let mut changed: Vec<_> = before
            .iter()
            .filter(|id| !after.contains(id))
            .copied()
            .collect();
        changed.extend(after.iter().filter(|id| !before.contains(id)));
        self.forms.hover = found;
        self.restyle(State::Hover, changed);
    }

    fn set_active(&mut self, id: Option<NodeId>) {
        let old = std::mem::replace(&mut self.forms.active, id);
        if old != id {
            let both = [old, id].into_iter();
            let around: Vec<_> = both.flat_map(|id| chain(self.doc, id)).collect();
            self.restyle(State::Active, around);
        }
    }

    fn popup_place(&self) -> Option<popup::Place> {
        let popup = self.forms.popup.as_ref()?;
        let view = self.view();
        view.popup_place(popup, self.layout, self.look.scroll, self.size())
    }

    /// The row of the open list at this place. `Some(None)` is its edge.
    pub fn over_popup(&self, x: f32, y: f32) -> Option<Option<usize>> {
        let place = self
            .popup_place()
            .filter(|place| place.area.contains(x, y))?;
        let row = ((y - place.area.y - 1.0) / place.row).max(0.0) as usize + place.shown.start;
        let enabled = |row: &usize| {
            let popup = self.forms.popup.as_ref();
            popup.is_some_and(|popup| popup.rows[*row].enabled)
        };
        Some(Some(row).filter(|row| place.shown.contains(row) && enabled(row)))
    }

    fn mark_row(&mut self, x: f32, y: f32) {
        if let Some(Some(row)) = self.over_popup(x, y)
            && let Some(popup) = &mut self.forms.popup
            && popup.marked != Some(row)
        {
            popup.marked = Some(row);
            self.change.add(Change::PAINT);
        }
    }

    fn press(&mut self, x: f32, y: f32, clicks: u8, shift: bool) {
        match self.over_popup(x, y) {
            Some(Some(row)) => return self.choose_row(row),
            Some(None) => return,
            None => {}
        }
        self.forms.bar = self.layout.bar_at(x, y + self.look.scroll);
        if self.forms.bar.is_some() {
            return;
        }
        let was_open = self.forms.popup.as_ref().map(|popup| popup.select);
        self.close();
        let found = hit(self.layout, x, y + self.look.scroll);
        self.set_active(found);
        let Some(id) = found else {
            self.focus(None, false);
            return self.press_text((x, y), clicks, shift);
        };
        self.unselect();
        if named(self.doc, id, "label") {
            return;
        }
        self.focus(Some(id).filter(|id| self.can_focus(*id)), false);
        if self.forms.focus != found {
            return;
        }
        match kind(self.doc, id) {
            Some(kind) if kind.is_text() => {
                let Some(at) = self.position(id, x, y) else {
                    return;
                };
                let area = kind == Kind::Area;
                let line = area.then(|| self.line_at(id, at)).flatten();
                if let Some(editor) = self.forms.controls.edit(self.doc, id) {
                    match clicks {
                        0 | 1 => editor.place(at, shift),
                        2 => editor.select_word(at),
                        _ => match line {
                            Some(line) => {
                                editor.place(line.start, false);
                                editor.place(line.end, true);
                            }
                            None => editor.select_all(),
                        },
                    }
                }
                self.forms.goal = None;
                self.forms.selecting = clicks < 2;
                self.follow(id);
            }
            Some(Kind::Select) if is_list(self.doc, id) => self.press_list(id, x, y, shift),
            Some(Kind::Select) if was_open != Some(id) => self.open(id),
            _ => {}
        }
    }

    fn drag(&mut self, x: f32, y: f32) {
        if let Some((node, down, held)) = self.forms.bar {
            let at = if down { y + self.look.scroll } else { x };
            if let Some(to) = self.layout.pull_bar(node, down, at - held) {
                self.forms.boxes.insert(node, to);
                self.change.add(Change::PAINT);
            }
            return;
        }
        self.drag_text((x, y));
        if self.forms.selecting
            && let Some(id) = self.forms.focus
            && let Some(at) = self.position(id, x, y)
            && let Some(editor) = self.forms.controls.edit(self.doc, id)
            && editor.cursor() != at
        {
            editor.place(at, true);
            self.follow(id);
        }
    }

    fn release(&mut self, x: f32, y: f32, control: bool) {
        self.forms.selecting = false;
        if self.forms.bar.take().is_some() {
            return;
        }
        self.forms.selection.mouse = None;
        let pressed = self.forms.active;
        self.set_active(None);
        if self.scripted {
            return;
        }
        let found = hit(self.layout, x, y + self.look.scroll);
        let Some(id) = pressed.filter(|_| pressed == found) else {
            return;
        };
        // The browser process follows links itself.
        if !named(self.doc, id, "a") {
            let at = areas(self.layout, id).last();
            let at = at.map_or((0, 0), |area| {
                let y = y + self.look.scroll;
                ((x - area.x) as i32, (y - area.y) as i32)
            });
            self.click(id, at, control);
        }
    }

    /// What a click does, with the mouse or the keyboard. `at` is the place in the element.
    fn click(&mut self, id: NodeId, at: (i32, i32), new_tab: bool) {
        if self.scripted {
            return self.deeds.push(Deed::Click(id, new_tab));
        }
        if named(self.doc, id, "label") {
            let Some(target) = labelled(self.doc, id).filter(|id| self.can_focus(*id)) else {
                return;
            };
            self.focus(Some(target), false);
            let kind = kind(self.doc, target);
            if !kind.is_some_and(Kind::is_text) && kind != Some(Kind::Select) {
                self.click(target, (0, 0), new_tab);
            }
            return;
        }
        if is_disabled(self.doc, id) {
            return;
        }
        match kind(self.doc, id) {
            Some(Kind::Check) => {
                let checked = !self.forms.controls.is_checked(self.doc, id);
                self.check(id, checked);
            }
            Some(Kind::Radio) => self.check(id, true),
            Some(Kind::Submit | Kind::Image) => {
                if let Some(form) = form_of(self.doc, id) {
                    self.submit(form, Some(id), at, new_tab);
                }
            }
            Some(Kind::Reset) => {
                if let Some(form) = form_of(self.doc, id) {
                    self.forms.controls.reset(self.doc, form);
                    self.forms.scrolls.clear();
                    // Any rule can ask for something that changed.
                    self.change.add(Change::STYLES);
                }
            }
            _ => self.activate(id, new_tab),
        }
    }

    /// Does what clicks on elements mean that are not only about a control.
    pub fn activate(&mut self, id: NodeId, new_tab: bool) {
        match kind(self.doc, id) {
            Some(Kind::File) => {
                self.forms.picking = Some(id);
                let accept = self.doc.element(id).and_then(|field| field.attr("accept"));
                self.out.push(FromPage::Pick(Pick {
                    multiple: has(self.doc, id, "multiple"),
                    accept: accept.unwrap_or("").to_owned(),
                }));
            }
            Some(_) => {}
            None if named(self.doc, id, "summary") => self.toggle(id),
            None if named(self.doc, id, "a") => self.open_link(id, new_tab),
            None => {}
        }
    }

    fn toggle(&mut self, summary: NodeId) {
        let details = self.doc.parent(summary);
        if let Some(details) = details.filter(|id| named(self.doc, *id, "details")) {
            let open = !has(self.doc, details, "open");
            toggle(self.doc, summary, open);
            self.change.add(Change::STYLES);
        }
    }

    fn open_link(&mut self, id: NodeId, new_tab: bool) {
        let link = self.doc.element(id);
        let href = link.and_then(|link| link.attr("href"));
        let save = link.and_then(|link| link.attr("download"));
        let save = save.map(str::to_owned);
        let Some(url) = href.and_then(|href| self.base.join(href.trim()).ok()) else {
            return;
        };
        self.send(Submission {
            url: url.into(),
            post: false,
            encoding: fang_forms::Encoding::Url,
            entries: None,
            new_tab,
            secret: false,
            save,
        });
    }

    fn wheel(&mut self, x: f32, y: f32, by: f32) {
        if self.over_popup(x, y).is_some()
            && let Some(place) = self.popup_place()
            && let Some(popup) = &mut self.forms.popup
        {
            popup.marked = None;
            popup.scroll((by / place.row).round() as isize);
            return self.change.add(Change::PAINT);
        }
        let y = y + self.look.scroll;
        if let Some(id) = hit(self.layout, x, y)
            && let Some(rect) = inside(self.layout, id)
        {
            let (content, room) = self.view().heights(id, rect);
            let old = self.forms.scrolls.get(&id).copied().unwrap_or(0.0);
            let new = (old + by).min(content - room).max(0.0);
            if new != old {
                self.forms.scrolls.insert(id, new);
                return self.change.add(Change::PAINT);
            }
        }
        if let Some((node, to)) = self.layout.wheel(x, y, by) {
            self.forms.boxes.insert(node, to);
            self.change.add(Change::PAINT);
        }
    }

    // Text.

    /// The lines of a field, and the width of the free space on their left.
    fn lines(&self, id: NodeId, rect: Rect) -> Vec<std::ops::Range<usize>> {
        let view = self.view();
        view.lines(id, &view.text(id), rect.width)
    }

    fn line_at(&self, id: NodeId, at: usize) -> Option<std::ops::Range<usize>> {
        let lines = self.lines(id, inside(self.layout, id)?);
        Some(lines[line_of(&lines, at)].clone())
    }

    /// The position in the text of a field at this place of the window.
    pub(super) fn position(&self, id: NodeId, x: f32, y: f32) -> Option<usize> {
        let rect = inside(self.layout, id)?;
        let view = self.view();
        let text = view.text(id);
        let lines = view.lines(id, &text, rect.width);
        let scroll = self.forms.scrolls.get(&id).copied().unwrap_or(0.0);
        let y = y + self.look.scroll - rect.y + scroll;
        let area = kind(self.doc, id) == Some(Kind::Area);
        let number = if area {
            (y / view.row_height(id)).max(0.0) as usize
        } else {
            0
        };
        let number = number.min(lines.len() - 1);
        let line = lines[number].clone();
        let free = rect.width - text.width(line.clone());
        let shift = if area { 0.0 } else { scroll };
        let left = rect.x + super::draw::indent(self.styles.get(id), free) - shift;
        let at = text.at(line.clone(), x - left);
        Some(before_break(&lines, number, at, &text.text))
    }

    /// Scrolls a field so that its cursor can be seen.
    fn follow(&mut self, id: NodeId) {
        self.change.add(Change::PAINT);
        if let Some(rect) = inside(self.layout, id) {
            let scroll = self.view().scroll_to_cursor(id, rect);
            self.forms.scrolls.insert(id, scroll);
        }
    }

    /// Changes what a control holds, and finds the styles again if that matters to them.
    fn edited(&mut self, id: NodeId, change: impl FnOnce(&mut Self)) {
        let done = !kind(self.doc, id).is_some_and(Kind::is_text);
        self.deeds.push(Deed::Edited(id, None, done));
        let ids = [Some(id), form_of(self.doc, id)];
        let ids = ids.into_iter().flatten();
        let watched: Vec<_> = [State::PlaceholderShown, State::Valid, State::Invalid]
            .into_iter()
            .filter(|state| (self.styles).reacts(self.doc, &*self.forms, *state, ids.clone()))
            .collect();
        let states = |desk: &Self| -> Vec<bool> {
            let pairs = watched
                .iter()
                .flat_map(|state| ids.clone().map(move |id| (*state, id)));
            pairs
                .map(|(state, id)| desk.forms.is(desk.doc, id, state))
                .collect()
        };
        let before = states(self);
        change(self);
        self.change.add(Change::PAINT);
        if states(self) != before {
            self.change.add(Change::STYLES);
        }
    }

    fn check(&mut self, id: NodeId, checked: bool) {
        self.edited(id, |desk| {
            desk.forms.controls.set_checked(desk.doc, id, checked);
        });
        let doc = &*self.doc;
        let others = doc.ids().filter(|id| kind(doc, *id) == Some(Kind::Radio));
        let all: Vec<_> = others.chain([id]).collect();
        self.restyle(State::Checked, all);
    }

    /// Text from the keyboard, an input method or the clipboard.
    fn typed(&mut self, text: &str) {
        self.forms.bubble = None;
        if self.forms.popup.is_some() {
            return self.search(text);
        }
        let Some(id) = self.forms.focus else { return };
        match kind(self.doc, id) {
            Some(Kind::Select) => self.search(text),
            Some(own) if own.is_text() && can_edit(self.doc, id) => {
                let mut text = text.to_owned();
                if own == Kind::Text(fang_forms::Text::Number) {
                    text.retain(|c| c.is_ascii_digit() || "+-.,eE".contains(c));
                    if text.is_empty() {
                        return;
                    }
                }
                self.change_text(id, |editor| editor.insert(&text));
                if let Some(Deed::Edited(_, new, _)) = self.deeds.last_mut() {
                    *new = Some(text);
                }
            }
            _ => {}
        }
    }

    fn change_text(&mut self, id: NodeId, change: impl FnOnce(&mut fang_forms::Editor)) {
        self.forms.goal = None;
        self.edited(id, |desk| {
            if let Some(editor) = desk.forms.controls.edit(desk.doc, id) {
                change(editor);
            }
        });
        self.follow(id);
        self.reveal(id);
    }

    // Keys.

    fn key(&mut self, key: Key, shift: bool, control: bool) {
        if self.forms.popup.is_some() {
            return self.popup_key(key, shift);
        }
        if self.close() && key == Key::Escape {
            return;
        }
        if key == Key::Tab {
            return self.tab(!shift);
        }
        let focus = self.forms.focus;
        let field = focus.and_then(|id| kind(self.doc, id));
        if !field.is_some_and(Kind::is_text) && self.select_key(key) {
            return;
        }
        let Some(id) = focus else { return };
        match field {
            Some(kind) if kind.is_text() => self.text_key(id, kind, key, shift, control),
            Some(Kind::Select) if is_list(self.doc, id) => match key {
                Key::Up | Key::Left => self.step(id, false),
                Key::Down | Key::Right => self.step(id, true),
                Key::Home => self.step_to(id, true),
                Key::End => self.step_to(id, false),
                Key::Enter => self.implicit(id),
                _ => {}
            },
            Some(Kind::Select) => match key {
                Key::Up | Key::Left => self.step(id, false),
                Key::Down | Key::Right => self.step(id, true),
                Key::Home => self.step_to(id, true),
                Key::End => self.step_to(id, false),
                Key::Enter | Key::Space => self.open(id),
                _ => {}
            },
            Some(Kind::Radio) => match key {
                Key::Up | Key::Left => self.next_radio(id, false),
                Key::Down | Key::Right => self.next_radio(id, true),
                Key::Space => self.click(id, (0, 0), false),
                Key::Enter => self.implicit(id),
                _ => {}
            },
            Some(Kind::Check) => match key {
                Key::Space => self.click(id, (0, 0), false),
                Key::Enter => self.implicit(id),
                _ => {}
            },
            _ if key == Key::Enter => self.click(id, (0, 0), control),
            _ if key == Key::Space && !named(self.doc, id, "a") => {
                self.click(id, (0, 0), control);
            }
            _ => {}
        }
    }

    fn next_radio(&mut self, id: NodeId, forward: bool) {
        if let Some(next) = self.forms.controls.next_radio(self.doc, id, forward) {
            self.focus(Some(next), true);
            self.check(next, true);
            self.reveal(next);
        }
    }

    fn text_key(&mut self, id: NodeId, own: Kind, key: Key, shift: bool, control: bool) {
        let area = own == Kind::Area;
        let secret = own == Kind::Text(fang_forms::Text::Password);
        let editable = can_edit(self.doc, id);
        let step = match key {
            Key::Left if control => Step::WordLeft,
            Key::Left | Key::Backspace if !control => Step::Left,
            Key::Right if control => Step::WordRight,
            Key::Right | Key::Delete if !control => Step::Right,
            Key::Backspace => Step::WordLeft,
            Key::Delete => Step::WordRight,
            Key::Home => Step::Start,
            _ => Step::End,
        };
        // Words of a password are nobody's business.
        let step = match step {
            Step::WordLeft if secret => Step::Start,
            Step::WordRight if secret => Step::End,
            step => step,
        };
        match key {
            Key::Enter if area => {
                if editable {
                    self.change_text(id, |editor| editor.insert("\n"));
                }
            }
            Key::Enter => self.implicit(id),
            Key::Backspace | Key::Delete if editable => {
                self.change_text(id, |editor| editor.delete(step));
            }
            Key::Undo | Key::Redo if editable => {
                self.change_text(id, |editor| editor.undo(key == Key::Undo));
            }
            Key::Copy | Key::Cut => {
                let selected = self
                    .forms
                    .controls
                    .editor(id)
                    .map(|editor| editor.selected());
                if let Some(text) = selected.filter(|text| !text.is_empty() && !secret) {
                    self.copy(text.to_owned());
                    if key == Key::Cut && editable {
                        self.change_text(id, |editor| editor.insert(""));
                    }
                }
            }
            Key::SelectAll => {
                if let Some(editor) = self.forms.controls.edit(self.doc, id) {
                    editor.select_all();
                    self.change.add(Change::PAINT);
                }
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown if area => {
                self.move_line(id, key, shift);
            }
            Key::Home | Key::End if area && !control => {
                let cursor = self.forms.controls.editor(id).map(|editor| editor.cursor());
                if let Some(line) = cursor.and_then(|at| self.line_at(id, at)) {
                    let mut at = line.start;
                    if key == Key::End {
                        at = line.end;
                        let text = self.forms.controls.text(self.doc, id);
                        // A line that goes on ends before its last sign.
                        if !matches!(text[at..].chars().next(), None | Some('\n')) {
                            let last = text[line].char_indices().next_back();
                            at -= last.map_or(0, |(_, sign)| sign.len_utf8());
                        }
                    }
                    self.go(id, |editor| editor.place(at, shift));
                }
            }
            Key::Left | Key::Right | Key::Home | Key::End => {
                self.go(id, |editor| editor.go(step, shift));
            }
            Key::Up | Key::Down => self.go(id, |editor| {
                let end = if key == Key::Up {
                    Step::Start
                } else {
                    Step::End
                };
                editor.go(end, shift);
            }),
            _ => {}
        }
    }

    fn go(&mut self, id: NodeId, go: impl FnOnce(&mut fang_forms::Editor)) {
        self.forms.goal = None;
        if let Some(editor) = self.forms.controls.edit(self.doc, id) {
            go(editor);
        }
        self.follow(id);
    }

    /// Moves the cursor of a text area up or down.
    fn move_line(&mut self, id: NodeId, key: Key, extend: bool) {
        let (Some(rect), Some(editor)) = (inside(self.layout, id), self.forms.controls.editor(id))
        else {
            return;
        };
        let cursor = editor.cursor();
        let view = self.view();
        let text = view.text(id);
        let lines = view.lines(id, &text, rect.width);
        let number = line_of(&lines, cursor);
        let goal = self
            .forms
            .goal
            .unwrap_or_else(|| text.width(lines[number].start..cursor));
        let page = (rect.height / view.row_height(id)).max(1.0) as usize;
        let to = match key {
            Key::Up => number.checked_sub(1),
            Key::Down => Some(number + 1),
            Key::PageUp => Some(number.saturating_sub(page)),
            _ => Some((number + page).min(lines.len() - 1)),
        };
        let at = match to.filter(|to| *to < lines.len()) {
            Some(to) => before_break(&lines, to, text.at(lines[to].clone(), goal), &text.text),
            None if key == Key::Up => 0,
            None => text.text.len(),
        };
        self.go(id, |editor| editor.place(at, extend));
        self.forms.goal = Some(goal);
    }

    // Lists.

    fn open(&mut self, select: NodeId) {
        let rows = popup::rows(self.doc, select);
        if rows.is_empty() {
            return;
        }
        let chosen = self.forms.controls.chosen(self.doc, select);
        let marked = rows
            .iter()
            .position(|row| row.option.is_some() && row.option == chosen.first().copied());
        let mut popup = Popup {
            select,
            rows,
            marked,
            top: 0,
        };
        popup.follow();
        self.forms.popup = Some(popup);
        self.forms.typed = None;
        self.change.add(Change::PAINT);
    }

    fn choose_row(&mut self, row: usize) {
        if let Some(popup) = self.forms.popup.take() {
            self.change.add(Change::PAINT);
            if let Some(option) = popup.rows.get(row).and_then(|row| row.option) {
                self.choose(popup.select, vec![option]);
            }
        }
    }

    fn choose(&mut self, select: NodeId, options: Vec<NodeId>) {
        self.edited(select, |desk| desk.forms.controls.choose(select, options));
        let options = fang_forms::options(self.doc, select);
        self.restyle(State::Checked, options);
    }

    fn popup_key(&mut self, key: Key, shift: bool) {
        let Some(popup) = &mut self.forms.popup else {
            return;
        };
        let forward = match key {
            Key::Down | Key::Right | Key::PageDown => true,
            Key::Up | Key::Left | Key::PageUp => false,
            Key::Home | Key::End => {
                popup.marked = popup::next(&popup.rows, None, key == Key::Home);
                popup.follow();
                return self.change.add(Change::PAINT);
            }
            Key::Enter | Key::Space | Key::Tab => {
                match popup.marked {
                    Some(row) => self.choose_row(row),
                    None => {
                        self.close();
                    }
                }
                if key == Key::Tab {
                    self.tab(!shift);
                }
                return;
            }
            Key::Escape => {
                self.close();
                return;
            }
            _ => return,
        };
        let steps = match key {
            Key::PageUp | Key::PageDown => popup.count().max(2) - 1,
            _ => 1,
        };
        for _ in 0..steps {
            if let Some(next) = popup::next(&popup.rows, popup.marked, forward) {
                popup.marked = Some(next);
            }
        }
        popup.follow();
        self.change.add(Change::PAINT);
    }

    /// Finds an option by its first letters.
    fn search(&mut self, text: &str) {
        let now = Instant::now();
        let mut typed = match self.forms.typed.take() {
            Some((typed, at)) if now - at < TYPING => typed,
            _ => String::new(),
        };
        // The same letter again goes on to the next option.
        let again = !typed.is_empty() && typed == text;
        if !again {
            typed.push_str(text);
        }
        let start = |marked: Option<usize>| {
            let marked = marked.unwrap_or(0);
            if again || typed.chars().count() == 1 {
                marked + 1
            } else {
                marked
            }
        };
        if let Some(popup) = &mut self.forms.popup {
            let found = popup::starting_with(&popup.rows, &typed, start(popup.marked));
            popup.marked = found.or(popup.marked);
            popup.follow();
            self.change.add(Change::PAINT);
        } else if let Some(select) = self.forms.focus {
            let rows = popup::rows(self.doc, select);
            let marked = self.current_row(select, &rows);
            let found = popup::starting_with(&rows, &typed, start(marked));
            if let Some(row) = found {
                self.choose_in(select, &rows, row);
            }
        }
        self.forms.typed = Some((typed, now));
    }

    fn current_row(&self, select: NodeId, rows: &[popup::Row]) -> Option<usize> {
        let chosen = self.forms.controls.chosen(self.doc, select);
        let last = chosen.last().copied()?;
        rows.iter().position(|row| row.option == Some(last))
    }

    /// Chooses the next option without opening the list.
    fn step(&mut self, select: NodeId, forward: bool) {
        let rows = popup::rows(self.doc, select);
        let from = self.current_row(select, &rows);
        if let Some(row) = popup::next(&rows, from, forward) {
            self.choose_in(select, &rows, row);
        }
    }

    fn step_to(&mut self, select: NodeId, first: bool) {
        let rows = popup::rows(self.doc, select);
        if let Some(row) = popup::next(&rows, None, first) {
            self.choose_in(select, &rows, row);
        }
    }

    fn choose_in(&mut self, select: NodeId, rows: &[popup::Row], row: usize) {
        if let Some(option) = rows[row].option {
            self.choose(select, vec![option]);
        }
        if is_list(self.doc, select)
            && let Some(rect) = inside(self.layout, select)
        {
            let height = self.view().row_height(select);
            let old = self.forms.scrolls.get(&select).copied().unwrap_or(0.0);
            let (from, end) = (row as f32 * height, rows.len() as f32 * height);
            let scroll = follow(old, from, from + height, rect.height, end);
            self.forms.scrolls.insert(select, scroll);
        }
    }

    /// A click in a list that is always open. Several options are chosen by clicking each.
    fn press_list(&mut self, select: NodeId, x: f32, y: f32, _: bool) {
        let Some(rect) = inside(self.layout, select) else {
            return;
        };
        let _ = x;
        let rows = popup::rows(self.doc, select);
        let scroll = self.forms.scrolls.get(&select).copied().unwrap_or(0.0);
        let y = y + self.look.scroll - rect.y + scroll;
        let row = rows.get((y / self.view().row_height(select)).max(0.0) as usize);
        let Some(option) = row.filter(|row| row.enabled).and_then(|row| row.option) else {
            return;
        };
        let mut chosen = vec![option];
        if has(self.doc, select, "multiple") {
            let old = self.forms.controls.chosen(self.doc, select);
            let all = fang_forms::options(self.doc, select).into_iter();
            // Without keys to hold, so that nobody loses a choice by accident.
            chosen = all
                .filter(|id| old.contains(id) != (*id == option))
                .collect();
        }
        self.choose(select, chosen);
    }

    // Sending.

    /// Enter in a field sends its form, like a click on its first button.
    fn implicit(&mut self, field: NodeId) {
        if let Some(form) = form_of(self.doc, field)
            && let Some(button) = Plan::implicit(self.doc, form)
        {
            match button {
                _ if !self.scripted => self.submit(form, button, (0, 0), false),
                Some(button) => self.deeds.extend([Deed::Enter, Deed::Click(button, false)]),
                None => self.deeds.extend([Deed::Enter, Deed::Submit(form)]),
            }
        }
    }

    fn submit(&mut self, form: NodeId, button: Option<NodeId>, at: (i32, i32), new_tab: bool) {
        if self.check_form(form, button) {
            self.send_form(form, button, at, new_tab);
        }
    }

    /// Whether everything that was entered is right. If not, the person sees what is wrong.
    pub fn check_form(&mut self, form: NodeId, button: Option<NodeId>) -> bool {
        if Plan::is_checked(self.doc, form, button)
            && let Some((field, fault)) = self.forms.controls.first_fault(self.doc, form)
            // Nobody can correct what is not visible. Then the server has to complain.
            && self.layout.links.iter().any(|(area, id)| *id == field && area.width > 0.0)
        {
            self.focus(Some(field), true);
            self.forms.bubble = Some((field, message(&fault)));
            self.change.add(Change::PAINT);
            self.reveal(field);
            return false;
        }
        true
    }

    pub fn send_form(
        &mut self,
        form: NodeId,
        button: Option<NodeId>,
        at: (i32, i32),
        new_tab: bool,
    ) {
        let plan = Plan::new(
            self.doc,
            &self.forms.controls,
            form,
            button,
            at,
            self.charset,
        );
        if plan.method == Method::Dialog {
            return;
        }
        let url = match &plan.action {
            Some(action) => match self.base.join(action) {
                Ok(url) => url,
                Err(_) => return,
            },
            None => self.url.clone(),
        };
        let submission = Submission {
            url: url.into(),
            post: plan.method == Method::Post,
            encoding: plan.encoding,
            entries: Some(plan.entries),
            new_tab: new_tab || plan.new_tab,
            secret: plan.secret,
            save: None,
        };
        if submission.fits() {
            self.send(submission);
        } else if let Some(near) = button.or(self.forms.focus) {
            self.forms.bubble = Some((near, strings().form_too_large.into()));
            self.change.add(Change::PAINT);
        }
    }

    fn send(&mut self, submission: Submission) {
        if submission.fits() {
            self.out.push(FromPage::Submit(submission));
        }
    }

    // For the browser process.

    /// What the browser process has to know to pass on the right keys.
    pub fn status(&self, pointer: Option<(f32, f32)>) -> Status {
        let focus = self.forms.focus;
        let wants = match focus.map(|id| (id, kind(self.doc, id))) {
            None => Wants::Nothing,
            _ if self.forms.popup.is_some() => Wants::Arrows,
            Some((_, Some(Kind::Select | Kind::Radio))) => Wants::Arrows,
            Some((_, Some(kind))) if kind.is_text() => Wants::Text,
            Some(_) => Wants::Press,
        };
        let mut status = Status {
            wants,
            open: self.forms.popup.is_some() || self.forms.bubble.is_some(),
            filled: self.forms.controls.is_filled(self.doc),
            ..Status::default()
        };
        let Some((x, y)) = pointer else { return status };
        if self.over_popup(x, y).is_some() {
            // The page behind a list stays where it is.
            (status.up, status.down) = (true, true);
            return status;
        }
        (status.up, status.down) = self.layout.can_scroll(x, y + self.look.scroll);
        if let Some(id) = hit(self.layout, x, y + self.look.scroll)
            && let Some(rect) = inside(self.layout, id)
        {
            status.text = kind(self.doc, id).is_some_and(Kind::is_text);
            let (content, room) = self.view().heights(id, rect);
            let scroll = self.forms.scrolls.get(&id).copied().unwrap_or(0.0);
            status.up |= scroll > 0.0;
            status.down |= scroll + room + 1.0 < content;
        }
        status.text |= hit(self.layout, x, y + self.look.scroll).is_none() && self.is_text((x, y));
        status
    }

    /// The link under the mouse, if nothing lies above it.
    pub fn link(&self, (x, y): (f32, f32)) -> Option<NodeId> {
        let link = hit(self.layout, x, y + self.look.scroll)?;
        let free = self.forms.popup.is_none() && named(self.doc, link, "a");
        free.then_some(link)
    }
}

/// Behind the last sign of a line that goes on, the cursor would already be on the next one.
fn before_break(lines: &[std::ops::Range<usize>], number: usize, at: usize, text: &str) -> usize {
    let line = &lines[number];
    if at == line.end && lines.get(number + 1).is_some_and(|next| next.start == at) {
        let last = text[line.clone()].char_indices().next_back();
        return last.map_or(at, |(last, _)| line.start + last);
    }
    at
}
