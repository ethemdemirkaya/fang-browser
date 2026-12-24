use crate::entities::{clean, decode};
use fang_dom::{Attribute, Name};
use std::borrow::Cow;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: Name,
    pub attrs: Vec<Attribute>,
    pub self_closing: bool,
}

/// A missing part of a doctype is different from an empty one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DoctypeToken {
    pub name: Option<String>,
    pub public_id: Option<String>,
    pub system_id: Option<String>,
    pub force_quirks: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token<'a> {
    Doctype(DoctypeToken),
    Start(Tag),
    End(Name),
    /// A run of characters. One text can be split into several tokens.
    Text(Cow<'a, str>),
    Comment(String),
    ProcessingInstruction {
        target: String,
        data: String,
    },
}

/// How the text between tags is read. The tree builder changes it after some tags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Data,
    /// `<title>`, `<textarea>`: only character references and the matching end tag.
    Rcdata,
    /// `<style>` and similar: only the matching end tag.
    Rawtext,
    ScriptData,
    /// Everything up to the end of the page.
    Plaintext,
    /// Inside `<![CDATA[` in SVG or MathML.
    Cdata,
}

/// Splits HTML into tokens like the tokenizer of the HTML standard. It never fails:
/// broken markup becomes text or is skipped. Parse errors are not reported.
///
/// The standard describes about 80 states that read one character at a time. This code
/// gives the same tokens, but searches for the next interesting character instead, so
/// most of those states are only a branch here.
pub struct Tokenizer<'a> {
    input: &'a str,
    pos: usize,
    state: State,
    /// Raw text only ends at an end tag with this name.
    last_start: Option<Name>,
    foreign: bool,
    /// The input ended inside a comment.
    pub(crate) cut: bool,
}

/// What a tokenizer knows besides its input, to go on later with more of it.
#[derive(Debug, Clone, Default)]
pub struct Memory {
    pub pos: usize,
    pub state: State,
    pub last_start: Option<Name>,
}

/// What an HTML tokenizer calls whitespace. `\r` becomes `\n`.
fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

/// Whether `text` starts with `name` followed by the end of a tag name.
fn has_tag_name(text: &[u8], name: &str) -> bool {
    text.len() > name.len()
        && text[..name.len()].eq_ignore_ascii_case(name.as_bytes())
        && (is_space(text[name.len()]) || matches!(text[name.len()], b'/' | b'>'))
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let start = text.as_bytes().get(..prefix.len())?;
    start
        .eq_ignore_ascii_case(prefix.as_bytes())
        .then(|| &text[prefix.len()..])
}

/// Text of a name: lower case, without NUL.
fn lower(raw: &str) -> Cow<'_, str> {
    let mut name = clean(raw, true);
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        name.to_mut().make_ascii_lowercase();
    }
    name
}

