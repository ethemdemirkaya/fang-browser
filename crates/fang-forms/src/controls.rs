//! What the person did with the controls of a page.

use crate::check::number;
use crate::edit::{Editor, clean};
use crate::kind::{Kind, Text, attr, group, is, is_disabled, kind, members, options};
use fang_dom::{Document, NodeId};
use std::borrow::Cow;
use std::collections::HashMap;

/// A file that the person chose. The page never learns where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// The browser process knows the file by this number.
    pub number: u32,
    pub name: String,
    pub size: u64,
}

/// Only what is different from the document. No `Debug`, because it can hold passwords.
#[derive(Default)]
struct State {
    text: Option<Editor>,
    checked: Option<bool>,
    chosen: Option<Vec<NodeId>>,
    files: Vec<File>,
    /// What a script says is wrong with it.
    message: String,
}

/// The state of all controls of a document. Controls that were never touched take no memory.
#[derive(Default)]
pub struct Controls(HashMap<NodeId, State>);

impl Controls {
    /// The text of a text field, or else the `value` of the document.
    pub fn text<'a>(&'a self, doc: &'a Document, id: NodeId) -> Cow<'a, str> {
        match self.0.get(&id).and_then(|state| state.text.as_ref()) {
            Some(editor) => editor.text().into(),
            None => Self::written(doc, id),
        }
    }

