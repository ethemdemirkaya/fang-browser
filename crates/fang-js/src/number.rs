//! Numbers and text.

use crate::lexer::parse_radix;
use crate::string::Text;

/// Digits without trailing zeros and the place of the point: 0.0125 is ("125", -1).
fn shortest(n: f64) -> (String, i32) {
    let s = format!("{n:e}");
    let (digits, exp) = s.split_once('e').unwrap_or((&s, "0"));
    (digits.replace('.', ""), exp.parse::<i32>().unwrap_or(0) + 1)
}

/// The text of a number, as `String(n)` gives it.
pub(crate) fn to_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n == 0.0 {
        return "0".into();
    }
    if n < 0.0 {
        return format!("-{}", to_string(-n));
    }
    if n.is_infinite() {
        return "Infinity".into();
    }
    if n < 1e15 && n.fract() == 0.0 {
        return (n as u64).to_string();
    }
    let (digits, point) = shortest(n);
    let k = digits.len() as i32;
    if k <= point && point <= 21 {
        return digits + &"0".repeat((point - k) as usize);
    }
    if 0 < point && point <= 21 {
        return format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        );
    }
    if -6 < point && point <= 0 {
        return format!("0.{}{digits}", "0".repeat(-point as usize));
    }
    exponential(&digits, point - 1)
}

fn exponential(digits: &str, e: i32) -> String {
    let sign = if e < 0 { '-' } else { '+' };
    let (first, rest) = digits.split_at(1);
    let dot = if rest.is_empty() { "" } else { "." };
    format!("{first}{dot}{rest}e{sign}{}", e.abs())
}

/// All decimal digits of a positive number, exactly: digits and the place of the point.
fn exact(n: f64) -> (Vec<u8>, i32) {
    let s = format!("{n:.1080}");
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let int = int.trim_start_matches('0');
    let mut digits: Vec<u8> = int.bytes().chain(frac.bytes()).map(|b| b - b'0').collect();
    let zeros = digits.iter().take_while(|&&d| d == 0).count();
    digits.drain(..zeros);
    (digits, int.len() as i32 - zeros as i32)
}

/// The first `count` digits, rounded half up as the language wants it.
fn round(n: f64, count: i32) -> (String, i32) {
    let (mut d, mut point) = exact(n);
    if count < 0 {
        return (String::new(), point);
    }
    let count = count as usize;
    let up = d.get(count).is_some_and(|&x| x >= 5);
    d.resize(count, 0);
    if up {
        let mut i = count;
        loop {
            if i == 0 {
                d.insert(0, 1);
                point += 1;
                if count > 0 {
                    d.pop();
                }
                break;
            }
            i -= 1;
            if d[i] < 9 {
                d[i] += 1;
                break;
            }
            d[i] = 0;
        }
    }
    (d.iter().map(|x| (x + b'0') as char).collect(), point)
}

pub(crate) fn to_fixed(n: f64, places: i32) -> String {
    if n.is_nan() || n.abs() >= 1e21 {
        return to_string(n);
    }
    if n < 0.0 {
        let s = to_fixed(-n, places);
        // -0.0000001 rounds to "-0.00", but -0 itself gives "0.00".
        return format!("-{s}");
    }
    let mut digits = String::new();
    let mut point = 0;
    if n != 0.0 {
        let (_, p) = exact(n);
        (digits, point) = round(n, p + places);
        if p + places < 0 {
            digits.clear();
        } else {
            // Rounding up to the next power of ten makes the number one digit longer.
            while (digits.len() as i32) < point + places {
                digits.push('0');
            }
        }
    }
    // Digits before the point, then `places` after it.
    let want = places as usize;
    let have_int = if digits.is_empty() {
        0
    } else {
        point.max(0) as usize
    };
    let mut all = digits;
    if have_int == 0 {
        let pad = (want + 1).saturating_sub(all.len());
        all.insert_str(0, &"0".repeat(pad));
    }
    let cut = all.len() - want;
    if want == 0 {
        all
    } else {
        format!("{}.{}", &all[..cut], &all[cut..])
    }
}

