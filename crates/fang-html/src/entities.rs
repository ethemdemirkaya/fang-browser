/// Common named character references. The full list has more than 2000 names.
const NAMED: &[(&str, &str)] = &[
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("apos", "'"),
    ("nbsp", "\u{a0}"),
    ("copy", "©"),
    ("reg", "®"),
    ("trade", "™"),
    ("hellip", "…"),
    ("mdash", "—"),
    ("ndash", "–"),
    ("lsquo", "‘"),
    ("rsquo", "’"),
    ("ldquo", "“"),
    ("rdquo", "”"),
    ("laquo", "«"),
    ("raquo", "»"),
    ("bull", "•"),
    ("middot", "·"),
    ("times", "×"),
    ("larr", "←"),
    ("rarr", "→"),
    ("uarr", "↑"),
    ("darr", "↓"),
    ("deg", "°"),
    ("euro", "€"),
    ("pound", "£"),
    ("sect", "§"),
    ("para", "¶"),
    ("shy", "\u{ad}"),
    ("zwnj", "\u{200c}"),
    ("zwj", "\u{200d}"),
    ("ouml", "ö"),
    ("Ouml", "Ö"),
    ("uuml", "ü"),
    ("Uuml", "Ü"),
    ("ccedil", "ç"),
    ("Ccedil", "Ç"),
    ("auml", "ä"),
    ("Auml", "Ä"),
    ("eacute", "é"),
    ("egrave", "è"),
    ("szlig", "ß"),
];

/// Names that also work without a closing semicolon.
const NO_SEMICOLON: &[&str] = &["amp", "lt", "gt", "quot", "nbsp", "copy", "reg"];

/// Replaces character references in `text`.
pub fn decode(text: &str, in_attribute: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        match reference(rest, in_attribute) {
            Some((value, used)) => {
                out.push_str(&value);
                rest = &rest[used..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Reads one reference at the start of `text`; returns its value and length.
fn reference(text: &str, in_attribute: bool) -> Option<(String, usize)> {
    let body = &text[1..];
    if let Some(number) = body.strip_prefix('#') {
        let (digits, radix, prefix) = match number.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16, 3),
            None => (number, 10, 2),
        };
        let len = digits
            .find(|c: char| !c.is_digit(radix))
            .unwrap_or(digits.len());
        if len == 0 {
            return None;
        }
        let value = u32::from_str_radix(&digits[..len], radix).unwrap_or(0);
        let char = match value {
            0 => '\u{fffd}',
            _ => char::from_u32(value).unwrap_or('\u{fffd}'),
        };
        let semicolon = usize::from(digits[len..].starts_with(';'));
        return Some((char.into(), prefix + len + semicolon));
    }
    let len = body
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(body.len());
    let name = &body[..len];
    let after = body[len..].chars().next();
    if after == Some(';') {
        let (_, value) = NAMED.iter().find(|(key, _)| *key == name)?;
        return Some(((*value).into(), len + 2));
    }
    // "&copy2024" is a reference in text, but "?a=1&copy=2" is not one in a link.
    let key = NO_SEMICOLON.iter().find(|key| name.starts_with(**key))?;
    if in_attribute && (name.len() > key.len() || after == Some('=')) {
        return None;
    }
    let (_, value) = NAMED.iter().find(|(name, _)| name == key)?;
    Some(((*value).into(), key.len() + 1))
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn decodes_references() {
        assert_eq!(decode("a &amp; b &#304;&#x131;", false), "a & b İı");
        assert_eq!(
            decode("&copy2024 &unknown; & x", false),
            "©2024 &unknown; & x"
        );
        assert_eq!(decode("?a=1&copy=2", true), "?a=1&copy=2");
        assert_eq!(
            decode("&#0;&#xD800;&#99999999999;", false),
            "\u{fffd}".repeat(3)
        );
        assert_eq!(decode("&#;&#x;&", false), "&#;&#x;&");
    }
}
