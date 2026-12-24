use crate::entities::decode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Start {
        name: String,
        attrs: Vec<(Box<str>, Box<str>)>,
        self_closing: bool,
    },
    End(String),
    Text(String),
    Comment(String),
    Doctype,
}

/// Splits HTML into tokens. It never fails: broken markup becomes text or is skipped.
pub struct Tokenizer<'a> {
    input: &'a str,
    pos: usize,
    /// Set after `<script>`, `<title>` and similar: only the matching end tag counts.
    raw: Option<&'static str>,
}

/// Elements whose content is not markup. `true`: character references still work.
const RAW: &[(&str, bool)] = &[
    ("script", false),
    ("style", false),
    ("xmp", false),
    ("iframe", false),
    ("noembed", false),
    ("noframes", false),
    ("title", true),
    ("textarea", true),
];

impl<'a> Tokenizer<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            raw: None,
        }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn raw_text(&mut self, name: &'static str) -> Option<Token> {
        self.raw = None;
        let rest = self.rest();
        let end = rest
            .match_indices("</")
            .map(|(at, _)| at)
            .find(|at| {
                let tail = &rest.as_bytes()[at + 2..];
                tail.len() >= name.len()
                    && tail[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                    && tail
                        .get(name.len())
                        .is_none_or(|b| matches!(b, b'>' | b'/') || b.is_ascii_whitespace())
            })
            .unwrap_or(rest.len());
        self.pos += end;
        let decoded = RAW.iter().any(|(key, refs)| *key == name && *refs);
        match (end, decoded) {
            (0, _) => None,
            (_, true) => Some(Token::Text(decode(&rest[..end], false))),
            (_, false) => Some(Token::Text(rest[..end].into())),
        }
    }

    fn comment(&mut self) -> Token {
        let rest = self.rest();
        let (text, used) = if let Some(body) = rest.strip_prefix("<!--") {
            if body.starts_with('>') {
                ("", 5)
            } else if body.starts_with("->") {
                ("", 6)
            } else {
                match body.find("-->") {
                    Some(end) => (&body[..end], end + 7),
                    None => (body, rest.len()),
                }
            }
        } else {
            match rest.find('>') {
                Some(end) => (&rest[2..end.max(2)], end + 1),
                None => (&rest[2..], rest.len()),
            }
        };
        self.pos += used;
        if rest.len() >= 9 && rest.as_bytes()[..9].eq_ignore_ascii_case(b"<!doctype") {
            Token::Doctype
        } else {
            Token::Comment(text.into())
        }
    }

    /// Reads a tag after `<` or `</`. Returns `None` when the input ends inside it.
    fn tag(&mut self, end_tag: bool) -> Option<Token> {
        self.pos += 1 + usize::from(end_tag);
        let name = self
            .take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'/' | b'>'))
            .to_ascii_lowercase();
        let mut attrs: Vec<(Box<str>, Box<str>)> = Vec::new();
        let mut self_closing = false;
        loop {
            self.take_while(|b| b.is_ascii_whitespace());
            match self.rest().bytes().next()? {
                b'>' => {
                    self.pos += 1;
                    break;
                }
                b'/' => {
                    self.pos += 1;
                    self_closing = self.rest().starts_with('>');
                }
                _ => {
                    let (key, value) = self.attribute()?;
                    if !attrs.iter().any(|(old, _)| **old == *key) {
                        attrs.push((key.into(), value.into()));
                    }
                }
            }
        }
        if end_tag {
            return Some(Token::End(name));
        }
        self.raw = RAW.iter().map(|(key, _)| *key).find(|key| *key == name);
        Some(Token::Start {
            name,
            attrs,
            self_closing,
        })
    }

    fn attribute(&mut self) -> Option<(String, String)> {
        let start = self.pos;
        // A leading "=" belongs to the name.
        self.pos += self.rest().chars().next()?.len_utf8();
        self.take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'/' | b'>' | b'='));
        let key = self.input[start..self.pos].to_ascii_lowercase();
        self.take_while(|b| b.is_ascii_whitespace());
        if !self.rest().starts_with('=') {
            return Some((key, String::new()));
        }
        self.pos += 1;
        self.take_while(|b| b.is_ascii_whitespace());
        let value = match self.rest().bytes().next()? {
            quote @ (b'"' | b'\'') => {
                self.pos += 1;
                let value = self.take_while(|b| b != quote);
                if self.rest().is_empty() {
                    return None;
                }
                self.pos += 1;
                value
            }
            _ => self.take_while(|b| !b.is_ascii_whitespace() && b != b'>'),
        };
        Some((key, decode(value, true)))
    }

    fn take_while(&mut self, keep: impl Fn(u8) -> bool) -> &'a str {
        // `keep` only stops at ASCII bytes, so this never splits a character.
        let rest = self.rest();
        let len = rest.bytes().position(|b| !keep(b)).unwrap_or(rest.len());
        self.pos += len;
        &rest[..len]
    }
}

impl Iterator for Tokenizer<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        if let Some(name) = self.raw
            && let Some(token) = self.raw_text(name)
        {
            return Some(token);
        }
        let rest = self.rest();
        let mut bytes = rest.bytes();
        if bytes.next()? == b'<' {
            match bytes.next() {
                Some(b'!' | b'?') => return Some(self.comment()),
                Some(b'/') => match bytes.next() {
                    Some(b) if b.is_ascii_alphabetic() => return self.tag(true),
                    Some(b'>') => {
                        self.pos += 3;
                        return self.next();
                    }
                    Some(_) => return Some(self.comment()),
                    None => {}
                },
                Some(b) if b.is_ascii_alphabetic() => return self.tag(false),
                _ => {}
            }
        }
        // Text runs to the next "<" after the first character.
        let first = rest.chars().next()?.len_utf8();
        let end = rest[first..].find('<').map_or(rest.len(), |at| at + first);
        self.pos += end;
        Some(Token::Text(decode(&rest[..end], false)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(input: &str) -> Vec<Token> {
        Tokenizer::new(input).collect()
    }

    #[test]
    fn reads_tags_and_attributes() {
        let found = tokens("<!DOCTYPE html><A HREF='x?a&amp;b' id=q checked>Hi</a ><br/>");
        assert_eq!(found[0], Token::Doctype);
        assert_eq!(
            found[1],
            Token::Start {
                name: "a".into(),
                attrs: vec![
                    ("href".into(), "x?a&b".into()),
                    ("id".into(), "q".into()),
                    ("checked".into(), "".into()),
                ],
                self_closing: false,
            }
        );
        assert_eq!(found[2], Token::Text("Hi".into()));
        assert_eq!(found[3], Token::End("a".into()));
        assert!(matches!(
            &found[4],
            Token::Start {
                self_closing: true,
                ..
            }
        ));
    }

    #[test]
    fn script_content_is_not_markup() {
        let found = tokens("<script>if (a</b) '</scripty>'</SCRIPT>x");
        assert_eq!(found[1], Token::Text("if (a</b) '</scripty>'".into()));
        assert_eq!(found[2], Token::End("script".into()));
        assert_eq!(found[3], Token::Text("x".into()));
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
            "<!",
            "<!-",
            "<!--",
            "<!-->",
            "<!--->",
            "</>",
            "a < b",
            "<ğ>",
            "<a ğ=ü>",
            "</ğ>",
            "<title>",
            "<?x",
            "<a =b>",
            "<!>",
        ] {
            tokens(input);
        }
        assert_eq!(tokens("a < b").len(), 2);
    }
}
