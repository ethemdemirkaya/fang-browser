//! Whether what was entered is allowed.

use crate::controls::Controls;
use crate::kind::{Kind, Text, attr, is_disabled, kind, members};
use fang_dom::{Document, NodeId};
use regex::RegexBuilder;

/// What is wrong with a control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    Missing,
    /// This box has to be checked.
    Unchecked,
    /// Nothing is chosen.
    Unchosen,
    Email,
    Url,
    Number,
    /// The smallest number that is allowed.
    Small(String),
    Large(String),
    Step,
    /// It must have at least this many letters.
    Short(usize),
    /// Does not fit the `pattern`, with what the page says about that.
    Pattern(String),
    /// A script says so, in these words.
    Custom(String),
}

/// A number as HTML knows them, or with a comma.
pub(crate) fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    let known = |c: char| c.is_ascii_digit() || matches!(c, '.' | ',' | '-' | '+' | 'e' | 'E');
    if text.starts_with('+') || !text.chars().all(known) {
        return None;
    }
    let number: f64 = text.replacen(',', ".", 1).parse().ok()?;
    number.is_finite().then_some(number)
}

fn is_email(text: &str) -> bool {
    let Some((name, host)) = text.split_once('@') else {
        return false;
    };
    let in_name =
        |c: char| c.is_ascii_alphanumeric() || ".!#$%&'*+/=?^_`{|}~-".contains(c) || !c.is_ascii();
    let part = |part: &str| {
        !part.is_empty()
            && part.len() <= 63
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    !name.is_empty() && name.chars().all(in_name) && host.split('.').all(part)
}

fn is_url(text: &str) -> bool {
    let scheme = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
    text.split_once(':').is_some_and(|(name, rest)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name.chars().all(scheme)
            && !rest.trim_start_matches('/').is_empty()
            && !text.contains(char::is_whitespace)
    })
}

/// Whether the whole text fits. A pattern that cannot be read, for example because it looks
/// ahead, allows everything; the server has to check anyway.
fn fits(pattern: &str, text: &str) -> bool {
    let mut own = String::with_capacity(pattern.len() + 8);
    let mut signs = pattern.chars();
    while let Some(sign) = signs.next() {
        if sign != '\\' {
            own.push(sign);
            continue;
        }
        // In scripts these mean plain ASCII.
        match signs.next() {
            Some('d') => own.push_str("[0-9]"),
            Some('D') => own.push_str("[^0-9]"),
            Some('w') => own.push_str("[0-9A-Za-z_]"),
            Some('W') => own.push_str("[^0-9A-Za-z_]"),
            Some(other) => own.extend(['\\', other]),
            None => own.push('\\'),
        }
    }
    RegexBuilder::new(&format!("^(?:{own})$"))
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .nest_limit(50)
        .build()
        .map_or(true, |regex| regex.is_match(text))
}

impl Controls {
    /// Whether this control is looked at before sending.
    fn counts(&self, doc: &Document, id: NodeId) -> bool {
        let Some(kind) = kind(doc, id) else {
            return false;
        };
        kind != Kind::Hidden
            && !kind.is_button()
            && !(kind.is_text() && attr(doc, id, "readonly").is_some())
            && !is_disabled(doc, id)
    }

    /// What is wrong with a control, or `None` if it can be sent.
    pub fn fault(&self, doc: &Document, id: NodeId) -> Option<Fault> {
        if !self.counts(doc, id) {
            return None;
        }
        let message = self.message(id);
        if !message.is_empty() {
            return Some(Fault::Custom(message.chars().take(500).collect()));
        }
        let kind = kind(doc, id)?;
        let required = attr(doc, id, "required").is_some();
        match kind {
            Kind::Check => {
                return (required && !self.is_checked(doc, id)).then_some(Fault::Unchecked);
            }
            Kind::Radio => {
                let group = crate::kind::group(doc, id);
                let needed = || {
                    let mut group = group.iter();
                    group.any(|id| attr(doc, *id, "required").is_some())
                };
                let missing = needed() && !group.iter().any(|id| self.is_checked(doc, *id));
                return missing.then_some(Fault::Unchosen);
            }
            Kind::File => {
                return (required && self.files(id).is_empty()).then_some(Fault::Unchosen);
            }
            Kind::Select => {
                // An option with an empty value stands for "please choose".
                let empty = |id: &NodeId| match attr(doc, *id, "value") {
                    Some(value) => value.is_empty(),
                    None => doc.text(*id).trim().is_empty(),
                };
                let missing = required && self.chosen(doc, id).iter().all(empty);
                return missing.then_some(Fault::Unchosen);
            }
            _ => {}
        }
        let text = self.text(doc, id);
        let value = self.value(doc, id);
        if kind == Kind::Text(Text::Number) && value.is_empty() && !text.trim().is_empty() {
            return Some(Fault::Number);
        }
        if value.is_empty() {
            return required.then_some(Fault::Missing);
        }
        let many = attr(doc, id, "multiple").is_some();
        match kind {
            Kind::Text(Text::Email) if many => {
                if !value.split(',').all(|part| is_email(part.trim())) {
                    return Some(Fault::Email);
                }
            }
            Kind::Text(Text::Email) if !is_email(&value) => return Some(Fault::Email),
            Kind::Text(Text::Url) if !is_url(&value) => return Some(Fault::Url),
            Kind::Text(Text::Number) => return self.number_fault(doc, id, number(&value)?),
            _ => {}
        }
        // What the page wrote itself may be too short.
        if self.editor(id).is_some()
            && let Some(min) = attr(doc, id, "minlength").and_then(|min| min.trim().parse().ok())
            && value.encode_utf16().count() < min
        {
            return Some(Fault::Short(min));
        }
        if let Some(pattern) = attr(doc, id, "pattern")
            && kind != Kind::Area
            && !fits(pattern, &value)
        {
            let title = attr(doc, id, "title").unwrap_or("").trim();
            return Some(Fault::Pattern(title.chars().take(200).collect()));
        }
        None
    }

