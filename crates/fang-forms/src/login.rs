//! Which fields of a page are a user name and a password. This only reads the document: what
//! may be filled in is decided by the browser process.

use crate::controls::Controls;
use crate::kind::{Kind, Text, attr, is_disabled, kind, with_form};
use fang_dom::{Document, NodeId};

/// The fields of one form that belong to an account.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoginFields {
    pub user: Option<NodeId>,
    /// For the password that the site knows already.
    pub password: Option<NodeId>,
    /// For a new one, which most sites want twice.
    pub new: Vec<NodeId>,
}

/// What a form says about an account when it is sent.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub password: String,
    /// The password before, if it was asked for too.
    pub old: String,
}

/// What `autocomplete` says about a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hint {
    None,
    User,
    Password,
    New,
    /// For something else, such as a code or a card.
    Other,
}

fn hint(doc: &Document, id: NodeId) -> Hint {
    let said = attr(doc, id, "autocomplete").unwrap_or("");
    let said = said.to_ascii_lowercase();
    let words = said.split_ascii_whitespace();
    // "section-..." and "webauthn" stand beside the word that matters.
    let mut found = words.filter_map(|word| match word {
        "username" => Some(Hint::User),
        "current-password" => Some(Hint::Password),
        "new-password" => Some(Hint::New),
        "one-time-code" => Some(Hint::Other),
        word if word.starts_with("cc-") => Some(Hint::Other),
        _ => None,
    });
    found.next().unwrap_or(Hint::None)
}

impl LoginFields {
    /// The fields in the form of `near`. `None` if they have nothing to do with an account.
    pub fn around(doc: &Document, near: NodeId) -> Option<Self> {
        let all = with_form(doc, near);
        Self::among(doc, &all)
    }

    /// `controls` are those of one form, in document order.
    pub fn among(doc: &Document, controls: &[NodeId]) -> Option<Self> {
        let fields = controls.iter().copied();
        let fields = fields.filter(|id| !is_disabled(doc, *id));
        let fields: Vec<_> = fields
            .filter_map(|id| match kind(doc, id)? {
                Kind::Text(text) => Some((id, text, hint(doc, id))),
                _ => None,
            })
            .filter(|(.., hint)| *hint != Hint::Other)
            .collect();
        let secrets: Vec<_> = fields
            .iter()
            .filter(|(_, text, _)| *text == Text::Password)
            .collect();
        let mut found = Self {
            user: user(&fields),
            ..Self::default()
        };
        if secrets.is_empty() {
            // Some sites ask for the name first. Only their own word counts here, because every
            // search field would look the same.
            let said = fields.iter().any(|(.., hint)| *hint == Hint::User);
            return said.then_some(found);
        }
        let hinted = secrets.iter().any(|(.., hint)| *hint != Hint::None);
        for (at, (id, _, hint)) in secrets.iter().enumerate() {
            let is_new = match hint {
                Hint::New => true,
                Hint::Password => false,
                // Next to one that is said to be new, this is its repetition.
                _ if hinted => !found.new.is_empty(),
                // Two of them create an account, or replace a password if there is no name.
                _ => match secrets.len() {
                    1 => false,
                    2 => at == 1 || found.user.is_some(),
                    _ => at > 0,
                },
            };
            if is_new {
                found.new.push(*id);
            } else if found.password.is_none() {
                found.password = Some(*id);
            }
        }
        Some(found)
    }

    /// Whether this field is for a new password.
    pub fn is_new(&self, field: NodeId) -> bool {
        self.new.contains(&field)
    }

    pub fn contains(&self, field: NodeId) -> bool {
        self.is_new(field) || [self.user, self.password].contains(&Some(field))
    }
}

/// The field with the user name: the one that says so, or else the last one before the first
/// password.
fn user(fields: &[(NodeId, Text, Hint)]) -> Option<NodeId> {
    let said = fields.iter().find(|(.., hint)| *hint == Hint::User);
    let before = fields
        .iter()
        .take_while(|(_, text, _)| *text != Text::Password);
    let named = before.filter(|(_, text, _)| matches!(text, Text::Plain | Text::Email));
    said.or_else(|| named.last()).map(|(id, ..)| *id)
}

