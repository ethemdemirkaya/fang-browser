//! What a form sends when it is sent.

use crate::controls::Controls;
use crate::encode::{Encoding, Entry, Value};
use crate::kind::{Kind, Text, attr, is, is_disabled, kind, members, squeezed};
use encoding_rs::Encoding as Charset;
use fang_dom::{Document, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    /// Only closes a `<dialog>`, sends nothing.
    Dialog,
}

/// Everything about sending a form once.
pub struct Plan {
    /// Where to, as the page wrote it. `None` is the address of the page itself.
    pub action: Option<String>,
    pub method: Method,
    pub encoding: Encoding,
    pub new_tab: bool,
    pub entries: Vec<Entry>,
    /// There is a password in the entries.
    pub secret: bool,
}

impl Plan {
    /// `button` is what was pressed, `at` the place inside it if it is a picture. `page` is the
    /// encoding of the document.
    pub fn new(
        doc: &Document,
        controls: &Controls,
        form: NodeId,
        button: Option<NodeId>,
        at: (i32, i32),
        page: &'static Charset,
    ) -> Self {
        // The button can say it differently.
        let said = |own: &str, name| {
            (button.and_then(|button| attr(doc, button, own)))
                .or_else(|| attr(doc, form, name))
                .map(str::trim)
                .filter(|value| !value.is_empty())
        };
        let method = said("formmethod", "method")
            .unwrap_or("")
            .to_ascii_lowercase();
        let method = match method.as_str() {
            "post" => Method::Post,
            "dialog" => Method::Dialog,
            _ => Method::Get,
        };
        let encoding = said("formenctype", "enctype")
            .unwrap_or("")
            .to_ascii_lowercase();
        let encoding = match (method, encoding.as_str()) {
            (Method::Post, "multipart/form-data") => Encoding::Multipart,
            (Method::Post, "text/plain") => Encoding::Plain,
            _ => Encoding::Url,
        };
        let target = said("formtarget", "target")
            .unwrap_or("_self")
            .to_ascii_lowercase();
        let wanted = attr(doc, form, "accept-charset").unwrap_or("");
        let charset = wanted
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .find_map(|label| Charset::for_label(label.as_bytes()))
            .unwrap_or(page)
            .output_encoding();
        let mut list = List {
            charset,
            entries: Vec::new(),
        };
        let mut secret = false;
        for id in members(doc, form) {
            secret |= list.add(doc, controls, id, button, at, encoding);
        }
        Self {
            action: said("formaction", "action").map(str::to_owned),
            method,
            encoding,
            new_tab: !matches!(target.as_str(), "_self" | "_parent" | "_top"),
            entries: list.entries,
            secret,
        }
    }

    /// Whether the fields have to be right before the form is sent.
    pub fn is_checked(doc: &Document, form: NodeId, button: Option<NodeId>) -> bool {
        attr(doc, form, "novalidate").is_none()
            && button.is_none_or(|button| attr(doc, button, "formnovalidate").is_none())
    }

    /// Enter was pressed in a field of the form: whether that sends it, and with which button.
    pub fn implicit(doc: &Document, form: NodeId) -> Option<Option<NodeId>> {
        let members = members(doc, form);
        let sends = |id: &&NodeId| kind(doc, **id).is_some_and(Kind::sends);
        if let Some(button) = members.iter().find(sends) {
            return (!is_disabled(doc, *button)).then_some(Some(*button));
        }
        let fields = members.iter().filter(|id| {
            let kind = kind(doc, **id);
            matches!(kind, Some(Kind::Text(_)))
        });
        (fields.count() <= 1).then_some(None)
    }
}

struct List {
    charset: &'static Charset,
    entries: Vec<Entry>,
}

