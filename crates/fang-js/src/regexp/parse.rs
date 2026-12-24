//! Reads a pattern.

use super::set::{MAX, Set};
use super::*;
use icu_properties::props::{GeneralCategory, GeneralCategoryGroup, Script, WhiteSpace};
use icu_properties::script::ScriptWithExtensions;
use icu_properties::{CodePointMapData, CodePointSetData, PropertyParser};

pub(super) struct Parsed {
    pub node: Node,
    pub groups: u32,
    pub names: Vec<(Vec<u16>, Vec<u32>)>,
}

type P<T> = Result<T, String>;

fn bad<T>(m: &str) -> P<T> {
    Err(m.into())
}

pub(super) fn parse(source: Text, flags: u8, stack: Stack) -> P<Parsed> {
    let unicode = flags & (flag::UNICODE | flag::SETS) != 0;
    let mut p = Parser {
        t: source,
        at: 0,
        unicode,
        sets: flags & flag::SETS != 0,
        named: unicode,
        ignore: flags & flag::IGNORE_CASE != 0,
        multi: flags & flag::MULTILINE != 0,
        dot_all: flags & flag::DOT_ALL != 0,
        groups: 1,
        total: 0,
        names: Vec::new(),
        paths: Vec::new(),
        path: Vec::new(),
        alternatives: 0,
        stack,
    };
    p.look_around();
    let node = p.alternatives()?;
    if p.at < p.t.len() {
        return bad(if p.peek() == Some(b')' as u32) {
            "unmatched ')'"
        } else {
            "unexpected character"
        });
    }
    let mut node = node;
    p.resolve(&mut node)?;
    Ok(Parsed {
        node,
        groups: p.groups,
        names: p.names,
    })
}

struct Parser<'a> {
    t: Text<'a>,
    at: usize,
    unicode: bool,
    sets: bool,
    /// `\k` is a reference and not the letter.
    named: bool,
    ignore: bool,
    multi: bool,
    dot_all: bool,
    groups: u32,
    /// Groups in the whole pattern, counted before.
    total: u32,
    names: Vec<(Vec<u16>, Vec<u32>)>,
    /// Which alternatives each named group is in, because a name may be used twice only if
    /// both cannot match together.
    paths: Vec<(usize, Vec<(u32, u32)>)>,
    path: Vec<(u32, u32)>,
    alternatives: u32,
    stack: Stack,
}

/// A class in brackets: single characters, and strings that only the flag `v` allows.
#[derive(Default, Clone)]
struct Class {
    ranges: Vec<(u32, u32)>,
    strings: Vec<Vec<u32>>,
}

impl Class {
    fn set(&self) -> Set {
        Set::from_ranges(self.ranges.clone())
    }

    fn of(set: &Set) -> Class {
        Class {
            ranges: set.ranges().collect(),
            strings: Vec::new(),
        }
    }
}

enum Atom {
    Char(u32),
    Class(Class),
}

fn is_syntax(c: u32) -> bool {
    c < 128 && b"^$\\.*+?()[]{}|/".contains(&(c as u8))
}

