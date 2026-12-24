use std::borrow::Cow;

/// All named character references, one per line and sorted: the name, then `;` or, for
/// old names that also work without a semicolon, `,`, then the value.
/// Written by `tools/gen_entities.py`. It is read in place, so it needs no heap memory.
const TABLE: &str = include_str!("entities.txt");
const COUNT: usize = 2125;
/// Start of each line in `TABLE`.
static LINES: [u16; COUNT] = line_starts();
const LONGEST_NAME: usize = 31;
const LONGEST_LEGACY_NAME: usize = 6;

const fn line_starts() -> [u16; COUNT] {
    let bytes = TABLE.as_bytes();
    let mut lines = [0; COUNT];
    let (mut at, mut line) = (0, 0);
    while at < bytes.len() {
        lines[line] = at as u16;
        line += 1;
        while bytes[at] != b';' && bytes[at] != b',' {
            at += 1;
        }
        // The value has at least one character, and it can be a line feed itself.
        at += 2;
        while bytes[at] != b'\n' {
            at += 1;
        }
        at += 1;
    }
    assert!(line == COUNT && at <= u16::MAX as usize);
    lines
}

/// Value of a name, and whether it works without a semicolon.
fn find(name: &str) -> Option<(&'static str, bool)> {
    let parts = |line: usize| {
        let start = usize::from(LINES[line]);
        let end = LINES.get(line + 1).map_or(TABLE.len(), |n| (*n).into()) - 1;
        let text = &TABLE[start..end];
        text.split_at(text.find([';', ',']).unwrap_or(0))
    };
    let (mut low, mut high) = (0, COUNT);
    while low < high {
        let middle = low.midpoint(high);
        let (key, value) = parts(middle);
        match key.cmp(name) {
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
            std::cmp::Ordering::Equal => return Some((&value[1..], value.starts_with(','))),
        }
    }
    None
}

/// Turns a piece of the input into token text: fixes line ends, and optionally replaces
/// NUL characters. Doing this here avoids a cleaned copy of the whole page.
pub fn clean(raw: &str, replace_nul: bool) -> Cow<'_, str> {
    let special = |b: u8| b == b'\r' || replace_nul && b == 0;
    if !raw.bytes().any(special) {
        return raw.into();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.bytes().position(special) {
        out.push_str(&rest[..at]);
        let used = if rest.as_bytes()[at] == 0 {
            out.push('\u{fffd}');
            1
        } else {
            out.push('\n');
            1 + usize::from(rest[at + 1..].starts_with('\n'))
        };
        rest = &rest[at + used..];
    }
    out.push_str(rest);
    out.into()
}

/// Like [`clean`], and also replaces character references.
pub fn decode(raw: &str, replace_nul: bool, in_attribute: bool) -> Cow<'_, str> {
    let Some(first) = raw.find('&') else {
        return clean(raw, replace_nul);
    };
    let mut out = String::with_capacity(raw.len());
    out.push_str(&clean(&raw[..first], replace_nul));
    let mut rest = &raw[first..];
    while !rest.is_empty() {
        // `rest` starts with "&" here.
        let used = reference(rest, in_attribute, &mut out);
        let end = rest[used..].find('&').map_or(rest.len(), |at| at + used);
        out.push_str(&clean(&rest[used..end], replace_nul));
        rest = &rest[end..];
    }
    out.into()
}

/// Reads the reference at the start of `text` and writes its value. Returns the number
/// of bytes read, which is 1 when the `&` is only an `&`.
fn reference(text: &str, in_attribute: bool, out: &mut String) -> usize {
    let body = &text[1..];
    if let Some(number) = body.strip_prefix('#')
        && let Some((char, len)) = numeric(number)
    {
        out.push(char);
        return 2 + len;
    }
    // One more than the longest name, so that a longer word is not cut to a valid one.
    let len = body
        .bytes()
        .take(LONGEST_NAME + 1)
        .take_while(u8::is_ascii_alphanumeric)
        .count();
    if body.as_bytes().get(len) == Some(&b';')
        && let Some((value, _)) = find(&body[..len])
    {
        out.push_str(value);
        return len + 2;
    }
    // Without a semicolon only the old names count, and the longest one wins.
    for short in (2..=len.min(LONGEST_LEGACY_NAME)).rev() {
        if let Some((value, true)) = find(&body[..short]) {
            // "?a=1&copy=2" in a link is not a reference.
            let next = body.as_bytes().get(short);
            if in_attribute && next.is_some_and(|b| *b == b'=' || b.is_ascii_alphanumeric()) {
                break;
            }
            out.push_str(value);
            return short + 1;
        }
    }
    out.push('&');
    1
}

/// Reads a number after `&#`; returns its character and length.
fn numeric(text: &str) -> Option<(char, usize)> {
    let (digits, radix) = match text.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16),
        None => (text, 10),
    };
    let len = digits
        .bytes()
        .take_while(|b| char::from(*b).is_digit(radix))
        .count();
    if len == 0 {
        return None;
    }
    // A number that does not fit is out of range as well.
    let value = u32::from_str_radix(&digits[..len], radix).unwrap_or(u32::MAX);
    let char = match value {
        0 => '\u{fffd}',
        0x80..=0x9f => WINDOWS_1252[value as usize - 0x80],
        _ => char::from_u32(value).unwrap_or('\u{fffd}'),
    };
    let semicolon = usize::from(digits[len..].starts_with(';'));
    Some((char, text.len() - digits.len() + len + semicolon))
}

/// Old pages use these numbers as if they were windows-1252 bytes.
#[rustfmt::skip]
const WINDOWS_1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

#[cfg(test)]
mod tests {
    use super::*;

    fn text(raw: &str) -> String {
        decode(raw, false, false).into_owned()
    }

    #[test]
    fn table_is_sorted_and_limits_are_right() {
        let names: Vec<_> = LINES
            .iter()
            .map(|start| {
                let line = &TABLE[usize::from(*start)..];
                line.split_at(line.find([';', ',']).unwrap())
            })
            .collect();
        assert!(names.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(names.iter().all(|(name, _)| name.len() <= LONGEST_NAME));
        assert!(
            names
                .iter()
                .all(|(name, rest)| rest.starts_with(';') || name.len() <= LONGEST_LEGACY_NAME)
        );
    }

    #[test]
    fn decodes_references() {
        assert_eq!(text("a &amp; b &#304;&#x131;"), "a & b İı");
        assert_eq!(text("&copy2024 &unknown; & x"), "©2024 &unknown; & x");
        assert_eq!(text("&notit; &notin; &NewLine;&Tab;"), "¬it; ∉ \n\t");
        assert_eq!(text("&#0;&#xD800;&#99999999999;"), "\u{fffd}".repeat(3));
        assert_eq!(text("&#128;&#x00000041"), "€A");
        assert_eq!(text("&#;&#x;&"), "&#;&#x;&");
        assert_eq!(text("&CounterClockwiseContourIntegral;"), "∳");
        assert_eq!(text("&CounterClockwiseContourIntegralx;").len(), 34);
        assert_eq!(decode("?a=1&copy=2&amp;b", false, true), "?a=1&copy=2&b");
    }

    #[test]
    fn cleans_line_ends_and_nul() {
        assert_eq!(clean("a\r\nb\rc\r\r\n\0", false), "a\nb\nc\n\n\0");
        assert_eq!(clean("\0a", true), "\u{fffd}a");
        // A written reference is not a line end of the file.
        assert_eq!(text("&#13;\r\n"), "\r\n");
        assert!(matches!(clean("plain", true), Cow::Borrowed(_)));
    }
}
