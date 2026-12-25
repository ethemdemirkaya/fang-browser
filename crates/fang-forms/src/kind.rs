//! What the document says about controls: kinds, forms, labels and options.

use fang_dom::{Document, Element, Namespace, NodeId};

/// Kinds of one line text fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Text {
    Plain,
    Password,
    Email,
    Url,
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text(Text),
    /// `<textarea>`.
    Area,
    Check,
    Radio,
    Submit,
    Reset,
    /// Does nothing without scripts.
    Button,
    /// A picture that sends the form.
    Image,
    File,
    Hidden,
    Select,
}

impl Kind {
    pub fn of(element: &Element) -> Option<Self> {
        if element.namespace != Namespace::Html {
            return None;
        }
        let kind = element.attr("type").unwrap_or("").to_ascii_lowercase();
        Some(match &*element.name {
            "textarea" => Self::Area,
            "select" => Self::Select,
            "button" => match kind.as_str() {
                "reset" => Self::Reset,
                "button" => Self::Button,
                _ => Self::Submit,
            },
            "input" => match kind.as_str() {
                "password" => Self::Text(Text::Password),
                "email" => Self::Text(Text::Email),
                "url" => Self::Text(Text::Url),
                "number" => Self::Text(Text::Number),
                "checkbox" => Self::Check,
                "radio" => Self::Radio,
                "submit" => Self::Submit,
                "reset" => Self::Reset,
                "button" => Self::Button,
                "image" => Self::Image,
                "file" => Self::File,
                "hidden" => Self::Hidden,
                // Dates and colours are typed as text for now.
                _ => Self::Text(Text::Plain),
            },
            _ => return None,
        })
    }

    /// Text can be typed into it.
    pub fn is_text(self) -> bool {
        matches!(self, Self::Text(_) | Self::Area)
    }

    pub fn sends(self) -> bool {
        matches!(self, Self::Submit | Self::Image)
    }

    pub fn is_button(self) -> bool {
        matches!(
            self,
            Self::Submit | Self::Reset | Self::Button | Self::Image
        )
    }
}

pub(crate) fn kind(doc: &Document, id: NodeId) -> Option<Kind> {
    Kind::of(doc.element(id)?)
}

pub(crate) fn attr<'a>(doc: &'a Document, id: NodeId, name: &str) -> Option<&'a str> {
    doc.element(id)?.attr(name)
}

pub(crate) fn is(doc: &Document, id: NodeId, name: &str) -> bool {
    doc.element(id)
        .is_some_and(|element| &*element.name == name && element.namespace == Namespace::Html)
}

fn above(doc: &Document, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(doc.parent(id), |id| doc.parent(*id))
}

/// Walks through the document and tells the form of every control. A form that stands between
/// the rows of a table is left empty by the parser, but the controls after it belong to it.
fn owners(doc: &Document) -> impl Iterator<Item = (NodeId, Option<NodeId>)> + '_ {
    let mut loose = None;
    doc.subtree(doc.root()).filter_map(move |id| {
        if is(doc, id, "form") {
            let in_table = doc.parent(id).and_then(|parent| doc.element(parent));
            let in_table = in_table.is_some_and(|parent| {
                matches!(&*parent.name, "table" | "tbody" | "thead" | "tfoot" | "tr")
            });
            loose = (in_table && doc.first_child(id).is_none()).then_some(id);
        }
        kind(doc, id)?;
        let owner = match attr(doc, id, "form") {
            Some(name) => doc
                .subtree(doc.root())
                .find(|form| attr(doc, *form, "id") == Some(name))
                .filter(|form| is(doc, *form, "form")),
            None => above(doc, id).find(|id| is(doc, *id, "form")).or(loose),
        };
        Some((id, owner))
    })
}

/// The form that a control belongs to.
pub fn form_of(doc: &Document, control: NodeId) -> Option<NodeId> {
    owners(doc).find(|(id, _)| *id == control)?.1
}

/// The controls of a form in document order.
pub fn members(doc: &Document, form: NodeId) -> Vec<NodeId> {
    let own = owners(doc).filter(|(_, owner)| *owner == Some(form));
    own.map(|(id, _)| id).collect()
}

/// The controls that belong to the same form as this one, with it, in document order. Without a
/// form they are all that have none.
pub(crate) fn with_form(doc: &Document, control: NodeId) -> Vec<NodeId> {
    let form = form_of(doc, control);
    let own = owners(doc).filter(|(_, owner)| *owner == form);
    own.map(|(id, _)| id).collect()
}