impl Parser<'_> {
    /// Counts the groups and looks for names, which changes what `\k` and `\1` mean.
    fn look_around(&mut self) {
        let t = self.t;
        let (mut i, mut class) = (0, false);
        while i < t.len() {
            match t.at(i).min(255) as u8 {
                b'\\' => i += 1,
                b'[' => class = true,
                b']' => class = false,
                b'(' if !class => {
                    let named = t.get(i + 1) == Some(b'?' as u16)
                        && t.get(i + 2) == Some(b'<' as u16)
                        && !matches!(t.get(i + 3), Some(0x3D | 0x21));
                    if named {
                        self.named = true;
                    }
                    if named || t.get(i + 1) != Some(b'?' as u16) {
                        self.total += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn peek(&self) -> Option<u32> {
        if self.at >= self.t.len() {
            None
        } else if self.unicode {
            Some(self.t.code_point(self.at).0)
        } else {
            Some(self.t.at(self.at) as u32)
        }
    }

    fn next(&mut self) -> Option<u32> {
        let c = self.peek()?;
        self.at += if c > 0xFFFF { 2 } else { 1 };
        Some(c)
    }

    fn eat(&mut self, c: u8) -> bool {
        let yes = self.t.get(self.at) == Some(c as u16);
        self.at += yes as usize;
        yes
    }

    fn eat_text(&mut self, s: &str) -> bool {
        let n = s.len();
        let yes = self.at + n <= self.t.len() && self.t.slice(self.at, self.at + n).is(s);
        if yes {
            self.at += n;
        }
        yes
    }

    /// Replaces names of groups, which may come after their use, by numbers.
    fn resolve(&self, n: &mut Node) -> P<()> {
        match n {
            Node::BackName(name, ignore) => match self.names.iter().find(|x| x.0 == *name) {
                Some((_, all)) => *n = Node::Back(all.clone(), *ignore),
                None => return bad("unknown name of a group"),
            },
            Node::Cat(all) | Node::Alt(all) => {
                for n in all {
                    self.resolve(n)?;
                }
            }
            Node::Group(_, n) => self.resolve(n)?,
            Node::Look { node, .. } | Node::Repeat { node, .. } => self.resolve(node)?,
            _ => {}
        }
        Ok(())
    }

    fn alternatives(&mut self) -> P<Node> {
        if !self.stack.ok() {
            return bad("too deeply nested");
        }
        self.alternatives += 1;
        let id = self.alternatives;
        let mut all = Vec::new();
        loop {
            self.path.push((id, all.len() as u32));
            let r = self.sequence();
            self.path.pop();
            all.push(r?);
            if !self.eat(b'|') {
                break;
            }
        }
        Ok(if all.len() == 1 {
            all.pop().unwrap_or(Node::Empty)
        } else {
            Node::Alt(all)
        })
    }

    fn sequence(&mut self) -> P<Node> {
        let mut all = Vec::new();
        while let Some(c) = self.peek()
            && c != b'|' as u32
            && c != b')' as u32
        {
            all.push(self.term()?);
        }
        Ok(match all.len() {
            0 => Node::Empty,
            1 => all.pop().unwrap_or(Node::Empty),
            _ => Node::Cat(all),
        })
    }

    fn term(&mut self) -> P<Node> {
        let first = self.groups;
        let c = self.next().unwrap_or(0);
        let mut can_repeat = true;
        let node = match char::from_u32(c).unwrap_or('\u{FFFD}') {
            '^' => return Ok(Node::Start(self.multi)),
            '$' => return Ok(Node::End(self.multi)),
            '.' => Node::Any(self.dot_all),
            '(' => {
                let n = self.group()?;
                if let Node::Look { behind, .. } = n {
                    can_repeat = !behind && !self.unicode;
                }
                n
            }
            '[' => self.class()?,
            '\\' => {
                let n = self.escape()?;
                if let Node::Word { .. } = n {
                    return Ok(n);
                }
                n
            }
            '*' | '+' | '?' => return bad("nothing to repeat"),
            '{' if self.unicode || self.is_quantifier() => return bad("nothing to repeat"),
            '}' | ']' if self.unicode => return bad("a lone bracket"),
            _ => Node::Char(c, self.ignore),
        };
        let Some((min, max)) = self.quantifier()? else {
            return Ok(node);
        };
        if !can_repeat {
            return bad("this cannot be repeated");
        }
        let greedy = !self.eat(b'?');
        Ok(Node::Repeat {
            node: Box::new(node),
            min,
            max,
            greedy,
            groups: (first, self.groups),
        })
    }

    /// Does a quantifier start right after the bracket that was just read?
    fn is_quantifier(&mut self) -> bool {
        let at = self.at;
        self.at -= 1;
        let yes = matches!(self.quantifier(), Ok(Some(_)) | Err(_));
        self.at = at;
        yes
    }

    fn quantifier(&mut self) -> P<Option<(u32, u32)>> {
        if self.eat(b'*') {
            return Ok(Some((0, u32::MAX)));
        }
        if self.eat(b'+') {
            return Ok(Some((1, u32::MAX)));
        }
        if self.eat(b'?') {
            return Ok(Some((0, 1)));
        }
        let at = self.at;
        if !self.eat(b'{') {
            return Ok(None);
        }
        if let Some(min) = self.number() {
            let max = if self.eat(b',') {
                self.number().or(Some(u32::MAX))
            } else {
                Some(min)
            };
            if self.eat(b'}') {
                let max = max.unwrap_or(u32::MAX);
                if min > max {
                    return bad("the numbers of a quantifier are out of order");
                }
                return Ok(Some((min, max)));
            }
        }
        if self.unicode {
            return bad("incomplete quantifier");
        }
        self.at = at;
        Ok(None)
    }

    /// A decimal number. Too big ones become the biggest.
    fn number(&mut self) -> Option<u32> {
        let from = self.at;
        let mut n = 0u32;
        while let Some(d) = self.t.get(self.at).filter(|u| (48..58).contains(u)) {
            n = n.saturating_mul(10).saturating_add(d as u32 - 48);
            self.at += 1;
        }
        (self.at > from).then_some(n)
    }

    fn close(&mut self) -> P<()> {
        if self.eat(b')') {
            Ok(())
        } else {
            bad("unterminated group")
        }
    }

    fn group(&mut self) -> P<Node> {
        if !self.eat(b'?') {
            return self.capture();
        }
        if self.eat(b':') {
            let n = self.alternatives()?;
            self.close()?;
            return Ok(n);
        }
        for (text, behind, negative) in [
            ("=", false, false),
            ("!", false, true),
            ("<=", true, false),
            ("<!", true, true),
        ] {
            if self.eat_text(text) {
                let node = Box::new(self.alternatives()?);
                self.close()?;
                return Ok(Node::Look {
                    behind,
                    negative,
                    node,
                });
            }
        }
        if self.eat(b'<') {
            let name = self.name()?;
            let group = self.groups;
            let i = match self.names.iter().position(|n| n.0 == name) {
                Some(i) => i,
                None => {
                    self.names.push((name, Vec::new()));
                    self.names.len() - 1
                }
            };
            // The same name again is fine in another alternative.
            for (j, path) in &self.paths {
                let apart = path
                    .iter()
                    .any(|(id, n)| self.path.iter().any(|(id2, n2)| id == id2 && n != n2));
                if *j == i && !apart {
                    return bad("the name of a group is used twice");
                }
            }
            self.names[i].1.push(group);
            self.paths.push((i, self.path.clone()));
            return self.capture();
        }
        // Flags for a part of the pattern: `(?i-m:...)`.
        let old = (self.ignore, self.multi, self.dot_all);
        let mut seen = Vec::new();
        let mut off = false;
        loop {
            match self.next().and_then(char::from_u32) {
                Some(c @ ('i' | 'm' | 's')) => {
                    if seen.contains(&c) {
                        return bad("a flag is there twice");
                    }
                    seen.push(c);
                    match c {
                        'i' => self.ignore = !off,
                        'm' => self.multi = !off,
                        _ => self.dot_all = !off,
                    }
                }
                Some('-') if !off => off = true,
                Some(':') if !seen.is_empty() => break,
                _ => return bad("invalid group"),
            }
        }
        let n = self.alternatives()?;
        self.close()?;
        (self.ignore, self.multi, self.dot_all) = old;
        Ok(n)
    }

    fn capture(&mut self) -> P<Node> {
        let i = self.groups;
        self.groups += 1;
        if self.groups > 1 << 16 {
            return bad("too many groups");
        }
        let n = self.alternatives()?;
        self.close()?;
        Ok(Node::Group(i, Box::new(n)))
    }

    /// A name up to `>`.
    fn name(&mut self) -> P<Vec<u16>> {
        let mut out = crate::string::Buf::new();
        loop {
            if self.at >= self.t.len() {
                return bad("the name of a group does not end");
            }
            // Names are always read as whole characters.
            let (mut c, n) = self.t.code_point(self.at);
            self.at += n;
            if c == b'>' as u32 {
                if out.is_empty() {
                    return bad("the name of a group is empty");
                }
                return Ok(out.text().to_units());
            }
            if c == b'\\' as u32 {
                if !self.eat(b'u') {
                    return bad("invalid name of a group");
                }
                c = match self.unicode_escape(true) {
                    Some(c) => c,
                    None => return bad("invalid name of a group"),
                };
            }
            let ok = if out.is_empty() {
                crate::lexer::is_id_start(c)
            } else {
                crate::lexer::is_id_part(c)
            };
            if !ok {
                return bad("invalid name of a group");
            }
            out.code_point(c);
        }
    }

    fn hex(&mut self, n: usize) -> Option<u32> {
        if self.at + n > self.t.len() {
            return None;
        }
        let v = self
            .t
            .slice(self.at, self.at + n)
            .units()
            .try_fold(0, |v, u| {
                Some(v * 16 + char::from_u32(u as u32)?.to_digit(16)?)
            })?;
        self.at += n;
        Some(v)
    }

    /// The rest of an escape after `\u`.
    fn unicode_escape(&mut self, unicode: bool) -> Option<u32> {
        let at = self.at;
        if unicode && self.eat(b'{') {
            let mut v = 0u32;
            let mut any = false;
            while let Some(d) = self
                .t
                .get(self.at)
                .and_then(|u| char::from_u32(u as u32))
                .and_then(|c| c.to_digit(16))
            {
                v = v.saturating_mul(16).saturating_add(d);
                any = true;
                self.at += 1;
            }
            if any && v <= MAX && self.eat(b'}') {
                return Some(v);
            }
            self.at = at;
            return None;
        }
        let c = self.hex(4)?;
        if unicode && (0xD800..0xDC00).contains(&c) {
            let at = self.at;
            if self.eat_text("\\u")
                && let Some(d) = self.hex(4)
                && (0xDC00..0xE000).contains(&d)
            {
                return Some(0x10000 + ((c - 0xD800) << 10) + d - 0xDC00);
            }
            self.at = at;
        }
        Some(c)
    }

    fn escape(&mut self) -> P<Node> {
        let ignore = self.ignore;
        if self.eat(b'b') {
            return Ok(Node::Word { not: false, ignore });
        }
        if self.eat(b'B') {
            return Ok(Node::Word { not: true, ignore });
        }
        if self.named && self.eat(b'k') {
            if !self.eat(b'<') {
                return bad("the name of a group is missing");
            }
            return Ok(Node::BackName(self.name()?, ignore));
        }
        if let Some(49..=57) = self.t.get(self.at) {
            let at = self.at;
            let n = self.number().unwrap_or(0);
            if self.unicode {
                if n > self.total {
                    return bad("there is no group with this number");
                }
                return Ok(Node::Back(vec![n], ignore));
            }
            if n <= self.total {
                return Ok(Node::Back(vec![n], ignore));
            }
            self.at = at;
        }
        Ok(match self.char_escape(false)? {
            Atom::Char(c) => Node::Char(c, ignore),
            Atom::Class(c) => self.class_node(c, false)?,
        })
    }

    /// An escape that stands for a character or a class, in brackets or outside.
    fn char_escape(&mut self, in_class: bool) -> P<Atom> {
        let at = self.at;
        let Some(c) = self.next() else {
            return bad("\\ at the end");
        };
        let unit = char::from_u32(c).unwrap_or('\u{FFFD}');
        Ok(Atom::Char(match unit {
            't' => 9,
            'n' => 10,
            'v' => 11,
            'f' => 12,
            'r' => 13,
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => return Ok(Atom::Class(self.simple_class(unit))),
            'p' | 'P' if self.unicode => return self.property(unit == 'P').map(Atom::Class),
            'c' => {
                let letter = self.t.get(self.at).filter(|&u| u < 128).map(|u| u as u8);
                match letter {
                    Some(l)
                        if l.is_ascii_alphabetic()
                            || !self.unicode && in_class && (l.is_ascii_digit() || l == b'_') =>
                    {
                        self.at += 1;
                        l as u32 % 32
                    }
                    _ if self.unicode => return bad("invalid escape"),
                    _ => {
                        self.at = at;
                        b'\\' as u32
                    }
                }
            }
            '0' if !matches!(self.t.get(self.at), Some(48..=57)) => 0,
            '0'..='7' if !self.unicode => {
                let mut v = c - 48;
                for _ in 0..2 {
                    match self.t.get(self.at) {
                        Some(d @ 48..=55) if v * 8 + d as u32 - 48 <= 255 => {
                            v = v * 8 + d as u32 - 48;
                            self.at += 1;
                        }
                        _ => break,
                    }
                }
                v
            }
            'x' => match self.hex(2) {
                Some(v) => v,
                None if self.unicode => return bad("invalid escape"),
                None => c,
            },
            'u' => match self.unicode_escape(self.unicode) {
                Some(v) => v,
                None if self.unicode => return bad("invalid Unicode escape"),
                None => c,
            },
            '-' if self.unicode && in_class => c,
            _ if self.unicode => {
                let punctuation =
                    self.sets && in_class && c < 128 && b"&-!#%,:;<=>@`~".contains(&(c as u8));
                if !is_syntax(c) && !punctuation {
                    return bad("invalid escape");
                }
                c
            }
            'k' if self.named => return bad("invalid escape"),
            _ => c,
        }))
    }

    fn simple_class(&self, c: char) -> Class {
        let mut r: Vec<(u32, u32)> = match c.to_ascii_lowercase() {
            'd' => vec![(48, 57)],
            's' => vec![
                (9, 13),
                (32, 32),
                (0xA0, 0xA0),
                (0x1680, 0x1680),
                (0x2000, 0x200A),
                (0x2028, 0x2029),
                (0x202F, 0x202F),
                (0x205F, 0x205F),
                (0x3000, 0x3000),
                (0xFEFF, 0xFEFF),
            ],
            _ => vec![(48, 57), (65, 90), (95, 95), (97, 122)],
        };
        if c.eq_ignore_ascii_case(&'w') && self.unicode && self.ignore {
            r.extend([(0x17F, 0x17F), (0x212A, 0x212A)]);
        }
        let s = Set::from_ranges(r);
        Class::of(&if c.is_ascii_uppercase() { s.not() } else { s })
    }

    /// `\p{...}`
    fn property(&mut self, not: bool) -> P<Class> {
        if !self.eat(b'{') {
            return bad("invalid property");
        }
        let from = self.at;
        while self.t.get(self.at).is_some_and(|u| u != b'}' as u16) {
            self.at += 1;
        }
        let text = self.t.slice(from, self.at).to_rust();
        if !self.eat(b'}') {
            return bad("invalid property");
        }
        let set = match text.split_once('=') {
            Some(("General_Category" | "gc", v)) => category(v),
            Some(("Script" | "sc", v)) => PropertyParser::<Script>::new()
                .get_strict(v)
                .map(|s| of_ranges(CodePointMapData::<Script>::new().iter_ranges_for_value(s))),
            Some(("Script_Extensions" | "scx", v)) => PropertyParser::<Script>::new()
                .get_strict(v)
                .map(|s| of_ranges(ScriptWithExtensions::new().get_script_extensions_ranges(s))),
            Some(_) => None,
            None => category(&text).or_else(|| match text.as_str() {
                "Any" => Some(Set::from_ranges(vec![(0, MAX)])),
                "Assigned" => category("Unassigned").map(|s| s.not()),
                "ASCII" => Some(Set::from_ranges(vec![(0, 127)])),
                // The only short name that ICU leaves out.
                "space" => Some(of_ranges(
                    CodePointSetData::new::<WhiteSpace>().iter_ranges(),
                )),
                _ => CodePointSetData::new_for_ecma262(text.as_bytes())
                    .map(|s| of_ranges(s.iter_ranges())),
            }),
        };
        if let Some(s) = set {
            // With `i`, `\P` leaves out all forms of the letters under `v`.
            let s = if self.sets && self.ignore {
                s.closed(true)
            } else {
                s
            };
            return Ok(Class::of(&if not { s.not() } else { s }));
        }
        if self.sets
            && !not
            && let Some(c) = emoji(&text)
        {
            return Ok(c);
        }
        bad("unknown property")
    }

    fn class_node(&self, c: Class, not: bool) -> P<Node> {
        let mut set = c.set();
        if not {
            if !c.strings.is_empty() {
                return bad("a class with strings cannot be negated");
            }
            if self.ignore {
                // What has no form in the set.
                let all = set.closed(self.unicode);
                return Ok(Node::Set(all.not(), false));
            }
            set = set.not();
        }
        let node = Node::Set(set, self.ignore);
        if c.strings.is_empty() {
            return Ok(node);
        }
        // The longest strings are tried first.
        let mut strings = c.strings;
        strings.sort_by_key(|s| std::cmp::Reverse(s.len()));
        strings.dedup();
        let mut all = Vec::new();
        let mut empty = false;
        for s in strings {
            if s.is_empty() {
                empty = true;
            } else {
                all.push(Node::Cat(
                    s.into_iter().map(|c| Node::Char(c, self.ignore)).collect(),
                ));
            }
        }
        all.push(node);
        if empty {
            all.push(Node::Empty);
        }
        Ok(Node::Alt(all))
    }

    fn class(&mut self) -> P<Node> {
        let not = self.eat(b'^');
        let c = if self.sets {
            self.set_class(not)?
        } else {
            self.old_class()?
        };
        self.class_node(c, not)
    }

    /// The inside of a class without the flag `v`.
    fn old_class(&mut self) -> P<Class> {
        let mut out = Class::default();
        loop {
            let Some(c) = self.next() else {
                return bad("a class does not end");
            };
            if c == b']' as u32 {
                return Ok(out);
            }
            let from = self.old_atom(c)?;
            if self.peek() != Some(b'-' as u32)
                || self.t.get(self.at + 1).is_none_or(|u| u == b']' as u16)
            {
                match from {
                    Atom::Char(c) => out.ranges.push((c, c)),
                    Atom::Class(c) => out.ranges.extend(c.ranges),
                }
                continue;
            }
            self.at += 1;
            let c = self.next().unwrap_or(0);
            let to = self.old_atom(c)?;
            match (from, to) {
                (Atom::Char(a), Atom::Char(b)) => {
                    if a > b {
                        return bad("a range is out of order");
                    }
                    out.ranges.push((a, b));
                }
                (a, b) => {
                    if self.unicode {
                        return bad("a class cannot be part of a range");
                    }
                    for x in [a, Atom::Char(b'-' as u32), b] {
                        match x {
                            Atom::Char(c) => out.ranges.push((c, c)),
                            Atom::Class(c) => out.ranges.extend(c.ranges),
                        }
                    }
                }
            }
        }
    }

    fn old_atom(&mut self, c: u32) -> P<Atom> {
        if c != b'\\' as u32 {
            return Ok(Atom::Char(c));
        }
        if self.eat(b'b') {
            return Ok(Atom::Char(8));
        }
        self.char_escape(true)
    }

    /// The inside of a class with the flag `v`, which knows nested classes, `--` and `&&`.
    fn set_class(&mut self, not: bool) -> P<Class> {
        if !self.stack.ok() {
            return bad("too deeply nested");
        }
        let mut out = Class::default();
        if self.eat(b']') {
            return Ok(out);
        }
        let first = self.operand()?;
        let fold = |c: Class, p: &Self| {
            if p.ignore {
                Class {
                    ranges: c.set().closed(true).ranges().collect(),
                    strings: c
                        .strings
                        .iter()
                        .map(|s| s.iter().map(|&c| fold::canonical(c, true)).collect())
                        .collect(),
                }
            } else {
                c
            }
        };
        if self.eat_text("--") {
            out = fold(self.no_range(first), self);
            loop {
                let o = self.operand()?;
                let o = fold(self.no_range(o), self);
                out.ranges = out.set().and(&o.set().not()).ranges().collect();
                out.strings.retain(|s| !o.strings.contains(s));
                if self.eat(b']') {
                    break;
                }
                if !self.eat_text("--") {
                    return bad("only -- can follow in this class");
                }
            }
        } else if self.at_and() {
            self.at += 2;
            out = fold(self.no_range(first), self);
            loop {
                if self.peek() == Some(b'&' as u32) {
                    return bad("too many & in a class");
                }
                let o = self.operand()?;
                let o = fold(self.no_range(o), self);
                out.ranges = out.set().and(&o.set()).ranges().collect();
                out.strings.retain(|s| o.strings.contains(s));
                if self.eat(b']') {
                    break;
                }
                if !self.eat_text("&&") {
                    return bad("only && can follow in this class");
                }
            }
        } else {
            let mut atom = first;
            loop {
                if let Atom::Char(a) = atom
                    && self.t.get(self.at) == Some(b'-' as u16)
                {
                    if self.eat_text("--") {
                        return bad("-- cannot follow here");
                    }
                    self.at += 1;
                    let Atom::Char(b) = self.operand()? else {
                        return bad("a class cannot be part of a range");
                    };
                    if a > b {
                        return bad("a range is out of order");
                    }
                    out.ranges.push((a, b));
                } else {
                    let c = self.no_range(atom);
                    out.ranges.extend(c.ranges);
                    out.strings.extend(c.strings);
                }
                if self.eat(b']') {
                    break;
                }
                if self.at_and() || self.eat_text("--") {
                    return bad("two operators cannot be mixed in a class");
                }
                atom = self.operand()?;
            }
        }
        if not && !out.strings.is_empty() {
            return bad("a class with strings cannot be negated");
        }
        Ok(out)
    }

    fn at_and(&self) -> bool {
        self.at + 2 <= self.t.len() && self.t.slice(self.at, self.at + 2).is("&&")
    }

    fn no_range(&self, a: Atom) -> Class {
        match a {
            Atom::Char(c) => Class {
                ranges: vec![(c, c)],
                strings: Vec::new(),
            },
            Atom::Class(c) => c,
        }
    }

    fn operand(&mut self) -> P<Atom> {
        let Some(c) = self.next() else {
            return bad("a class does not end");
        };
        match char::from_u32(c).unwrap_or('\u{FFFD}') {
            '[' => {
                let not = self.eat(b'^');
                let c = self.set_class(not)?;
                if not {
                    let s = if self.ignore {
                        c.set().closed(true)
                    } else {
                        c.set()
                    };
                    return Ok(Atom::Class(Class::of(&s.not())));
                }
                Ok(Atom::Class(c))
            }
            '\\' => {
                if self.eat(b'b') {
                    return Ok(Atom::Char(8));
                }
                if self.eat_text("q{") {
                    return self.strings().map(Atom::Class);
                }
                self.char_escape(true)
            }
            '(' | ')' | ']' | '{' | '}' | '/' | '-' | '|' => {
                bad("this character needs a \\ in a class")
            }
            _ => {
                let double = c < 128
                    && b"&!#$%*+,.:;<=>?@^`~".contains(&(c as u8))
                    && self.peek() == Some(c);
                if double {
                    return bad("this pair of characters is reserved in a class");
                }
                Ok(Atom::Char(c))
            }
        }
    }

    /// `\q{one|two}`
    fn strings(&mut self) -> P<Class> {
        let mut out = Class::default();
        let mut s = Vec::new();
        loop {
            let Some(c) = self.next() else {
                return bad("a list of strings does not end");
            };
            let c = match char::from_u32(c).unwrap_or('\u{FFFD}') {
                '|' | '}' => {
                    let s = std::mem::take(&mut s);
                    match s[..] {
                        [c] => out.ranges.push((c, c)),
                        _ => out.strings.push(s),
                    }
                    if c == b'}' as u32 {
                        return Ok(out);
                    }
                    continue;
                }
                '\\' => {
                    if self.eat(b'b') {
                        8
                    } else {
                        match self.char_escape(true)? {
                            Atom::Char(c) => c,
                            Atom::Class(_) => return bad("a class cannot be part of a string"),
                        }
                    }
                }
                '(' | ')' | '[' | ']' | '{' | '/' | '-' => {
                    return bad("this character needs a \\ in a class");
                }
                _ => c,
            };
            s.push(c);
        }
    }
}

fn of_ranges(all: impl Iterator<Item = std::ops::RangeInclusive<u32>>) -> Set {
    Set::from_ranges(all.map(|r| (*r.start(), *r.end())).collect())
}

fn category(name: &str) -> Option<Set> {
    let g = PropertyParser::<GeneralCategoryGroup>::new().get_strict(name)?;
    Some(of_ranges(
        CodePointMapData::<GeneralCategory>::new().iter_ranges_for_group(g),
    ))
}

/// Properties of strings. Only those that need no big tables.
fn emoji(name: &str) -> Option<Class> {
    if name != "Emoji_Keycap_Sequence" {
        return None;
    }
    let strings = "#*0123456789"
        .bytes()
        .map(|b| vec![b as u32, 0xFE0F, 0x20E3])
        .collect();
    Some(Class {
        ranges: Vec::new(),
        strings,
    })
}
