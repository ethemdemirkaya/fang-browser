//! `counter-reset`, `counter-increment` and `counter-set`, and how numbers are written.

use crate::style::{ListStyle, Style};
use crate::value::number;

/// Counters that exist at the same time. A page that nests more of them gets no new ones.
const MAX_COUNTERS: usize = 256;

struct Counter {
    name: Box<str>,
    /// Number of elements around the one that made it. It lives as long as they are open.
    depth: usize,
    value: i32,
}

/// All counters at the current place of the document.
#[derive(Default)]
pub(crate) struct Counters {
    list: Vec<Counter>,
}

/// Reads `name 3 other` into pairs.
fn pairs(text: &str, missing: i32) -> Vec<(&str, i32)> {
    let mut out: Vec<(&str, i32)> = Vec::new();
    for word in text.split_ascii_whitespace() {
        match (number(word), out.last_mut()) {
            (Some(value), Some(last)) => last.1 = value as i32,
            (None, _) if word != "none" => out.push((word, missing)),
            _ => {}
        }
    }
    out
}

impl Counters {
    /// Goes to an element, and does what its style asks for.
    pub fn enter(&mut self, style: &Style, depth: usize) {
        while self.list.last().is_some_and(|last| last.depth > depth) {
            self.list.pop();
        }
        let Some(wanted) = &style.rare().counters else {
            return;
        };
        for (name, value) in pairs(&wanted.reset, 0) {
            let mut own = self.list.iter_mut().rev();
            let mut own = own.by_ref().take_while(|counter| counter.depth == depth);
            match own.find(|counter| &*counter.name == name) {
                Some(counter) => counter.value = value,
                None => self.add(name, depth, value),
            }
        }
        for (name, step) in pairs(&wanted.increment, 1) {
            if let Some(counter) = self.get_mut(name, depth) {
                counter.value = counter.value.saturating_add(step);
            }
        }
        for (name, value) in pairs(&wanted.set, 0) {
            if let Some(counter) = self.get_mut(name, depth) {
                counter.value = value;
            }
        }
    }

    fn add(&mut self, name: &str, depth: usize, value: i32) {
        if self.list.len() < MAX_COUNTERS {
            self.list.push(Counter {
                name: name.into(),
                depth,
                value,
            });
        }
    }

    /// The innermost counter with this name, which is made if there is none.
    fn get_mut(&mut self, name: &str, depth: usize) -> Option<&mut Counter> {
        if !self.list.iter().any(|counter| &*counter.name == name) {
            self.add(name, depth, 0);
        }
        let mut found = self.list.iter_mut().rev();
        found.find(|counter| &*counter.name == name)
    }

    /// The text of `counter(name, style)`, or with `between` of `counters(name, between, style)`.
    pub fn text(&self, name: &str, between: Option<&str>, style: &str) -> String {
        let write = |value| match style {
            "decimal-leading-zero" if (0..10).contains(&value) => format!("0{value}"),
            _ => ListStyle::parse(style)
                .unwrap_or(ListStyle::Decimal)
                .number(value),
        };
        let mut same = self.list.iter().filter(|counter| &*counter.name == name);
        let mut found: Vec<String> = match between {
            Some(_) => same.map(|counter| write(counter.value)).collect(),
            None => same
                .next_back()
                .map(|counter| write(counter.value))
                .into_iter()
                .collect(),
        };
        if found.is_empty() {
            found.push(write(0));
        }
        found.join(between.unwrap_or(""))
    }
}

impl ListStyle {
    pub(crate) fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "none" => Self::None,
            "disc" => Self::Disc,
            "circle" => Self::Circle,
            "square" => Self::Square,
            "decimal" | "decimal-leading-zero" => Self::Decimal,
            "lower-alpha" | "lower-latin" => Self::LowerAlpha,
            "upper-alpha" | "upper-latin" => Self::UpperAlpha,
            "lower-roman" => Self::LowerRoman,
            "upper-roman" => Self::UpperRoman,
            _ => return None,
        })
    }

    /// Writes a number in this style, or the sign that stands for all numbers.
    pub fn number(self, value: i32) -> String {
        match self {
            Self::None => String::new(),
            Self::Disc => "•".into(),
            Self::Circle => "◦".into(),
            Self::Square => "▪".into(),
            Self::Decimal => value.to_string(),
            Self::LowerAlpha => letters(value, 'a'),
            Self::UpperAlpha => letters(value, 'A'),
            Self::LowerRoman => roman(value),
            Self::UpperRoman => roman(value).to_uppercase(),
        }
    }
}

/// 1 is a, 26 is z, 27 is aa.
fn letters(number: i32, first: char) -> String {
    let mut rest = number;
    let mut out = Vec::new();
    while rest > 0 {
        rest -= 1;
        out.push((first as u8 + (rest % 26) as u8) as char);
        rest /= 26;
    }
    if out.is_empty() {
        return number.to_string();
    }
    out.iter().rev().collect()
}

fn roman(number: i32) -> String {
    if !(1..4000).contains(&number) {
        return number.to_string();
    }
    const DIGITS: [(i32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut rest = number;
    let mut out = String::new();
    for (value, digit) in DIGITS {
        while rest >= value {
            out.push_str(digit);
            rest -= value;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers() {
        let write = |style: ListStyle, value| style.number(value);
        assert_eq!(write(ListStyle::LowerAlpha, 27), "aa");
        assert_eq!(write(ListStyle::UpperRoman, 1994), "MCMXCIV");
        assert_eq!(write(ListStyle::LowerRoman, 0), "0");
    }

    #[test]
    fn reads_pairs() {
        assert_eq!(pairs("a 3 b c -1", 1), [("a", 3), ("b", 1), ("c", -1)]);
        assert_eq!(pairs("none", 1), []);
        assert_eq!(pairs("7", 1), []);
    }
}
