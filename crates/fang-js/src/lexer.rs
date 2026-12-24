//! Turns source text into tokens, one at a time. The parser says when a slash starts a
//! regular expression and when a brace continues a template.

use icu_properties::CodePointSetData;
use icu_properties::props::{IdContinue, IdStart};

use crate::heap::Heap;
use crate::names::Names;
use crate::string::{Buf, Text, from_wtf8, is_line_end, is_space, push_wtf8, wtf8_at};
use crate::value::StrId;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum T {
    Eof,
    Ident,
    EscapedKeyword,
    Private,
    Num,
    BigInt,
    Str,
    Template,
    // Punctuation
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Dot,
    Ellipsis,
    Semi,
    Comma,
    Question,
    QDot,
    Colon,
    Arrow,
    Tilde,
    Not,
    // Binary operators
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    EqEq,
    NeEq,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    StarStar,
    Shl,
    Shr,
    UShr,
    And,
    Or,
    Xor,
    AndAnd,
    OrOr,
    QQ,
    PlusPlus,
    MinusMinus,
    // Assignment
    Assign,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    PowEq,
    ShlEq,
    ShrEq,
    UShrEq,
    AndEq,
    OrEq,
    XorEq,
    AndAndEq,
    OrOrEq,
    QQEq,
    // Reserved words
    Break,
    Case,
    Catch,
    Class,
    Const,
    Continue,
    Debugger,
    Default,
    Delete,
    Do,
    Else,
    Enum,
    Export,
    Extends,
    False,
    Finally,
    For,
    Function,
    If,
    Import,
    In,
    Instanceof,
    New,
    Null,
    Return,
    Super,
    Switch,
    This,
    Throw,
    True,
    Try,
    Typeof,
    Var,
    Void,
    While,
    With,
}

