//! Dates in headers. Servers write them in many ways, so this reads them loosely, as
//! RFC 6265 describes.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970.
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// Reads dates like `Sun, 06 Nov 1994 08:49:37 GMT`. Dates before 1970 become 0.
pub(crate) fn parse(text: &str) -> Option<u64> {
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    let words = text.split(|c: char| {
        matches!(c, '\t' | ' '..='/' | ';'..='@' | '['..='`' | '{'..='~') && c != ':'
    });
    for word in words.filter(|word| !word.is_empty()) {
        if time.is_none() && word.contains(':') {
            time = clock(word);
        } else if day.is_none() && leading_number(word, 1..=2).is_some() {
            day = leading_number(word, 1..=2);
        } else if month.is_none() && month_of(word).is_some() {
            month = month_of(word);
        } else if year.is_none() {
            year = leading_number(word, 2..=4);
        }
    }
    let (time, day, month, year) = (time?, day?, month?, year?);
    let year = match year {
        70..=99 => year + 1900,
        0..=69 => year + 2000,
        _ => year,
    };
    if !(1..=31).contains(&day) || year < 1601 {
        return None;
    }
    let days = days_since_1970(year as i64, month, day as i64);
    Some(u64::try_from(days * 86400 + time).unwrap_or(0))
}

fn leading_number(word: &str, digits: std::ops::RangeInclusive<usize>) -> Option<u32> {
    let end = word
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(word.len());
    if !digits.contains(&end) {
        return None;
    }
    word[..end].parse().ok()
}

fn clock(word: &str) -> Option<i64> {
    let mut parts = word.split(':');
    let mut next = |max| {
        leading_number(parts.next()?, 1..=2)
            .filter(|value| *value <= max)
            .map(i64::from)
    };
    Some(next(23)? * 3600 + next(59)? * 60 + next(59)?)
}

fn month_of(word: &str) -> Option<i64> {
    const NAMES: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let start = word.get(..3)?.to_ascii_lowercase();
    Some(NAMES.iter().position(|name| *name == start)? as i64 + 1)
}

/// Counts years from March, so that the leap day comes last.
pub(crate) fn days_since_1970(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year = year.rem_euclid(400);
    let day = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn reads_dates() {
        for text in [
            "Sun, 06 Nov 1994 08:49:37 GMT",
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
        ] {
            assert_eq!(parse(text), Some(784_111_777), "{text}");
        }
        assert_eq!(parse("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse("Mon, 01 Jan 1900 00:00:00 GMT"), Some(0));
        assert_eq!(parse("Thu, 29 Feb 2024 00:00:01 GMT"), Some(1_709_164_801));
        for text in [
            "",
            "0",
            "-1",
            "never",
            "32 Jan 2020 00:00:00",
            "1 Jan 2020 25:00:00",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