    fn number_fault(&self, doc: &Document, id: NodeId, value: f64) -> Option<Fault> {
        let limit = |name| attr(doc, id, name).and_then(number);
        let (min, max) = (limit("min"), limit("max"));
        if let Some(min) = min.filter(|min| value < *min) {
            return Some(Fault::Small(min.to_string()));
        }
        if let Some(max) = max.filter(|max| value > *max) {
            return Some(Fault::Large(max.to_string()));
        }
        let step = attr(doc, id, "step").unwrap_or("").trim();
        if step.eq_ignore_ascii_case("any") {
            return None;
        }
        let step = number(step).filter(|step| *step > 0.0).unwrap_or(1.0);
        let steps = (value - min.or_else(|| limit("value")).unwrap_or(0.0)) / step;
        let near = (steps - steps.round()).abs() < 1e-6 * steps.abs().max(1.0);
        (!near).then_some(Fault::Step)
    }

    /// The first control of a form that cannot be sent like this.
    pub fn first_fault(&self, doc: &Document, form: NodeId) -> Option<(NodeId, Fault)> {
        let mut all = members(doc, form).into_iter();
        all.find_map(|id| Some((id, self.fault(doc, id)?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fault(html: &str, typed: &str) -> Option<Fault> {
        let doc = fang_html::parse(html);
        let id = doc.ids().find(|id| kind(&doc, *id).is_some()).unwrap();
        let mut controls = Controls::default();
        if !typed.is_empty() {
            controls.edit(&doc, id).unwrap().insert(typed);
        }
        controls.fault(&doc, id)
    }

    #[test]
    fn wants_what_is_required() {
        assert_eq!(fault("<input required>", ""), Some(Fault::Missing));
        assert_eq!(fault("<input required>", " "), None);
        assert_eq!(fault("<input required disabled>", ""), None);
        assert_eq!(fault("<input required readonly>", ""), None);
        assert_eq!(fault("<input type=hidden required>", ""), None);
        let html = "<input type=checkbox required>";
        assert_eq!(fault(html, ""), Some(Fault::Unchecked));
        let html = "<input type=radio name=a><input type=radio name=a required>";
        assert_eq!(fault(html, ""), Some(Fault::Unchosen));
        let html = "<select required><option value=''>Choose<option>a</select>";
        assert_eq!(fault(html, ""), Some(Fault::Unchosen));
    }

    #[test]
    fn knows_the_types() {
        let email = |text| fault("<input type=email>", text).is_none();
        assert!(email("a.b+c@d-e.com") && email("a@b") && email("a@ışık.com"));
        assert!(
            !email("a") && !email("a@") && !email("a@b..c") && !email("a b@c") && !email("a@b@c")
        );
        assert_eq!(fault("<input type=email multiple>", "a@b, c@d"), None);
        let url = |text| fault("<input type=url>", text).is_none();
        assert!(url("https://a.b/c") && !url("a.b") && !url("https://") && !url("1a:b"));
    }

    #[test]
    fn checks_numbers() {
        let html = "<input type=number min=2 max=10 step=0.1>";
        assert_eq!(fault(html, "x"), Some(Fault::Number));
        assert_eq!(fault(html, "inf"), Some(Fault::Number));
        assert_eq!(fault(html, "1"), Some(Fault::Small("2".into())));
        assert_eq!(fault(html, "10.5"), Some(Fault::Large("10".into())));
        assert_eq!((fault(html, "2,3"), fault(html, "9.7")), (None, None));
        assert_eq!(fault(html, "2.35"), Some(Fault::Step));
        assert_eq!(fault("<input type=number>", "1.5"), Some(Fault::Step));
        assert_eq!(fault("<input type=number step=any>", "1.5"), None);
    }

    #[test]
    fn checks_text() {
        let html = r"<input pattern='\d{2}[\w.]' title='Two digits'>";
        assert_eq!(fault(html, "12a"), None);
        let wrong = Some(Fault::Pattern("Two digits".into()));
        assert_eq!(
            (fault(html, "123a"), fault(html, "١٢a")),
            (wrong.clone(), wrong)
        );
        // Not supported, and too large.
        assert_eq!(fault("<input pattern='(?=x)y'>", "z"), None);
        assert_eq!(fault("<input pattern='((a{999}){999}){999}'>", "z"), None);
        assert_eq!(fault("<input minlength=3>", "ab"), Some(Fault::Short(3)));
        assert_eq!(fault("<input minlength=3 value=ab>", ""), None);
    }

    #[test]
    fn finds_the_first_fault() {
        let doc = fang_html::parse("<form><input><input required><input required>");
        let ids: Vec<_> = doc.ids().filter(|id| kind(&doc, *id).is_some()).collect();
        let found = Controls::default().first_fault(&doc, doc.find("form").unwrap());
        assert_eq!(found, Some((ids[1], Fault::Missing)));
    }
}
