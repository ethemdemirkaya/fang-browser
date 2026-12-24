//! What a certificate says, for the person who wants to know who runs a site.
//!
//! Only certificates that `rustls` has already checked are read here, and nothing is decided
//! with the result. So this reads the few fields it needs and gives up on anything unusual.

/// The certificate of a site, in short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    /// The organisation, or else the host name.
    pub subject: String,
    pub issuer: String,
    /// Valid until then, in seconds since 1970.
    pub expires: u64,
}

const INTEGER: u8 = 0x02;
const OID: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
const UTC_TIME: u8 = 0x17;
const LONG_TIME: u8 = 0x18;
/// The version, which old certificates leave out.
const VERSION: u8 = 0xa0;

const COMMON_NAME: &[u8] = &[0x55, 4, 3];
const ORGANISATION: &[u8] = &[0x55, 4, 10];

/// Splits the first value off: its tag, its content, and what follows.
fn split(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&[tag, first], rest) = der.split_first_chunk()?;
    let (length, rest) = match first {
        0..=0x7f => (usize::from(first), rest),
        // The length itself takes one to four bytes.
        0x81..=0x84 => {
            let (bytes, rest) = rest.split_at_checked(usize::from(first & 0x7f))?;
            let length = bytes
                .iter()
                .fold(0_u64, |sum, byte| sum << 8 | u64::from(*byte));
            (usize::try_from(length).ok()?, rest)
        }
        _ => return None,
    };
    let (content, rest) = rest.split_at_checked(length)?;
    Some((tag, content, rest))
}

/// Takes the first value, which must have this tag.
fn take<'a>(der: &mut &'a [u8], wanted: u8) -> Option<&'a [u8]> {
    let (tag, content, rest) = split(der)?;
    *der = rest;
    (tag == wanted).then_some(content)
}

impl Certificate {
    pub(crate) fn read(der: &[u8]) -> Option<Self> {
        let mut whole = der;
        let mut certificate = take(&mut whole, SEQUENCE)?;
        let mut fields = take(&mut certificate, SEQUENCE)?;
        if fields.first() == Some(&VERSION) {
            take(&mut fields, VERSION)?;
        }
        take(&mut fields, INTEGER)?; // the serial number
        take(&mut fields, SEQUENCE)?; // how it is signed
        let issuer = name(take(&mut fields, SEQUENCE)?)?;
        let mut validity = take(&mut fields, SEQUENCE)?;
        let (_, _, end) = split(validity)?;
        validity = end;
        let (tag, time, _) = split(validity)?;
        Some(Self {
            subject: name(take(&mut fields, SEQUENCE)?).unwrap_or_default(),
            issuer,
            expires: seconds(tag, time)?,
        })
    }
}

/// The organisation in a name, or else the common name.
fn name(mut parts: &[u8]) -> Option<String> {
    let mut common = None;
    while !parts.is_empty() {
        let mut set = take(&mut parts, SET)?;
        let mut pair = take(&mut set, SEQUENCE)?;
        let kind = take(&mut pair, OID)?;
        let (tag, text, _) = split(pair)?;
        if kind == ORGANISATION {
            return Some(string(tag, text));
        }
        if kind == COMMON_NAME {
            common = Some(string(tag, text));
        }
    }
    common
}

/// Text in one of the kinds that names use. It is only shown, so odd characters go.
fn string(tag: u8, bytes: &[u8]) -> String {
    let text = match tag {
        // UTF-16
        0x1e => {
            let (pairs, _) = bytes.as_chunks::<2>();
            let units: Vec<_> = pairs.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}

/// `YYMMDDhhmmssZ`, or the same with four digits for the year.
fn seconds(tag: u8, text: &[u8]) -> Option<u64> {
    let digits = text.strip_suffix(b"Z")?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let (year, rest) = match (tag, digits.len()) {
        (UTC_TIME, 12) => {
            let year = number(&digits[..2]);
            (
                if year < 50 { 2000 + year } else { 1900 + year },
                &digits[2..],
            )
        }
        (LONG_TIME, 14) => (number(&digits[..4]), &digits[4..]),
        _ => return None,
    };
    let mut parts = rest.chunks(2).map(number);
    let mut next = || parts.next().unwrap_or(0);
    let (month, day) = (next(), next());
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year < 1970 {
        return None;
    }
    let days = crate::date::days_since_1970(year as i64, month as i64, day as i64);
    Some(days as u64 * 86_400 + next() * 3600 + next() * 60 + next())
}

fn number(digits: &[u8]) -> u64 {
    let digits = digits.iter().map(|digit| u64::from(digit - b'0'));
    digits.fold(0, |sum, digit| sum * 10 + digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match content.len() {
            length @ 0..0x80 => out.push(length as u8),
            length => out.extend([0x82, (length >> 8) as u8, length as u8]),
        }
        out.extend(content);
        out
    }

    fn name_of(pairs: &[(&[u8], &str)]) -> Vec<u8> {
        let parts = pairs.iter().map(|(kind, text)| {
            let pair = [value(OID, kind), value(0x0c, text.as_bytes())].concat();
            value(SET, &value(SEQUENCE, &pair))
        });
        value(SEQUENCE, &parts.collect::<Vec<_>>().concat())
    }

    fn certificate(end: (u8, &str)) -> Vec<u8> {
        let fields = [
            value(VERSION, &value(INTEGER, &[2])),
            value(INTEGER, &[7; 20]),
            value(SEQUENCE, &[]),
            name_of(&[(COMMON_NAME, "R3"), (ORGANISATION, "Işık CA")]),
            value(
                SEQUENCE,
                &[
                    value(UTC_TIME, b"200101000000Z"),
                    value(end.0, end.1.as_bytes()),
                ]
                .concat(),
            ),
            name_of(&[(COMMON_NAME, "a.test")]),
            value(SEQUENCE, &[1; 300]),
        ];
        value(SEQUENCE, &value(SEQUENCE, &fields.concat()))
    }

    #[test]
    fn reads_names_and_the_end() {
        let read = |end| Certificate::read(&certificate(end));
        let want = Certificate {
            subject: "a.test".into(),
            issuer: "Işık CA".into(),
            expires: 951_782_400 + 3661,
        };
        assert_eq!(read((UTC_TIME, "000229010101Z")), Some(want.clone()));
        assert_eq!(read((LONG_TIME, "20000229010101Z")), Some(want));
        for end in [
            (UTC_TIME, "0002290101Z"),
            (UTC_TIME, "001329010101Z"),
            (LONG_TIME, "0000229010101+"),
        ] {
            assert_eq!(read(end), None, "{end:?}");
        }
    }

    #[test]
    fn survives_damaged_certificates() {
        let good = certificate((UTC_TIME, "301231235959Z"));
        for end in 0..good.len() {
            assert_eq!(Certificate::read(&good[..end]), None);
        }
        for at in 0..good.len().min(150) {
            for change in [0, 0x7f, 0x80, 0x84, 0xff] {
                let mut bad = good.clone();
                bad[at] = change;
                let _ = Certificate::read(&bad);
            }
        }
    }
}