fn keyword(s: &[u8]) -> Option<T> {
    Some(match s {
        b"break" => T::Break,
        b"case" => T::Case,
        b"catch" => T::Catch,
        b"class" => T::Class,
        b"const" => T::Const,
        b"continue" => T::Continue,
        b"debugger" => T::Debugger,
        b"default" => T::Default,
        b"delete" => T::Delete,
        b"do" => T::Do,
        b"else" => T::Else,
        b"enum" => T::Enum,
        b"export" => T::Export,
        b"extends" => T::Extends,
        b"false" => T::False,
        b"finally" => T::Finally,
        b"for" => T::For,
        b"function" => T::Function,
        b"if" => T::If,
        b"import" => T::Import,
        b"in" => T::In,
        b"instanceof" => T::Instanceof,
        b"new" => T::New,
        b"null" => T::Null,
        b"return" => T::Return,
        b"super" => T::Super,
        b"switch" => T::Switch,
        b"this" => T::This,
        b"throw" => T::Throw,
        b"true" => T::True,
        b"try" => T::Try,
        b"typeof" => T::Typeof,
        b"var" => T::Var,
        b"void" => T::Void,
        b"while" => T::While,
        b"with" => T::With,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Token {
    pub t: T,
    pub start: u32,
    pub end: u32,
    /// There is a line end before this token.
    pub newline: bool,
    /// Written with an escape, or an old octal number or escape.
    pub escaped: bool,
    /// The name, the text of a string or the digits of a big integer. In a template this
    /// is the text with escapes replaced, or nothing if an escape is wrong.
    pub atom: StrId,
    /// The text of a template as it is written.
    pub raw: StrId,
    /// The last part of a template.
    pub tail: bool,
    pub num: f64,
}

#[derive(Debug)]
pub(crate) struct SyntaxError {
    pub message: String,
    pub pos: u32,
    /// The input is fine but too big or too deep.
    pub too_big: bool,
}

pub(crate) type PResult<X> = Result<X, Box<SyntaxError>>;

pub(crate) fn error<X>(message: impl Into<String>, pos: u32) -> PResult<X> {
    Err(Box::new(SyntaxError {
        message: message.into(),
        pos,
        too_big: false,
    }))
}

pub(crate) struct Lexer<'a> {
    pub src: &'a [u8],
    pub pos: usize,
    /// `<!--` starts a comment in scripts but not in modules.
    pub html_comments: bool,
}

pub(crate) fn is_id_start(c: u32) -> bool {
    match c {
        0..0x80 => matches!(c as u8, b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$'),
        _ => CodePointSetData::new::<IdStart>().contains32(c),
    }
}

pub(crate) fn is_id_part(c: u32) -> bool {
    match c {
        0..0x80 => matches!(c as u8, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'$'),
        _ => c == 0x200C || c == 0x200D || CodePointSetData::new::<IdContinue>().contains32(c),
    }
}

fn hex(b: u8) -> Option<u32> {
    (b as char).to_digit(16)
}

impl<'a> Lexer<'a> {
    fn at(&self, k: usize) -> u8 {
        self.src.get(self.pos + k).copied().unwrap_or(0)
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn fail<X>(&self, message: &str) -> PResult<X> {
        error(message, self.pos.min(self.src.len()) as u32)
    }

    /// Skips white space and comments. Gives true if there was a line end.
    fn skip_space(&mut self, mut newline: bool) -> PResult<bool> {
        loop {
            match self.at(0) {
                b' ' | b'\t' | 11 | 12 => self.pos += 1,
                b'\n' | b'\r' => {
                    newline = true;
                    self.pos += 1;
                }
                b'/' if self.at(1) == b'/' => self.skip_line(),
                b'/' if self.at(1) == b'*' => {
                    let start = self.pos;
                    self.pos += 2;
                    loop {
                        if self.eof() {
                            self.pos = start;
                            return self.fail("comment is not closed");
                        }
                        if self.at(0) == b'*' && self.at(1) == b'/' {
                            self.pos += 2;
                            break;
                        }
                        let (c, n) = wtf8_at(self.src, self.pos);
                        newline |= is_line_end(c);
                        self.pos += n;
                    }
                }
                b'<' if self.html_comments && self.src[self.pos..].starts_with(b"<!--") => {
                    self.skip_line()
                }
                b'-' if self.html_comments
                    && newline
                    && self.src[self.pos..].starts_with(b"-->") =>
                {
                    self.skip_line()
                }
                0x80.. => {
                    let (c, n) = wtf8_at(self.src, self.pos);
                    if !is_space(c) {
                        return Ok(newline);
                    }
                    newline |= is_line_end(c);
                    self.pos += n;
                }
                _ => return Ok(newline),
            }
        }
    }

    fn skip_line(&mut self) {
        while !self.eof() {
            let (c, n) = wtf8_at(self.src, self.pos);
            if is_line_end(c) {
                return;
            }
            self.pos += n;
        }
    }

    pub fn next(&mut self, h: &mut Heap, names: &Names) -> PResult<Token> {
        if self.pos == 0 && self.src.starts_with(b"#!") {
            self.skip_line();
        }
        let first = self.pos == 0;
        let newline = self.skip_space(first)?;
        let mut tok = Token {
            t: T::Eof,
            start: self.pos as u32,
            end: 0,
            newline,
            escaped: false,
            atom: StrId::NONE,
            raw: StrId::NONE,
            tail: false,
            num: 0.0,
        };
        if !self.eof() {
            tok.t = self.token(&mut tok, h, names)?;
        }
        tok.end = self.pos as u32;
        Ok(tok)
    }

    fn token(&mut self, tok: &mut Token, h: &mut Heap, names: &Names) -> PResult<T> {
        let c = self.at(0);
        match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | b'\\' | 0x80.. => {
                return self.word(tok, h, false);
            }
            b'#' => {
                self.pos += 1;
                self.word(tok, h, true)?;
                return Ok(T::Private);
            }
            b'0'..=b'9' => return self.number(tok, h),
            b'.' if self.at(1).is_ascii_digit() => return self.number(tok, h),
            b'"' | b'\'' => return self.string(tok, h),
            b'`' => {
                self.pos += 1;
                return self.template(tok, h, names);
            }
            _ => {}
        }
        // The longest operators come first.
        const OPS: &[(&[u8], T)] = &[
            (b">>>=", T::UShrEq),
            (b"...", T::Ellipsis),
            (b"===", T::EqEq),
            (b"!==", T::NeEq),
            (b"**=", T::PowEq),
            (b"<<=", T::ShlEq),
            (b">>=", T::ShrEq),
            (b">>>", T::UShr),
            (b"&&=", T::AndAndEq),
            (b"||=", T::OrOrEq),
            (b"??=", T::QQEq),
            (b"=>", T::Arrow),
            (b"==", T::Eq),
            (b"!=", T::Ne),
            (b"<=", T::Le),
            (b">=", T::Ge),
            (b"++", T::PlusPlus),
            (b"--", T::MinusMinus),
            (b"&&", T::AndAnd),
            (b"||", T::OrOr),
            (b"??", T::QQ),
            (b"?.", T::QDot),
            (b"**", T::StarStar),
            (b"<<", T::Shl),
            (b">>", T::Shr),
            (b"+=", T::PlusEq),
            (b"-=", T::MinusEq),
            (b"*=", T::StarEq),
            (b"/=", T::SlashEq),
            (b"%=", T::PercentEq),
            (b"&=", T::AndEq),
            (b"|=", T::OrEq),
            (b"^=", T::XorEq),
        ];
        let single = match c {
            b'{' => Some(T::LBrace),
            b'}' => Some(T::RBrace),
            b'(' => Some(T::LParen),
            b')' => Some(T::RParen),
            b'[' => Some(T::LBracket),
            b']' => Some(T::RBracket),
            b';' => Some(T::Semi),
            b',' => Some(T::Comma),
            b':' => Some(T::Colon),
            b'~' => Some(T::Tilde),
            _ => None,
        };
        if let Some(t) = single {
            self.pos += 1;
            return Ok(t);
        }
        let rest = &self.src[self.pos..];
        for (text, t) in OPS {
            if rest.starts_with(text) {
                // `a?.5:b` is a number after a question mark.
                if *t == T::QDot && self.at(2).is_ascii_digit() {
                    break;
                }
                self.pos += text.len();
                return Ok(*t);
            }
        }
        let t = match c {
            b'.' => T::Dot,
            b'?' => T::Question,
            b'!' => T::Not,
            b'<' => T::Lt,
            b'>' => T::Gt,
            b'+' => T::Plus,
            b'-' => T::Minus,
            b'*' => T::Star,
            b'/' => T::Slash,
            b'%' => T::Percent,
            b'&' => T::And,
            b'|' => T::Or,
            b'^' => T::Xor,
            b'=' => T::Assign,
            _ => return self.fail("unexpected character"),
        };
        self.pos += 1;
        Ok(t)
    }

    fn word(&mut self, tok: &mut Token, h: &mut Heap, private: bool) -> PResult<T> {
        // A private name keeps its `#`.
        let start = self.pos - private as usize;
        while is_ascii_part(self.at(0))
            && !(self.pos == start + private as usize && self.at(0).is_ascii_digit())
        {
            self.pos += 1;
        }
        let c = self.at(0);
        if c < 0x80 && c != b'\\' {
            let text = &self.src[start..self.pos];
            if text.len() == private as usize {
                return self.fail("a name is missing");
            }
            if !private && let Some(t) = keyword(text) {
                tok.atom = h.intern_text(Text::Latin(text));
                return Ok(t);
            }
            tok.atom = h.intern_text(Text::Latin(text));
            return Ok(T::Ident);
        }
        let mut name = self.src[start..self.pos].to_vec();
        while !self.eof() {
            let at = self.pos;
            let c = if self.at(0) == b'\\' {
                tok.escaped = true;
                self.pos += 1;
                if self.at(0) != b'u' {
                    return self.fail("wrong escape in a name");
                }
                self.pos += 1;
                self.unicode_escape()?
            } else {
                let (c, n) = wtf8_at(self.src, self.pos);
                self.pos += n;
                c
            };
            let ok = if name.len() == private as usize {
                is_id_start(c)
            } else {
                is_id_part(c)
            };
            if !ok {
                if self.src[at] == b'\\' || name.len() == private as usize {
                    self.pos = at;
                    return self.fail("unexpected character");
                }
                self.pos = at;
                break;
            }
            push_wtf8(&mut name, c);
        }
        tok.atom = h.intern_text(from_wtf8(&name).text());
        // A keyword can have a character of another alphabet behind it, such as a space.
        Ok(match keyword(&name) {
            Some(t) if !private && !tok.escaped => t,
            Some(_) if !private => T::EscapedKeyword,
            _ => T::Ident,
        })
    }

    /// What follows `\u`.
    fn unicode_escape(&mut self) -> PResult<u32> {
        if self.at(0) == b'{' {
            self.pos += 1;
            let mut c = 0;
            let start = self.pos;
            while let Some(d) = hex(self.at(0)) {
                c = c * 16 + d;
                if c > 0x10FFFF {
                    return self.fail("code point is too big");
                }
                self.pos += 1;
            }
            if self.at(0) != b'}' || self.pos == start {
                return self.fail("wrong unicode escape");
            }
            self.pos += 1;
            return Ok(c);
        }
        self.hex_digits(4)
    }

    fn hex_digits(&mut self, n: usize) -> PResult<u32> {
        let mut c = 0;
        for _ in 0..n {
            match hex(self.at(0)) {
                Some(d) => c = c * 16 + d,
                None => return self.fail("wrong escape"),
            }
            self.pos += 1;
        }
        Ok(c)
    }

    /// Digits with separators between them.
    fn digits(&mut self, radix: u32, out: &mut String) -> PResult<()> {
        let mut last_was_digit = false;
        loop {
            let c = self.at(0);
            if c == b'_' {
                if !last_was_digit || !(self.at(1) as char).is_digit(radix) {
                    return self.fail("wrong place for a separator");
                }
                last_was_digit = false;
            } else if (c as char).is_digit(radix) {
                out.push(c as char);
                last_was_digit = true;
            } else {
                return Ok(());
            }
            self.pos += 1;
        }
    }

    fn number(&mut self, tok: &mut Token, h: &mut Heap) -> PResult<T> {
        let mut text = String::new();
        let radix = match (self.at(0), self.at(1) | 32) {
            (b'0', b'x') => 16,
            (b'0', b'o') => 8,
            (b'0', b'b') => 2,
            _ => 10,
        };
        let mut big = false;
        if radix != 10 {
            self.pos += 2;
            self.digits(radix, &mut text)?;
            if text.is_empty() {
                return self.fail("digits are missing");
            }
            tok.num = parse_radix(&text, radix);
            if self.at(0) == b'n' {
                big = true;
                text.insert_str(0, ["0b", "0o", "0x"][(radix / 8) as usize]);
            }
        } else if self.at(0) == b'0' && (self.at(1).is_ascii_digit() || self.at(1) == b'_') {
            // Old octal numbers, and old decimal ones such as 089.
            tok.escaped = true;
            let start = self.pos;
            while self.at(0).is_ascii_digit() {
                self.pos += 1;
            }
            text.extend(self.src[start..self.pos].iter().map(|&b| b as char));
            if self.at(0) == b'_' {
                return self.fail("wrong place for a separator");
            }
            if text.bytes().all(|b| b < b'8') {
                tok.num = parse_radix(&text, 8);
            } else {
                self.fraction(&mut text)?;
                tok.num = text.parse().unwrap_or(f64::NAN);
            }
        } else {
            self.digits(10, &mut text)?;
            if self.at(0) == b'n' && !text.is_empty() {
                big = true;
            } else {
                self.fraction(&mut text)?;
                tok.num = text.parse().unwrap_or(f64::NAN);
            }
        }
        if big {
            self.pos += 1;
            tok.atom = h.str(&text);
            tok.atom = h.atomize(tok.atom);
        }
        let next = if self.eof() {
            0
        } else {
            wtf8_at(self.src, self.pos).0
        };
        if is_id_start(next)
            || (next as u8 as char).is_ascii_digit() && next < 128
            || next == b'\\' as u32
        {
            return self.fail("a number runs into a name");
        }
        Ok(if big { T::BigInt } else { T::Num })
    }

    fn fraction(&mut self, text: &mut String) -> PResult<()> {
        if self.at(0) == b'.' {
            self.pos += 1;
            text.push('.');
            if self.at(0) == b'_' {
                return self.fail("wrong place for a separator");
            }
            self.digits(10, text)?;
        }
        if self.at(0) | 32 == b'e' {
            self.pos += 1;
            text.push('e');
            if matches!(self.at(0), b'+' | b'-') {
                text.push(self.at(0) as char);
                self.pos += 1;
            }
            let before = text.len();
            self.digits(10, text)?;
            if text.len() == before {
                return self.fail("digits are missing");
            }
        }
        Ok(())
    }

    fn string(&mut self, tok: &mut Token, h: &mut Heap) -> PResult<T> {
        let quote = self.at(0);
        self.pos += 1;
        // Most strings have no escapes and only ASCII.
        let start = self.pos;
        while let Some(&b) = self.src.get(self.pos)
            && b != quote
            && b != b'\\'
            && (32..128).contains(&b)
        {
            self.pos += 1;
        }
        if self.at(0) == quote {
            tok.atom = h.intern_text(Text::Latin(&self.src[start..self.pos]));
            self.pos += 1;
            return Ok(T::Str);
        }
        let mut out = Buf::new();
        out.push(Text::Latin(&self.src[start..self.pos]));
        loop {
            if self.eof() {
                self.pos = start - 1;
                return self.fail("string is not closed");
            }
            let (c, n) = wtf8_at(self.src, self.pos);
            match c {
                10 | 13 => return self.fail("string is not closed"),
                0x5C => {
                    self.pos += 1;
                    self.escape(&mut out, tok, false)?;
                }
                _ => {
                    self.pos += n;
                    if c == quote as u32 {
                        break;
                    }
                    out.code_point(c);
                }
            }
        }
        tok.atom = h.intern_text(out.text());
        Ok(T::Str)
    }

    fn escape(&mut self, out: &mut Buf, tok: &mut Token, template: bool) -> PResult<()> {
        if self.eof() {
            return self.fail("string is not closed");
        }
        let (c, n) = wtf8_at(self.src, self.pos);
        self.pos += n;
        let u = match c as u8 {
            _ if c > 127 => {
                if !is_line_end(c) {
                    out.code_point(c);
                }
                return Ok(());
            }
            b'n' => 10,
            b't' => 9,
            b'r' => 13,
            b'b' => 8,
            b'v' => 11,
            b'f' => 12,
            b'\r' => {
                if self.at(0) == b'\n' {
                    self.pos += 1;
                }
                return Ok(());
            }
            b'\n' => return Ok(()),
            b'x' => self.hex_digits(2)?,
            b'u' => self.unicode_escape()?,
            b'0' if !self.at(0).is_ascii_digit() => 0,
            b'0'..=b'9' if template => return self.fail("octal escape in a template"),
            b'8' | b'9' => {
                tok.escaped = true;
                c
            }
            b'0'..=b'7' => {
                tok.escaped = true;
                let mut v = c - 48;
                let max = if v < 4 { 2 } else { 1 };
                for _ in 0..max {
                    if !(b'0'..=b'7').contains(&self.at(0)) {
                        break;
                    }
                    v = v * 8 + (self.at(0) - b'0') as u32;
                    self.pos += 1;
                }
                v
            }
            _ => c,
        };
        out.code_point(u);
        Ok(())
    }

    /// Reads on after a backtick or after the brace that ends an expression.
    pub fn template(&mut self, tok: &mut Token, h: &mut Heap, _names: &Names) -> PResult<T> {
        let mut cooked = Some(Buf::new());
        let mut raw = Buf::new();
        loop {
            if self.eof() {
                return self.fail("template is not closed");
            }
            let (c, n) = wtf8_at(self.src, self.pos);
            if c == b'`' as u32 {
                self.pos += 1;
                tok.tail = true;
                break;
            }
            if c == b'$' as u32 && self.at(1) == b'{' {
                self.pos += 2;
                tok.tail = false;
                break;
            }
            self.pos += n;
            if c == b'\\' as u32 {
                let from = self.pos - 1;
                let mut part = Buf::new();
                if self.escape(&mut part, tok, true).is_ok() {
                    if let Some(b) = &mut cooked {
                        b.push(part.text());
                    }
                } else {
                    // Allowed in a tagged template. Go on after the backslash and one
                    // character, so that an escaped backtick does not end the template.
                    cooked = None;
                    self.pos = from + 1;
                    if !self.eof() {
                        self.pos += wtf8_at(self.src, self.pos).1;
                    }
                }
                push_raw(&mut raw, &self.src[from..self.pos]);
            } else {
                let c = if c == 13 {
                    if self.at(0) == b'\n' {
                        self.pos += 1;
                    }
                    10
                } else {
                    c
                };
                raw.code_point(c);
                if let Some(b) = &mut cooked {
                    b.code_point(c);
                }
            }
        }
        tok.atom = cooked.map_or(StrId::NONE, |b| h.intern_text(b.text()));
        tok.raw = h.intern_text(raw.text());
        tok.end = self.pos as u32;
        Ok(T::Template)
    }

    /// Reads a regular expression. The position is after the first slash.
    pub fn regexp(&mut self, h: &mut Heap) -> PResult<(StrId, StrId)> {
        let start = self.pos;
        let mut class = false;
        loop {
            if self.eof() {
                return self.fail("regular expression is not closed");
            }
            let (c, n) = wtf8_at(self.src, self.pos);
            if is_line_end(c) {
                return self.fail("regular expression is not closed");
            }
            match c {
                0x5B => class = true,
                0x5D => class = false,
                0x2F if !class => break,
                0x5C => {
                    self.pos += 1;
                    if self.eof() || is_line_end(wtf8_at(self.src, self.pos).0) {
                        return self.fail("regular expression is not closed");
                    }
                    self.pos += wtf8_at(self.src, self.pos).1;
                    continue;
                }
                _ => {}
            }
            self.pos += n;
        }
        let source = h.intern_text(from_wtf8(&self.src[start..self.pos]).text());
        self.pos += 1;
        let start = self.pos;
        while !self.eof() {
            let (c, n) = wtf8_at(self.src, self.pos);
            if !is_id_part(c) {
                break;
            }
            self.pos += n;
        }
        if self.at(0) == b'\\' {
            return self.fail("wrong flags of a regular expression");
        }
        let flags = h.intern_text(from_wtf8(&self.src[start..self.pos]).text());
        Ok((source, flags))
    }
}

/// Line ends are the same in every file when a template is read as it is written.
fn push_raw(raw: &mut Buf, text: &[u8]) {
    let mut i = 0;
    while i < text.len() {
        let (c, n) = wtf8_at(text, i);
        i += n;
        if c == 13 {
            if text.get(i) == Some(&b'\n') {
                i += 1;
            }
            raw.unit(10);
        } else {
            raw.code_point(c);
        }
    }
}

fn is_ascii_part(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// The number that digits stand for, rounded correctly for big ones.
pub(crate) fn parse_radix(digits: &str, radix: u32) -> f64 {
    let mut v = 0.0;
    for d in digits.chars() {
        v = v * radix as f64 + d.to_digit(radix).unwrap_or(0) as f64;
    }
    if v < 9007199254740992.0 || radix == 10 {
        return v;
    }
    if !radix.is_power_of_two() {
        return v;
    }
    // Keep 64 bits and remember whether anything was cut off, then round once.
    let bits = radix.trailing_zeros();
    let (mut m, mut exp, mut lost) = (0u64, 0i32, false);
    for d in digits.chars() {
        let d = d.to_digit(radix).unwrap_or(0);
        for k in (0..bits).rev() {
            let bit = (d >> k & 1) as u64;
            if m >> 62 != 0 {
                exp += 1;
                lost |= bit != 0;
            } else {
                m = m << 1 | bit;
            }
        }
    }
    (m << 1 | lost as u64) as f64 * 2f64.powi(exp - 1)
}