/// Radio buttons of which only one can be chosen, with this one.
pub fn group(doc: &Document, radio: NodeId) -> Vec<NodeId> {
    let name = attr(doc, radio, "name").filter(|name| !name.is_empty());
    let Some(name) = name else {
        return vec![radio];
    };
    let form = form_of(doc, radio);
    owners(doc)
        .filter(|(id, owner)| {
            *owner == form
                && attr(doc, *id, "name") == Some(name)
                && kind(doc, *id) == Some(Kind::Radio)
        })
        .map(|(id, _)| id)
        .collect()
}

/// Whether a control or option cannot be used, by itself or because of what is around it.
pub fn is_disabled(doc: &Document, id: NodeId) -> bool {
    let has = |id| attr(doc, id, "disabled").is_some();
    if is(doc, id, "option") || is(doc, id, "optgroup") {
        return has(id)
            || (doc.parent(id)).is_some_and(|group| is(doc, group, "optgroup") && has(group));
    }
    if kind(doc, id).is_none() && !is(doc, id, "fieldset") {
        return false;
    }
    let mut inside = id;
    has(id)
        || above(doc, id).any(|parent| {
            let child = std::mem::replace(&mut inside, parent);
            // What stands in the title of a group can switch it on.
            let title = || doc.children(parent).find(|id| is(doc, *id, "legend"));
            is(doc, parent, "fieldset") && has(parent) && title() != Some(child)
        })
}

/// The control that a click on this `<label>` is for.
pub fn labelled(doc: &Document, label: NodeId) -> Option<NodeId> {
    let fits = |id: &NodeId| kind(doc, *id).is_some_and(|kind| kind != Kind::Hidden);
    match attr(doc, label, "for") {
        Some(name) => doc
            .subtree(doc.root())
            .find(|id| attr(doc, *id, "id") == Some(name))
            .filter(fits),
        None => doc.subtree(label).find(fits),
    }
}

/// The `<label>` around a node, or the node itself if it is one.
pub fn label_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    std::iter::once(id)
        .chain(above(doc, id))
        .find(|id| is(doc, *id, "label"))
}

/// The options of a `<select>`, also those in groups.
pub fn options(doc: &Document, select: NodeId) -> Vec<NodeId> {
    let all = doc.subtree(select);
    all.filter(|id| is(doc, *id, "option")).collect()
}

/// What an option is called.
pub fn option_text(doc: &Document, option: NodeId) -> String {
    match attr(doc, option, "label").filter(|label| !label.is_empty()) {
        Some(label) => label.to_owned(),
        None => squeezed(&doc.text(option)),
    }
}

pub(crate) fn squeezed(text: &str) -> String {
    let words: Vec<_> = text.split_ascii_whitespace().collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_id(doc: &Document, name: &str) -> NodeId {
        let mut ids = doc.ids();
        ids.find(|id| attr(doc, *id, "id") == Some(name)).unwrap()
    }

    #[test]
    fn finds_the_form_of_a_control() {
        let doc = fang_html::parse(
            "<form id=a><p><input id=in></form><input id=out><input id=far form=b>\
             <form id=b></form><input id=wrong form=out>\
             <table><form id=c><tr><td><input id=cell></form></table>",
        );
        let form = |name| form_of(&doc, by_id(&doc, name));
        assert_eq!(form("in"), Some(by_id(&doc, "a")));
        assert_eq!(form("far"), Some(by_id(&doc, "b")));
        assert_eq!((form("out"), form("wrong")), (None, None));
        assert_eq!(form("cell"), Some(by_id(&doc, "c")));
        assert_eq!(members(&doc, by_id(&doc, "a")), [by_id(&doc, "in")]);
    }

    #[test]
    fn knows_what_is_disabled() {
        let doc = fang_html::parse(
            "<fieldset disabled><legend><input id=title></legend><legend><input id=second></legend>\
             <div><select id=in><option></select></div></fieldset>\
             <select id=free><optgroup disabled><option id=o></optgroup></select>\
             <button disabled id=own></button><p disabled id=p>",
        );
        let found = |name| is_disabled(&doc, by_id(&doc, name));
        assert!(!found("title") && found("second") && found("in"));
        assert!(!found("free") && found("o") && found("own") && !found("p"));
    }

    #[test]
    fn follows_labels() {
        let doc = fang_html::parse(
            "<label id=a for=x>A</label><label id=b>B <b id=t>b</b><input type=hidden>\
             <input id=y></label><input id=x><label id=c for=t></label>",
        );
        let target = |name| labelled(&doc, by_id(&doc, name));
        assert_eq!(target("a"), Some(by_id(&doc, "x")));
        assert_eq!((target("b"), target("c")), (Some(by_id(&doc, "y")), None));
        assert_eq!(label_of(&doc, by_id(&doc, "t")), Some(by_id(&doc, "b")));
        assert_eq!(label_of(&doc, by_id(&doc, "x")), None);
    }
}