pub(crate) fn to_exponential(n: f64, places: Option<i32>) -> String {
    if n < 0.0 {
        return format!("-{}", to_exponential(-n, places));
    }
    if n == 0.0 {
        return exponential(&"0".repeat(places.unwrap_or(0) as usize + 1), 0);
    }
    let (digits, point) = match places {
        None => shortest(n),
        Some(p) => round(n, p + 1),
    };
    exponential(&digits, point - 1)
}

pub(crate) fn to_precision(n: f64, p: i32) -> String {
    if n < 0.0 {
        return format!("-{}", to_precision(-n, p));
    }
    let (digits, point) = if n == 0.0 {
        ("0".repeat(p as usize), 1)
    } else {
        round(n, p)
    };
    let e = point - 1;
    if e < -6 || e >= p {
        return exponential(&digits, e);
    }
    if point == p {
        return digits;
    }
    if e >= 0 {
        return format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        );
    }
    format!("0.{}{digits}", "0".repeat(-point as usize))
}

pub(crate) fn to_radix(n: f64, radix: u32) -> String {
    if radix == 10 || !n.is_finite() {
        return to_string(n);
    }
    if n < 0.0 {
        return format!("-{}", to_radix(-n, radix));
    }
    let r = radix as f64;
    let digit = |d: u32| char::from_digit(d, radix).unwrap_or('0');
    let mut int = n.trunc();
    let mut frac = n - int;
    // Digits are given until the number can be told from its neighbours.
    let next = f64::from_bits(n.to_bits() + 1);
    let mut delta = (0.5 * (next - n)).max(f64::from_bits(1));
    let mut after: Vec<u32> = Vec::new();
    if frac >= delta {
        loop {
            frac *= r;
            delta *= r;
            let d = frac as u32;
            after.push(d);
            frac -= d as f64;
            if (frac > 0.5 || frac == 0.5 && d & 1 == 1) && frac + delta > 1.0 {
                // Round up and carry.
                loop {
                    match after.pop() {
                        None => {
                            int += 1.0;
                            break;
                        }
                        Some(d) if d + 1 < radix => {
                            after.push(d + 1);
                            break;
                        }
                        _ => {}
                    }
                }
                break;
            }
            if frac < delta {
                break;
            }
        }
    }
    let mut out = Vec::new();
    while int >= 9007199254740992.0 {
        // The lowest digits are not known any more.
        let q = (int / r).trunc();
        let d = int - q * r;
        out.push(if (0.0..r).contains(&d) {
            digit(d as u32)
        } else {
            '0'
        });
        int = q;
    }
    let mut i = int as u64;
    loop {
        out.push(digit((i % radix as u64) as u32));
        i /= radix as u64;
        if i == 0 {
            break;
        }
    }
    let mut s: String = out.into_iter().rev().collect();
    if !after.is_empty() {
        s.push('.');
        s.extend(after.into_iter().map(digit));
    }
    s
}

/// `Number(text)`
pub(crate) fn parse(text: Text) -> f64 {
    let t = text.trim(true, true);
    if t.is_empty() {
        return 0.0;
    }
    let Text::Latin(b) = t else {
        return parse_wide(t);
    };
    if b.len() < 10 && b.iter().all(|c| c.is_ascii_digit()) {
        return b.iter().fold(0u32, |n, c| n * 10 + (c - b'0') as u32) as f64;
    }
    if b.len() > 2 && b[0] == b'0' {
        let radix = match b[1] | 32 {
            b'x' => 16,
            b'o' => 8,
            b'b' => 2,
            _ => 10,
        };
        if radix != 10 {
            let s: String = b[2..].iter().map(|&c| c as char).collect();
            return if s.chars().all(|c| c.is_digit(radix)) {
                parse_radix(&s, radix)
            } else {
                f64::NAN
            };
        }
    }
    let end = decimal_end(b);
    if end != b.len() {
        return f64::NAN;
    }
    decimal(b)
}