impl Login {
    /// What is in the fields of a form. `None` without a password.
    pub fn sent(doc: &Document, controls: &Controls, members: &[NodeId]) -> Option<Self> {
        let fields = LoginFields::among(doc, members)?;
        let text =
            |id: Option<NodeId>| id.map_or(String::new(), |id| controls.text(doc, id).into_owned());
        let (mut old, first) = (text(fields.password), text(fields.new.first().copied()));
        let mut password = first;
        // Without a word from the page, two passwords that are the same are a new one, and two
        // different ones an old and a new one.
        if let [a, b] = fields.new[..]
            && fields.password.is_none()
            && text(Some(a)) != text(Some(b))
        {
            old = password;
            password = text(Some(b));
        }
        if password.is_empty() {
            password = std::mem::take(&mut old);
        }
        if old == password {
            old.clear();
        }
        (!password.is_empty()).then(|| Self {
            user: text(fields.user).trim().to_owned(),
            password,
            old,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `id`s of user, password and new passwords around the element `near`.
    fn found(html: &str) -> Option<String> {
        let doc = fang_html::parse(html);
        let name = |id: NodeId| attr(&doc, id, "id").unwrap_or("?").to_owned();
        let near = doc.ids().find(|id| attr(&doc, *id, "near").is_some())?;
        let fields = LoginFields::around(&doc, near)?;
        let one = |id: Option<NodeId>| id.map_or("-".into(), name);
        let new: Vec<_> = fields.new.iter().map(|id| name(*id)).collect();
        let (user, password) = (one(fields.user), one(fields.password));
        Some(format!("{user} {password} {}", new.join(",")))
    }

    #[test]
    fn finds_the_fields_of_an_account() {
        for (html, expected) in [
            ("<input id=u><input id=p type=password near>", "u p "),
            (
                "<form><input id=q></form><form><input id=a><input id=u type=email>\
                 <input type=hidden id=h><input type=checkbox><input id=p type=password near></form>",
                "u p ",
            ),
            // What the page says counts more than the place.
            (
                "<input id=u autocomplete='section-a USERNAME webauthn'><input id=x>\
                 <input id=p type=password near autocomplete=current-password>",
                "u p ",
            ),
            // A new account.
            (
                "<input id=u><input id=a type=password near><input id=b type=password>",
                "u - a,b",
            ),
            (
                "<input id=u><input id=a type=password near autocomplete=new-password>",
                "u - a",
            ),
            // Another password.
            (
                "<input id=a type=password near><input id=b type=password>",
                "- a b",
            ),
            (
                "<input id=a type=password near><input id=b type=password><input id=c type=password>",
                "- a b,c",
            ),
            (
                "<input id=a type=password near autocomplete=current-password>\
                 <input id=b type=password autocomplete=new-password><input id=c type=password>",
                "- a b,c",
            ),
            // The name comes first, and the password on the next page.
            ("<input id=u near autocomplete=username>", "u - "),
            // A code is no password.
            (
                "<input id=u><input id=p type=password near>\
                 <input id=c type=password autocomplete=one-time-code>",
                "u p ",
            ),
        ] {
            assert_eq!(found(html).as_deref(), Some(expected), "{html}");
        }
    }

    #[test]
    fn other_forms_have_nothing_to_do_with_accounts() {
        for html in [
            "<input near>",
            "<form><input near></form><form><input type=password></form>",
            "<input near type=email><textarea></textarea>",
            "<input near><input type=password disabled>",
            "<input near><input type=password autocomplete=cc-csc>",
        ] {
            assert_eq!(found(html), None, "{html}");
        }
    }

    #[test]
    fn tells_what_is_sent() {
        let sent = |html: &str| {
            let doc = fang_html::parse(html);
            let all: Vec<_> = doc.ids().collect();
            let login = Login::sent(&doc, &Controls::default(), &all)?;
            Some(format!("{}|{}|{}", login.user, login.password, login.old))
        };
        let field = |kind: &str, value: &str| format!("<input type={kind} value='{value}'>");
        let (user, one, two) = (
            field("text", " ayse "),
            field("password", "1"),
            field("password", "2"),
        );
        let check = |parts: &[&String], expected: Option<&str>| {
            let html: String = parts.iter().map(|part| part.as_str()).collect();
            assert_eq!(sent(&html).as_deref(), expected, "{html}");
        };
        check(&[&user, &one], Some("ayse|1|"));
        check(&[&user, &one, &one], Some("ayse|1|"));
        check(&[&user, &one, &two], Some("ayse|2|1"));
        check(&[&one, &two], Some("|2|1"));
        check(&[&one, &two, &two], Some("|2|1"));
        check(&[&user, &field("password", "")], None);
        check(&[&user], None);
    }
}