impl<'a> Tokenizer<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            state: State::Data,
            last_start: None,
            foreign: false,
            cut: false,
        }
    }

    pub(crate) fn resume(input: &'a str, memory: Memory, foreign: bool) -> Self {
        Self {
            input,
            pos: memory.pos,
            state: memory.state,
            last_start: memory.last_start,
            foreign,
            cut: false,
        }
    }

    pub(crate) fn memory(self) -> Memory {
        Memory {
            pos: self.pos,
            state: self.state,
            last_start: self.last_start,
        }
    }

    /// The part of the text up to the end of the input that stays the same whatever comes
    /// after it, and nothing else of the input.
    pub(crate) fn safe_text(&mut self) -> Option<Cow<'a, str>> {
        let rest = self.rest();
        let end = match self.state {
            State::Data | State::Rcdata => {
                // A tag, a character reference or a line break may only have begun.
                let tail = rest.len() - rest.len().min(64);
                let tail = rest.ceil_char_boundary(tail);
                let is_data = self.state == State::Data;
                let open = rest.match_indices('<').map(|(at, _)| at).find(|at| {
                    let next = rest.as_bytes().get(at + 1);
                    next.is_none_or(|b| match b {
                        b'/' => true,
                        b'!' | b'?' => is_data,
                        b => is_data && b.is_ascii_alphabetic(),
                    })
                });
                let entity = rest[tail..].rfind('&').map(|at| at + tail);
                let length = rest.len();
                let end = open.unwrap_or(length).min(entity.unwrap_or(length));
                end - usize::from(rest[..end].ends_with('\r'))
            }
            State::Plaintext => rest.len() - usize::from(rest.ends_with('\r')),
            _ => 0,
        };
        let raw = self.take(end);
        (end > 0).then(|| match self.state {
            State::Data => decode(raw, false, false),
            State::Rcdata => decode(raw, true, false),
            _ => clean(raw, true),
        })
    }

    pub fn set_state(&mut self, state: State) {
        self.state = state;
    }

    /// The name that ends raw text. Normally this is the last start tag.
    pub fn set_last_start(&mut self, name: Name) {
        self.last_start = Some(name);
    }

    /// `<![CDATA[` only works while the current element is SVG or MathML.
    pub fn set_foreign(&mut self, foreign: bool) {
        self.foreign = foreign;
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    fn take(&mut self, len: usize) -> &'a str {
        let taken = &self.rest()[..len];
        self.pos += len;
        taken
    }

    fn take_while(&mut self, keep: impl Fn(u8) -> bool) -> &'a str {
        // `keep` only stops at ASCII bytes, so this never splits a character.
        let rest = self.rest();
        self.take(rest.bytes().position(|b| !keep(b)).unwrap_or(rest.len()))
    }

    fn skip_space(&mut self) {
        self.take_while(is_space);
    }

    /// Text up to `end`, which is skipped. The rest of the input if there is no `end`.
    fn take_until(&mut self, end: &str) -> &'a str {
        let rest = self.rest();
        let len = rest.find(end);
        self.pos += len.map_or(rest.len(), |len| len + end.len());
        &rest[..len.unwrap_or(rest.len())]
    }

    /// Length of the text before the next tag or comment.
    fn data_len(&self) -> usize {
        let rest = self.rest();
        let bytes = rest.as_bytes();
        rest.match_indices('<')
            .map(|(at, _)| at)
            .find(|at| match bytes.get(at + 1) {
                Some(b'!' | b'?') => true,
                Some(b'/') => at + 2 < bytes.len(),
                Some(b) => b.is_ascii_alphabetic(),
                None => false,
            })
            .unwrap_or(rest.len())
    }

    /// Length of the text before the end tag that closes the current raw element.
    fn raw_len(&self) -> usize {
        let rest = self.rest();
        let Some(name) = &self.last_start else {
            return rest.len();
        };
        rest.match_indices("</")
            .map(|(at, _)| at)
            .find(|at| has_tag_name(&rest.as_bytes()[at + 2..], name))
            .unwrap_or(rest.len())
    }

    /// Like `raw_len` for scripts. After `<!--`, a nested `<script>` hides the next
    /// `</script>`. Old pages rely on this to survive in browsers without scripts.
    fn script_len(&self) -> usize {
        #[derive(PartialEq)]
        enum Mode {
            Normal,
            Escaped,
            DoubleEscaped,
        }
        let bytes = self.rest().as_bytes();
        let mut mode = Mode::Normal;
        // Number of "-" just before `at`.
        let mut dashes = 0;
        let mut at = 0;
        while let Some(b) = bytes.get(at) {
            at += 1;
            match b {
                b'-' => {
                    dashes += 1;
                    continue;
                }
                b'>' if dashes >= 2 => mode = Mode::Normal,
                b'<' => {
                    let next = &bytes[at..];
                    if mode == Mode::Normal && next.starts_with(b"!--") {
                        mode = Mode::Escaped;
                        at += 3;
                        // These dashes also count for "-->", so "<!-->" is complete.
                        dashes = 2;
                        continue;
                    }
                    let end_tag = next.first() == Some(&b'/');
                    if mode == Mode::DoubleEscaped {
                        if end_tag && has_tag_name(&next[1..], "script") {
                            mode = Mode::Escaped;
                            at += 8;
                        }
                    } else if end_tag {
                        let name = self.last_start.as_deref();
                        if name.is_some_and(|name| has_tag_name(&next[1..], name)) {
                            return at - 1;
                        }
                    } else if mode == Mode::Escaped && has_tag_name(next, "script") {
                        mode = Mode::DoubleEscaped;
                        at += 7;
                    }
                }
                _ => {}
            }
            dashes = 0;
        }
        bytes.len()
    }

    /// The next piece of text, or `None` if markup comes first.
    fn text(&mut self) -> Option<Cow<'a, str>> {
        let state = self.state;
        let len = match state {
            State::Data => self.data_len(),
            State::Rcdata | State::Rawtext => self.raw_len(),
            State::ScriptData => self.script_len(),
            State::Plaintext => self.rest().len(),
            State::Cdata => {
                let text = self.take_until("]]>");
                self.state = State::Data;
                return (!text.is_empty()).then(|| clean(text, false));
            }
        };
        let raw = self.take(len);
        if state != State::Plaintext && self.pos < self.input.len() {
            // What follows is a tag, and tags are read in the data state.
            self.state = State::Data;
        }
        (len > 0).then(|| match state {
            // The tree builder decides what to do with NUL in normal text.
            State::Data => decode(raw, false, false),
            State::Rcdata => decode(raw, true, false),
            _ => clean(raw, true),
        })
    }

    /// Reads one tag, comment or similar. `None` if it gives no token.
    fn markup(&mut self) -> Option<Token<'a>> {
        self.pos += 1;
        match self.peek()? {
            b'!' => {
                self.pos += 1;
                self.declaration()
            }
            b'?' => self.instruction(),
            b'/' => {
                self.pos += 1;
                match self.peek()? {
                    b'>' => {
                        self.pos += 1;
                        None
                    }
                    b if b.is_ascii_alphabetic() => Some(Token::End(self.tag()?.name)),
                    _ => Some(self.bogus_comment()),
                }
            }
            _ => {
                let tag = self.tag()?;
                self.last_start = Some(tag.name.clone());
                Some(Token::Start(tag))
            }
        }
    }

    fn declaration(&mut self) -> Option<Token<'a>> {
        let rest = self.rest();
        if rest.starts_with("--") {
            self.pos += 2;
            return Some(self.comment());
        }
        if strip_prefix_ignore_case(rest, "doctype").is_some() {
            self.pos += 7;
            return Some(Token::Doctype(self.doctype()));
        }
        if self.foreign && rest.starts_with("[CDATA[") {
            self.pos += 7;
            self.state = State::Cdata;
            return None;
        }
        Some(self.bogus_comment())
    }

    fn bogus_comment(&mut self) -> Token<'a> {
        Token::Comment(clean(self.take_until(">"), true).into_owned())
    }

    fn comment(&mut self) -> Token<'a> {
        let rest = self.rest();
        let bytes = rest.as_bytes();
        // "<!-->" and "<!--->" are complete comments.
        if let Some(used) = [">", "->"].iter().find(|end| rest.starts_with(**end)) {
            self.pos += used.len();
            return Token::Comment(String::new());
        }
        // One search for both ends, "-->" and "--!>". Two searches would each run to the
        // end of the page for every comment.
        let mut from = 0;
        let (text, used) = loop {
            let Some(at) = rest[from..].find("--").map(|at| at + from) else {
                self.cut = true;
                break (rest.strip_suffix('-').unwrap_or(rest), rest.len());
            };
            match bytes[at + 2..] {
                [b'>', ..] => break (&rest[..at], at + 3),
                [b'!', b'>', ..] => break (&rest[..at], at + 4),
                // An end that the page cuts off is not part of the text.
                [] | [b'!'] => {
                    self.cut = true;
                    break (&rest[..at], rest.len());
                }
                _ => from = at + 1,
            }
        };
        self.pos += used;
        Token::Comment(clean(text, true).into_owned())
    }

    /// Reads `<?target data>`. The standard no longer turns these into comments, except
    /// when the target is not a name or belongs to XML.
    fn instruction(&mut self) -> Option<Token<'a>> {
        let start = self.pos;
        self.pos += 1;
        let first = self.peek()?;
        let target = self.take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        let valid_start = first.is_ascii_alphabetic() || first == b'_';
        let valid_end = if valid_start {
            let next = self.peek()?;
            is_space(next) || matches!(next, b'?' | b'>')
        } else {
            false
        };
        let xml = ["xml", "xml-stylesheet"];
        if !valid_end || xml.iter().any(|name| target.eq_ignore_ascii_case(name)) {
            self.pos = start;
            return Some(self.bogus_comment());
        }
        self.skip_space();
        let rest = self.rest();
        let data = self.take_until(">");
        if data.len() == rest.len() {
            // The page ends inside it.
            return None;
        }
        Some(Token::ProcessingInstruction {
            target: target.into(),
            data: clean(data.strip_suffix('?').unwrap_or(data), false).into_owned(),
        })
    }

    fn doctype(&mut self) -> DoctypeToken {
        let mut token = DoctypeToken::default();
        self.skip_space();
        let name = self.take_while(|b| !is_space(b) && b != b'>');
        if !name.is_empty() {
            token.name = Some(lower(name).into_owned());
        }
        self.skip_space();
        let rest = self.rest();
        // Only a doctype like "<!doctype html>" may end here.
        token.force_quirks = token.name.is_none() || !rest.starts_with('>');
        let public = strip_prefix_ignore_case(rest, "public").is_some();
        if token.name.is_some() && (public || strip_prefix_ignore_case(rest, "system").is_some()) {
            self.pos += 6;
            let mut complete = true;
            if public {
                (token.public_id, complete) = self.doctype_id();
            }
            if complete {
                (token.system_id, complete) = self.doctype_id();
                // The system id is optional after a public id.
                complete |= public && token.system_id.is_none() && self.peek() == Some(b'>');
            }
            token.force_quirks = !complete;
            if complete {
                self.skip_space();
                token.force_quirks = self.peek().is_none();
            }
        }
        self.take_until(">");
        token
    }

    /// Reads a quoted id. The flag tells whether it exists and is complete.
    fn doctype_id(&mut self) -> (Option<String>, bool) {
        self.skip_space();
        let Some(quote @ (b'"' | b'\'')) = self.peek() else {
            return (None, false);
        };
        self.pos += 1;
        let id = self.take_while(|b| b != quote && b != b'>');
        let complete = self.peek() == Some(quote);
        self.pos += usize::from(complete);
        (Some(clean(id, true).into_owned()), complete)
    }

    /// Reads a tag from its name on. Returns `None` when the page ends inside it.
    fn tag(&mut self) -> Option<Tag> {
        let name = lower(self.take_while(|b| !is_space(b) && !matches!(b, b'/' | b'>')));
        let mut tag = Tag {
            name: name.as_ref().into(),
            attrs: Vec::new(),
            self_closing: false,
        };
        loop {
            self.skip_space();
            match self.peek()? {
                b'>' => {
                    self.pos += 1;
                    break;
                }
                b'/' => {
                    self.pos += 1;
                    tag.self_closing = self.peek()? == b'>';
                }
                _ => tag.attrs.push(self.attribute()?),
            }
        }
        drop_repeated(&mut tag.attrs);
        Some(tag)
    }

    fn attribute(&mut self) -> Option<Attribute> {
        let start = self.pos;
        // A leading "=" belongs to the name.
        self.pos += usize::from(self.peek()? == b'=');
        self.take_while(|b| !is_space(b) && !matches!(b, b'/' | b'>' | b'='));
        let name = lower(&self.input[start..self.pos]).as_ref().into();
        self.skip_space();
        if self.peek()? != b'=' {
            return Some((name, "".into()));
        }
        self.pos += 1;
        self.skip_space();
        let value = match self.peek()? {
            quote @ (b'"' | b'\'') => {
                self.pos += 1;
                let value = self.take_while(|b| b != quote);
                self.peek()?;
                self.pos += 1;
                value
            }
            _ => self.take_while(|b| !is_space(b) && b != b'>'),
        };
        Some((name, decode(value, true, true).into()))
    }
}