impl List {
    /// Lines end with CR LF on the way. Signs that the encoding does not have become `&#1234;`.
    fn encoded(&self, text: &str) -> Vec<u8> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = text.replace('\n', "\r\n");
        self.charset.encode(&text).0.into_owned()
    }

    fn text(&mut self, name: &str, value: &str) {
        self.entries.push(Entry {
            name: self.encoded(name),
            value: Value::Text(self.encoded(value)),
        });
    }

    /// Adds what a control sends, and tells whether that is a password.
    fn add(
        &mut self,
        doc: &Document,
        controls: &Controls,
        id: NodeId,
        button: Option<NodeId>,
        at: (i32, i32),
        encoding: Encoding,
    ) -> bool {
        let Some(kind) = kind(doc, id) else {
            return false;
        };
        let pressed = button == Some(id);
        let suggested = || {
            let mut above = std::iter::successors(doc.parent(id), |id| doc.parent(*id));
            above.any(|id| is(doc, id, "datalist"))
        };
        if (kind.is_button() && !pressed) || is_disabled(doc, id) || suggested() {
            return false;
        }
        let name = attr(doc, id, "name").unwrap_or("");
        if kind == Kind::Image {
            let dot = if name.is_empty() { "" } else { "." };
            self.text(&format!("{name}{dot}x"), &at.0.to_string());
            self.text(&format!("{name}{dot}y"), &at.1.to_string());
            return false;
        }
        if name.is_empty() {
            return false;
        }
        let value = attr(doc, id, "value");
        match kind {
            Kind::Check | Kind::Radio => {
                if controls.is_checked(doc, id) {
                    self.text(name, value.unwrap_or("on"));
                }
            }
            Kind::Select => {
                for option in controls.chosen(doc, id) {
                    if is_disabled(doc, option) {
                        continue;
                    }
                    match attr(doc, option, "value") {
                        Some(value) => self.text(name, value),
                        None => self.text(name, &squeezed(&doc.text(option))),
                    }
                }
            }
            Kind::File if encoding == Encoding::Multipart => {
                let numbers = controls.files(id).iter().map(|file| file.number);
                let numbers: Vec<_> = if controls.files(id).is_empty() {
                    vec![0]
                } else {
                    numbers.collect()
                };
                let name = self.encoded(name);
                self.entries.extend(numbers.into_iter().map(|number| Entry {
                    name: name.clone(),
                    value: Value::File(number),
                }));
            }
            // Without parts, only the names can be sent.
            Kind::File if controls.files(id).is_empty() => self.text(name, ""),
            Kind::File => {
                for file in controls.files(id) {
                    self.text(name, &file.name);
                }
            }
            Kind::Hidden if name.eq_ignore_ascii_case("_charset_") => {
                self.text(name, self.charset.name());
            }
            Kind::Text(_) | Kind::Area => {
                let value = controls.value(doc, id);
                self.text(name, &value);
                return kind == Kind::Text(Text::Password) && !value.is_empty();
            }
            _ => self.text(name, value.unwrap_or("")),
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::File;
    use crate::encode::query;
    use encoding_rs::UTF_8;

    fn plan(html: &str, button: usize, set: impl Fn(&Document, &mut Controls)) -> Plan {
        let doc = fang_html::parse(html);
        let mut controls = Controls::default();
        set(&doc, &mut controls);
        let form = doc.find("form").unwrap();
        let mut buttons = doc.ids().filter(|id| {
            let kind = kind(&doc, *id);
            kind.is_some_and(Kind::sends)
        });
        let button = button.checked_sub(1).map(|at| buttons.nth(at).unwrap());
        Plan::new(&doc, &controls, form, button, (3, 4), UTF_8)
    }

    fn sent(html: &str, button: usize) -> String {
        query(&plan(html, button, |_, _| {}).entries)
    }

    #[test]
    fn collects_what_is_sent() {
        let html = "<form><input name=a value='1 2'><input value=nameless><input name=off disabled>\
            <input type=checkbox name=c><input type=checkbox name=d checked>\
            <input type=radio name=r value=1><input type=radio name=r value=2 checked>\
            <textarea name=t>x\ny</textarea><input type=hidden name=_charset_>\
            <select name=s><option>  b  c <option value=v selected></select>\
            <select name=m multiple><option selected>1<option selected disabled>2<option selected>3</select>\
            <datalist><input name=no></datalist><input type=file name=f>\
            <button name=go value=1>A</button><input type=submit name=go value=2>\
            <input type=image name=i><input type=image><input type=reset name=z value=z></form>";
        let fields = "a=1+2&d=on&r=2&t=x%0D%0Ay&_charset_=UTF-8&s=v&m=1&m=3&f=";
        assert_eq!(sent(html, 0), fields);
        assert_eq!(sent(html, 1), format!("{fields}&go=1"));
        assert_eq!(sent(html, 2), format!("{fields}&go=2"));
        assert_eq!(sent(html, 3), format!("{fields}&i.x=3&i.y=4"));
        assert_eq!(sent(html, 4), format!("{fields}&x=3&y=4"));
    }

    #[test]
    fn listens_to_the_button() {
        let html = "<form action=/a method=POST enctype=multipart/form-data target=_blank>\
            <button>1</button><button formaction=/b formmethod=get formtarget=_self>2</button>\
            <input type=file name=f></form>";
        let first = plan(html, 1, |_, _| {});
        assert_eq!(first.action.as_deref(), Some("/a"));
        assert!(first.method == Method::Post && first.encoding == Encoding::Multipart);
        assert!(first.new_tab && first.entries[0].value == Value::File(0));
        let second = plan(html, 2, |_, _| {});
        assert_eq!(second.action.as_deref(), Some("/b"));
        assert!(
            second.method == Method::Get && second.encoding == Encoding::Url && !second.new_tab
        );
    }

    #[test]
    fn sends_files_and_passwords() {
        let html = "<form method=post enctype=multipart/form-data><input type=file name=f>\
            <input type=password name=p>";
        let set = |doc: &Document, controls: &mut Controls| {
            let ids: Vec<_> = doc.ids().filter(|id| kind(doc, *id).is_some()).collect();
            let file = |number| File {
                number,
                name: "a".into(),
                size: 1,
            };
            controls.set_files(ids[0], vec![file(5), file(6)]);
            controls.edit(doc, ids[1]).unwrap().insert("geheim");
        };
        let plan = plan(html, 0, set);
        let values: Vec<_> = plan.entries.iter().map(|entry| &entry.value).collect();
        assert!(*values[0] == Value::File(5) && *values[1] == Value::File(6));
        assert!(plan.secret);
    }

    #[test]
    fn uses_the_encoding_of_the_form() {
        let html = "<form accept-charset='nonsense iso-8859-9'><input name=q value='ış€'>";
        assert_eq!(sent(html, 0), "q=%FD%FE%80");
        let html = "<form accept-charset=latin1><input name=q value='ı'>";
        assert_eq!(sent(html, 0), "q=%26%23305%3B");
        let html = "<form accept-charset=utf-16><input name=q value='ı'>";
        assert_eq!(sent(html, 0), "q=%C4%B1");
    }

    #[test]
    fn enter_sends() {
        let implicit = |html: &str| {
            let doc = fang_html::parse(html);
            let button = Plan::implicit(&doc, doc.find("form").unwrap());
            button.map(|button| button.map(|id| attr(&doc, id, "id").unwrap_or("").to_owned()))
        };
        assert_eq!(implicit("<form><input><input type=hidden>"), Some(None));
        assert_eq!(implicit("<form><input><input>"), None);
        let html = "<form><input><input><button type=button></button><button id=b></button>";
        assert_eq!(implicit(html), Some(Some("b".into())));
        assert_eq!(
            implicit("<form><input><button disabled></button><button>"),
            None
        );
    }
}