fn parse_wide(t: Text) -> f64 {
    // A narrow number inside a wide string.
    let units = t.to_units();
    if units.iter().any(|&u| u > 127) {
        return f64::NAN;
    }
    let b: Vec<u8> = units.iter().map(|&u| u as u8).collect();
    parse(Text::Latin(&b))
}

fn decimal(b: &[u8]) -> f64 {
    let s: String = b.iter().map(|&c| c as char).collect();
    if s.ends_with("Infinity") {
        return if s.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    s.parse().unwrap_or(f64::NAN)
}

/// How far a decimal number goes. 0 if there is none.
fn decimal_end(b: &[u8]) -> usize {
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let mut i = if matches!(at(0), b'+' | b'-') { 1 } else { 0 };
    if b[i.min(b.len())..].starts_with(b"Infinity") {
        return i + 8;
    }
    let start = i;
    while at(i).is_ascii_digit() {
        i += 1;
    }
    let mut digits = i - start;
    if at(i) == b'.' {
        let dot = i;
        i += 1;
        while at(i).is_ascii_digit() {
            i += 1;
        }
        digits += i - dot - 1;
    }
    if digits == 0 {
        return 0;
    }
    if at(i) | 32 == b'e' {
        let mut k = i + 1;
        if matches!(at(k), b'+' | b'-') {
            k += 1;
        }
        if at(k).is_ascii_digit() {
            while at(k).is_ascii_digit() {
                k += 1;
            }
            i = k;
        }
    }
    i
}

/// `parseFloat`
pub(crate) fn parse_float(text: Text) -> f64 {
    let t = text.trim(true, false);
    let b: Vec<u8> = t
        .units()
        .take_while(|&u| u < 128)
        .map(|u| u as u8)
        .collect();
    match decimal_end(&b) {
        0 => f64::NAN,
        n => decimal(&b[..n]),
    }
}

/// `parseInt`
pub(crate) fn parse_int(text: Text, radix: i32) -> f64 {
    let t = text.trim(true, true);
    let mut s: String = t
        .units()
        .take_while(|&u| u < 128)
        .map(|u| u as u8 as char)
        .collect();
    let negative = s.starts_with('-');
    if s.starts_with(['-', '+']) {
        s.remove(0);
    }
    let mut radix = radix;
    if radix != 0 && !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    if (radix == 0 || radix == 16) && (s.starts_with("0x") || s.starts_with("0X")) {
        s.drain(..2);
        radix = 16;
    }
    let radix = if radix == 0 { 10 } else { radix as u32 };
    let end = s.find(|c: char| !c.is_digit(radix)).unwrap_or(s.len());
    if end == 0 {
        return f64::NAN;
    }
    let n = if radix == 10 {
        s[..end].parse().unwrap_or(f64::NAN)
    } else {
        parse_radix(&s[..end], radix)
    };
    if negative { -n } else { n }
}

/// `ToInt32`
#[inline]
pub(crate) fn to_int32(n: f64) -> i32 {
    let i = n as i32;
    if i as f64 == n {
        return i;
    }
    to_int32_slow(n)
}

fn to_int32_slow(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    if n.abs() < 9e18 {
        return n as i64 as i32;
    }
    let m = n.trunc() % 4294967296.0;
    m as i64 as i32
}

/// `x ** y`, which differs from the rules of other languages for 1 and infinity.
pub(crate) fn pow(x: f64, y: f64) -> f64 {
    if y.is_nan() || x.abs() == 1.0 && y.is_infinite() {
        return f64::NAN;
    }
    if y.fract() == 0.0 && y.abs() < 1024.0 {
        return x.powi(y as i32).pipe(|r| {
            if r.is_finite() && r != 0.0 && y.abs() < 16.0 {
                r
            } else {
                x.powf(y)
            }
        });
    }
    x.powf(y)
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl Pipe for f64 {}

/// Half precision, rounded to even.
pub(crate) fn to_f16(n: f64) -> u16 {
    let bits = n.to_bits();
    let sign = (bits >> 48) as u16 & 0x8000;
    let a = n.abs();
    if n.is_nan() {
        return 0x7E00;
    }
    if a >= 65520.0 {
        return sign | 0x7C00;
    }
    if a < 2f64.powi(-14) {
        // Tiny numbers are multiples of 2^-24.
        return sign | (a * 16777216.0).round_ties_even() as u16;
    }
    let e = ((bits >> 52) & 0x7FF) as i32 - 1023;
    let m = (a / 2f64.powi(e) * 1024.0).round_ties_even() as u32;
    sign | (((e + 15) as u32) * 1024 + m - 1024) as u16
}

pub(crate) fn from_f16(b: u16) -> f64 {
    let sign = if b & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = (b >> 10 & 31) as i32;
    let m = (b & 1023) as f64;
    sign * match e {
        0 => m / 16777216.0,
        31 => {
            return if m == 0.0 {
                sign * f64::INFINITY
            } else {
                f64::NAN
            };
        }
        _ => (1.0 + m / 1024.0) * 2f64.powi(e - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_to_text() {
        for (n, s) in [
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (-0.0, "0"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (100.0, "100"),
        ] {
            assert_eq!(to_string(n), s);
        }
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(0.000001, 7), "0.0000010");
        assert_eq!(to_fixed(123.456, 2), "123.46");
        assert_eq!(to_fixed(0.05, 0), "0");
        assert_eq!(to_fixed(9.99, 1), "10.0");
        assert_eq!(to_fixed(0.0, 2), "0.00");
        assert_eq!(to_fixed(-1.5, 0), "-2");
        assert_eq!(to_exponential(12345.0, Some(2)), "1.23e+4");
        assert_eq!(to_exponential(0.00015, None), "1.5e-4");
        assert_eq!(to_precision(123.456, 4), "123.5");
        assert_eq!(to_precision(0.000123, 2), "0.00012");
        assert_eq!(to_precision(1e21, 3), "1.00e+21");
        assert_eq!(to_precision(99.99, 3), "100");
        assert_eq!(to_radix(255.0, 16), "ff");
        assert_eq!(to_radix(0.5, 2), "0.1");
        assert_eq!(to_radix(-7.25, 2), "-111.01");
    }

    #[test]
    fn text_to_numbers() {
        assert_eq!(parse("  12  ".into()), 12.0);
        assert_eq!(parse("0x1F".into()), 31.0);
        assert_eq!(parse("1e3".into()), 1000.0);
        assert_eq!(parse(".5".into()), 0.5);
        assert_eq!(parse("-Infinity".into()), f64::NEG_INFINITY);
        assert!(
            parse("1x".into()).is_nan()
                && parse("infinity".into()).is_nan()
                && parse(".".into()).is_nan()
        );
        assert_eq!(parse("".into()), 0.0);
        assert_eq!(parse_float("3.25abc".into()), 3.25);
        assert_eq!(parse_int("0x1fz".into(), 0), 31.0);
        assert_eq!(parse_int("-12px".into(), 10), -12.0);
        assert_eq!(to_int32(4294967297.0), 1);
        assert_eq!(
            to_int32(-1e30),
            0i32.wrapping_sub((1e30f64 % 4294967296.0) as i64 as i32)
        );
    }

    #[test]
    fn half_precision() {
        for b in [0u16, 1, 0x3C00, 0x7BFF, 0x0400, 0x03FF, 0xC000, 0x7C00] {
            assert_eq!(to_f16(from_f16(b)), b);
        }
        assert_eq!(to_f16(65519.0), 0x7BFF);
        assert_eq!(to_f16(1.0009765625 - 1e-9), 0x3C01);
    }
}