    /// The text that a field starts with.
    fn written(doc: &Document, id: NodeId) -> Cow<'_, str> {
        if is(doc, id, "textarea") {
            // The parser has already removed the line break after the tag.
            return clean(&doc.text(id), true).into();
        }
        let value = attr(doc, id, "value").unwrap_or("");
        let value = match kind(doc, id) {
            Some(Kind::Text(Text::Email | Text::Url)) => value.trim(),
            Some(Kind::Text(Text::Number)) if number(value).is_none() => "",
            _ => value,
        };
        if value.contains(char::is_control) {
            clean(value, false).into()
        } else {
            value.into()
        }
    }

    /// The text of a field like it is sent, without what does not belong to its kind.
    pub fn value<'a>(&'a self, doc: &'a Document, id: NodeId) -> Cow<'a, str> {
        let text = self.text(doc, id);
        match kind(doc, id) {
            Some(Kind::Text(Text::Number)) => match number(&text) {
                // In many countries people write a comma.
                Some(_) => text.trim().replace(',', ".").into(),
                None => "".into(),
            },
            Some(Kind::Text(Text::Email | Text::Url)) => text.trim().to_owned().into(),
            _ => text,
        }
    }

    pub fn editor(&self, id: NodeId) -> Option<&Editor> {
        self.0.get(&id)?.text.as_ref()
    }

    /// The text of a field, to change it. `None` for other elements.
    pub fn edit(&mut self, doc: &Document, id: NodeId) -> Option<&mut Editor> {
        let kind = kind(doc, id).filter(|kind| kind.is_text())?;
        let editor = &mut self.0.entry(id).or_default().text;
        Some(editor.get_or_insert_with(|| {
            let max = attr(doc, id, "maxlength").and_then(|max| max.trim().parse().ok());
            Editor::new(&Self::written(doc, id), kind == Kind::Area, max)
        }))
    }

    /// Puts other text into a field, as a script does it. The cursor goes to the end.
    pub fn set_text(&mut self, doc: &Document, id: NodeId, text: &str) {
        let Some(kind) = kind(doc, id).filter(|kind| kind.is_text()) else {
            return;
        };
        let max = attr(doc, id, "maxlength").and_then(|max| max.trim().parse().ok());
        let text = clean(text, kind == Kind::Area);
        let editor = Editor::new(&text, kind == Kind::Area, max);
        self.0.entry(id).or_default().text = Some(editor);
    }

    /// What a script says is wrong with a control. Nothing if it is empty.
    pub fn message(&self, id: NodeId) -> &str {
        self.0.get(&id).map_or("", |state| &state.message)
    }

    pub fn set_message(&mut self, id: NodeId, message: String) {
        self.0.entry(id).or_default().message = message;
    }

    /// Forgets controls that do not exist any more.
    pub fn prune(&mut self, doc: &Document) {
        self.0.retain(|id, state| {
            if let Some(chosen) = &mut state.chosen {
                chosen.retain(|id| doc.contains(*id));
            }
            doc.contains(*id)
        });
    }

    pub fn is_checked(&self, doc: &Document, id: NodeId) -> bool {
        if let Some(checked) = self.0.get(&id).and_then(|state| state.checked) {
            return checked;
        }
        attr(doc, id, "checked").is_some()
            && (kind(doc, id) != Some(Kind::Radio)
                || group(doc, id)
                    .into_iter()
                    .rfind(|other| attr(doc, *other, "checked").is_some())
                    == Some(id))
    }

    /// Checks a radio button, or changes a check box to `checked`.
    pub fn set_checked(&mut self, doc: &Document, id: NodeId, checked: bool) {
        if kind(doc, id) == Some(Kind::Radio) {
            for other in group(doc, id) {
                self.0.entry(other).or_default().checked = Some(false);
            }
        }
        self.0.entry(id).or_default().checked = Some(checked);
    }

    /// The radio button before or after this one that can be used. It goes round.
    pub fn next_radio(&self, doc: &Document, id: NodeId, forward: bool) -> Option<NodeId> {
        let mut all = group(doc, id);
        if !forward {
            all.reverse();
        }
        let at = all.iter().position(|other| *other == id)?;
        let (before, after) = all.split_at(at);
        let mut others = after[1..].iter().chain(before);
        others.find(|id| !is_disabled(doc, **id)).copied()
    }

    /// Whether another button of this radio button's group is the one that Tab goes to.
    pub fn is_skipped(&self, doc: &Document, id: NodeId) -> bool {
        kind(doc, id) == Some(Kind::Radio)
            && !self.is_checked(doc, id)
            && (group(doc, id).into_iter()).any(|other| self.is_checked(doc, other))
    }

    /// The chosen options of a `<select>`.
    pub fn chosen(&self, doc: &Document, select: NodeId) -> Vec<NodeId> {
        if let Some(chosen) = self.0.get(&select).and_then(|state| state.chosen.as_ref()) {
            return chosen.clone();
        }
        let all = options(doc, select);
        let marked = |id: &&NodeId| attr(doc, **id, "selected").is_some();
        if attr(doc, select, "multiple").is_some() {
            return all.iter().filter(marked).copied().collect();
        }
        let size = attr(doc, select, "size").and_then(|size| size.trim().parse::<u32>().ok());
        let first = || {
            // A closed list always shows something.
            let closed = size.is_none_or(|size| size <= 1);
            all.iter().find(|id| closed && !is_disabled(doc, **id))
        };
        let found = all.iter().rfind(marked).or_else(first);
        found.copied().into_iter().collect()
    }

    pub fn choose(&mut self, select: NodeId, options: Vec<NodeId>) {
        self.0.entry(select).or_default().chosen = Some(options);
    }

    pub fn files(&self, id: NodeId) -> &[File] {
        self.0.get(&id).map_or(&[], |state| &state.files)
    }

    pub fn set_files(&mut self, id: NodeId, files: Vec<File>) {
        self.0.entry(id).or_default().files = files;
    }

    /// Whether something was entered that would be lost with the page.
    pub fn is_filled(&self, doc: &Document) -> bool {
        self.0.iter().any(|(id, state)| {
            let text = state.text.as_ref();
            state.checked.is_some()
                || state.chosen.is_some()
                || !state.files.is_empty()
                || text.is_some_and(|editor| editor.text() != Self::written(doc, *id))
        })
    }

    /// Puts all controls of a form back to what the document says.
    pub fn reset(&mut self, doc: &Document, form: NodeId) {
        for id in members(doc, form) {
            self.0.remove(&id);
        }
    }

    /// Takes over what the person did while less of the page was there. Returns the new names
    /// of the nodes. `new` begins like `old`.
    pub fn carry(&mut self, old: &Document, new: &Document) -> HashMap<NodeId, NodeId> {
        let list = |doc: &Document| -> Vec<(NodeId, Option<Kind>)> {
            let ids = doc.subtree(doc.root());
            ids.filter(|id| {
                let named = |name| is(doc, *id, name);
                kind(doc, *id).is_some() || named("option") || named("a") || named("summary")
            })
            .map(|id| (id, kind(doc, id)))
            .collect()
        };
        let pairs = list(old).into_iter().zip(list(new));
        let same = |((from, kind), (to, new_kind)): &((NodeId, Option<Kind>), _)| {
            let name = attr(old, *from, "name");
            kind == new_kind && name == attr(new, *to, "name")
        };
        let names: HashMap<NodeId, NodeId> = pairs
            .take_while(same)
            .map(|((from, _), (to, _))| (from, to))
            .collect();
        for (id, mut state) in std::mem::take(&mut self.0) {
            let Some(id) = names.get(&id) else { continue };
            for option in state.chosen.iter_mut().flatten() {
                *option = names.get(option).copied().unwrap_or(*option);
            }
            self.0.insert(*id, state);
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(doc: &Document) -> Vec<NodeId> {
        doc.ids().filter(|id| kind(doc, *id).is_some()).collect()
    }

    #[test]
    fn starts_with_the_document() {
        let doc = fang_html::parse(
            "<input value='a\nb'><textarea>\nx\r\ny</textarea><input type=number value=abc>\
             <input type=email value=' a@b '>",
        );
        let state = Controls::default();
        let text: Vec<_> = (all(&doc).iter())
            .map(|id| state.text(&doc, *id).into_owned())
            .collect();
        assert_eq!(text, ["ab", "x\ny", "", "a@b"]);
    }

    #[test]
    fn checks_one_of_a_group() {
        let doc = fang_html::parse(
            "<form><input type=radio name=a checked><input type=radio name=a checked>\
             <input type=radio name=b disabled><input type=radio name=b></form>\
             <input type=radio name=a checked><input type=radio checked><input type=radio checked>",
        );
        let ids = all(&doc);
        let mut state = Controls::default();
        let checked = |state: &Controls| -> String {
            let each = ids.iter().map(|id| state.is_checked(&doc, *id));
            each.map(|on| if on { '1' } else { '0' }).collect()
        };
        assert_eq!(checked(&state), "0100111");
        state.set_checked(&doc, ids[0], true);
        assert_eq!(checked(&state), "1000111");
        assert_eq!(state.next_radio(&doc, ids[1], true), Some(ids[0]));
        assert_eq!(state.next_radio(&doc, ids[3], false), None);
        assert!(state.is_skipped(&doc, ids[1]) && !state.is_skipped(&doc, ids[3]));
        state.reset(&doc, doc.find("form").unwrap());
        assert_eq!(checked(&state), "0100111");
    }

    #[test]
    fn takes_text_and_messages_from_scripts() {
        let mut doc = fang_html::parse("<input value=a required>");
        let id = all(&doc)[0];
        let mut state = Controls::default();
        state.set_text(&doc, id, "x\ny");
        assert_eq!(state.text(&doc, id), "xy");
        state.set_text(&doc, id, "");
        assert_eq!(state.fault(&doc, id), Some(crate::Fault::Missing));
        state.set_text(&doc, id, "1");
        state.set_message(id, "no".into());
        assert_eq!(
            state.fault(&doc, id),
            Some(crate::Fault::Custom("no".into()))
        );
        state.set_message(id, String::new());
        assert_eq!(state.fault(&doc, id), None);
        doc.remove(id);
        state.prune(&doc);
        assert!(state.0.is_empty());
    }

    #[test]
    fn chooses_options() {
        let chosen = |html: &str| {
            let doc = fang_html::parse(html);
            let select = all(&doc)[0];
            let list = Controls::default().chosen(&doc, select);
            let text: Vec<_> = list.iter().map(|id| doc.text(*id)).collect();
            text.join(",")
        };
        assert_eq!(chosen("<select><option disabled>a<option>b<option>c"), "b");
        assert_eq!(chosen("<select><option selected>a<option selected>b"), "b");
        let many = "<select multiple><option selected>a<option selected>b";
        assert_eq!(chosen(many), "a,b");
        assert_eq!(chosen("<select size=3><option>a<option>b"), "");
    }

    #[test]
    fn stays_while_the_page_grows() {
        let old = fang_html::parse("<input name=a><select><option>1<option>2</select><input>");
        let new = fang_html::parse(
            "<input name=a><select><option>1<option>2</select><input name=late><input>",
        );
        let (before, after) = (all(&old), all(&new));
        let mut state = Controls::default();
        state.edit(&old, before[0]).unwrap().insert("ışık");
        state.edit(&old, before[2]).unwrap().insert("lost");
        state.choose(before[1], vec![options(&old, before[1])[1]]);
        let names = state.carry(&old, &new);
        assert_eq!(names[&before[0]], after[0]);
        assert_eq!(state.text(&new, after[0]), "ışık");
        assert_eq!(state.chosen(&new, after[1]), [options(&new, after[1])[1]]);
        assert_eq!(state.text(&new, after[2]), "");
    }
}