/// Keeps only the first attribute with each name.
fn drop_repeated(attrs: &mut Vec<Attribute>) {
    if attrs.len() < 2 {
        return;
    }
    let mut keep = Vec::with_capacity(attrs.len());
    if attrs.len() <= 16 {
        for (at, (name, _)) in attrs.iter().enumerate() {
            keep.push(attrs[..at].iter().all(|(old, _)| old != name));
        }
    } else {
        // Comparing all pairs would take forever on a tag with a million attributes.
        let mut seen = HashSet::new();
        keep.extend(attrs.iter().map(|(name, _)| seen.insert(name)));
    }
    let mut keep = keep.into_iter();
    attrs.retain(|_| keep.next().unwrap_or(true));
}

impl<'a> Iterator for Tokenizer<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        while self.pos < self.input.len() {
            if let Some(text) = self.text() {
                return Some(Token::Text(text));
            }
            if self.pos < self.input.len()
                && let Some(token) = self.markup()
            {
                return Some(token);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: &str) -> Vec<Token<'_>> {
        Tokenizer::new(input).collect()
    }

    fn raw(input: &str, state: State, name: &str) -> Vec<String> {
        let mut tokenizer = Tokenizer::new(input);
        tokenizer.set_state(state);
        tokenizer.set_last_start(name.into());
        tokenizer
            .map(|token| match token {
                Token::Text(text) => text.into_owned(),
                Token::End(name) => format!("/{name}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn attrs(input: &str) -> Vec<(String, String)> {
        let Some(Token::Start(tag)) = tokens(input).pop() else {
            panic!("{input}");
        };
        tag.attrs
            .into_iter()
            .map(|(name, value)| (name.to_string(), value.into()))
            .collect()
    }

    #[test]
    fn reads_tags_and_attributes() {
        let found = tokens("<A HREF='x?a&amp;b' id=q checked id=2>Hi</a ><br/>");
        let Token::Start(tag) = &found[0] else {
            panic!("{found:?}")
        };
        assert_eq!(tag.name, "a");
        assert_eq!(found[1], Token::Text("Hi".into()));
        assert_eq!(found[2], Token::End("a".into()));
        assert!(matches!(&found[3], Token::Start(tag) if tag.self_closing));
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            attrs("<A HREF='x?a&amp;b' id=q checked id=2>"),
            [pair("href", "x?a&b"), pair("id", "q"), pair("checked", "")]
        );
        assert_eq!(
            attrs("<a =b c=d/e / f>"),
            [pair("=b", ""), pair("c", "d/e"), pair("f", "")]
        );
        let many: String = (0..40).map(|n| format!(" x{}=1", n % 20)).collect();
        assert_eq!(attrs(&format!("<a{many}>")).len(), 20);
    }

    #[test]
    fn reads_doctypes() {
        let doctype = |input| match tokens(input).remove(0) {
            Token::Doctype(token) => (token.public_id, token.system_id, token.force_quirks),
            other => panic!("{other:?}"),
        };
        let some = |text: &str| Some(text.to_string());
        assert_eq!(doctype("<!DOCTYPE html>"), (None, None, false));
        assert_eq!(doctype("<!doctype>"), (None, None, true));
        assert_eq!(doctype("<!doctype html x>"), (None, None, true));
        assert_eq!(
            doctype("<!doctype html public 'a' \"b\">"),
            (some("a"), some("b"), false)
        );
        assert_eq!(
            doctype("<!doctype html public 'a'>"),
            (some("a"), None, false)
        );
        assert_eq!(
            doctype("<!doctype html system 'a>"),
            (None, some("a"), true)
        );
        assert_eq!(doctype("<!doctype html system>"), (None, None, true));
    }

    #[test]
    fn script_content_is_not_markup() {
        let script = |input: &str| raw(input, State::ScriptData, "script");
        assert_eq!(
            script("if (a</b) '</scripty>'</SCRIPT>x"),
            ["if (a</b) '</scripty>'", "/script", "x"]
        );
        let nested = "<!-- <script> </script> -->";
        assert_eq!(script(&format!("{nested}</script>")), [nested, "/script"]);
        assert_eq!(script("<!--<script>--></script>").len(), 2);
        assert_eq!(script("<!--></script>"), ["<!-->", "/script"]);
        assert_eq!(script("a</script"), ["a</script"]);
        assert_eq!(
            raw("a&amp;</b></title>", State::Rcdata, "title"),
            ["a&</b>", "/title"]
        );
    }

    #[test]
    fn broken_input_never_panics() {
        for input in [
            "<",
            "</",
            "<a",
            "<a b",
            "<a b=",
            "<a b='",
            "<a/",
            "<!",
            "<!-",
            "<!--",
            "<!-->",
            "<!--->",
            "<!--a--",
            "<!--a--!",
            "</>",
            "a < b",
            "<ğ>",
            "<a ğ=ü>",
            "</ğ>",
            "<!ğ",
            "<?x",
            "<?",
            "<?ğ",
            "<?x ",
            "<a =b>",
            "<!>",
            "<!doctype",
            "<!doctype ğ",
            "<!doctype a public",
            "<!doctype a public '",
            "<!doctype a system 'ğ' ğ",
            "&#",
            "&ğ",
            "<![CDATA[",
            "<![CDATA[]]",
        ] {
            tokens(input);
            let mut foreign = Tokenizer::new(input);
            foreign.set_foreign(true);
            foreign.for_each(drop);
        }
        assert_eq!(tokens("a < b").len(), 1);
    }
}
