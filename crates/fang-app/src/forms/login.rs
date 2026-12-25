//! Forms for accounts: tells the browser process where one is and what was sent, and fills in
//! what the person has chosen. This process never asks for a password, and gets one only for
//! the form with the focus.

use super::input::Desk;
use super::{areas, can_edit, kind};
use fang_dom::NodeId;
use fang_forms::{Kind, LoginFields, members};
use fang_sandbox::forms::{Fill, Login, LoginField};

/// A place in the window that is far outside, but a number that messages may contain.
const FAR: f32 = 1e8;

impl Desk<'_> {
    /// The fields around the one with the focus, if that is one of them.
    fn login_fields(&self) -> Option<(NodeId, LoginFields)> {
        let focus = self.forms.focus?;
        if !matches!(kind(self.doc, focus), Some(Kind::Text(_))) || !can_edit(self.doc, focus) {
            return None;
        }
        let fields = LoginFields::around(self.doc, focus)?;
        fields.contains(focus).then_some((focus, fields))
    }

    pub(super) fn login_field(&self) -> Option<LoginField> {
        let (focus, fields) = self.login_fields()?;
        let area = areas(self.layout, focus).next()?;
        let sides = [
            area.x,
            area.y - self.look.scroll,
            area.width.max(0.0),
            area.height.max(0.0),
        ];
        let field = fields.new.first().copied().unwrap_or(focus);
        let longest = self.doc.element(field)?.attr("maxlength");
        Some(LoginField {
            area: sides.map(|side| side.clamp(-FAR, FAR)),
            new: fields.is_new(focus),
            password: fields.password.is_some() || !fields.new.is_empty(),
            longest: longest
                .and_then(|longest| longest.trim().parse().ok())
                .unwrap_or(u32::MAX),
        })
    }

    /// The account in a form that is being sent.
    pub(super) fn login(&self, form: NodeId) -> Option<Login> {
        let members = members(self.doc, form);
        let login = fang_forms::Login::sent(self.doc, &self.forms.controls, &members)?;
        Login::new(login.user, login.password, login.old)
    }

    /// Fills in an account. By now the focus can be somewhere else, and then nothing happens.
    pub(super) fn fill(&mut self, fill: Fill) {
        let Some((_, fields)) = self.login_fields() else {
            return;
        };
        let passwords = match fill.new {
            true => fields.new,
            false => fields.password.into_iter().collect(),
        };
        let user = fields.user.zip(fill.user);
        let passwords = passwords.into_iter().zip(std::iter::repeat(fill.password));
        let passwords = passwords.filter_map(|(field, text)| Some((field, text?)));
        for (field, text) in user.into_iter().chain(passwords) {
            if can_edit(self.doc, field) {
                self.change_text(field, |editor| {
                    editor.select_all();
                    editor.insert(&text.0);
                });
            }
        }
    }
}
