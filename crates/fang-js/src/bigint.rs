//! Whole numbers of any size: a sign and digits of 32 bits, the lowest first.

use std::cmp::Ordering;

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) struct Big {
    neg: bool,
    /// No zeros at the end. Zero has no digits and is not negative.
    mag: Vec<u32>,
}

/// About 32 million digits in base 2. More would only serve to fill the memory.
pub(crate) const MAX_DIGITS: usize = 1 << 20;

fn trim(m: &mut Vec<u32>) {
    while m.last() == Some(&0) {
        m.pop();
    }
}

fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
    a.len()
        .cmp(&b.len())
        .then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(a.len() + 1);
    let mut carry = 0u64;
    for (i, &x) in a.iter().enumerate() {
        let s = x as u64 + b.get(i).copied().unwrap_or(0) as u64 + carry;
        out.push(s as u32);
        carry = s >> 32;
    }
    if carry != 0 {
        out.push(carry as u32);
    }
    out
}

/// `a - b`, where a is not smaller.
fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (i, &x) in a.iter().enumerate() {
        let d = x as i64 - b.get(i).copied().unwrap_or(0) as i64 - borrow;
        out.push(d as u32);
        borrow = (d < 0) as i64;
    }
    trim(&mut out);
    out
}

fn mul_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    if a.len() >= 48 && b.len() >= 48 {
        return karatsuba(a, b);
    }
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0u64;
        for (j, &y) in b.iter().enumerate() {
            let t = x as u64 * y as u64 + out[i + j] as u64 + carry;
            out[i + j] = t as u32;
            carry = t >> 32;
        }
        out[i + b.len()] = carry as u32;
    }
    trim(&mut out);
    out
}

fn karatsuba(a: &[u32], b: &[u32]) -> Vec<u32> {
    let half = a.len().max(b.len()).div_ceil(2);
    let split = |x: &[u32]| {
        let (lo, hi) = x.split_at(half.min(x.len()));
        let mut lo = lo.to_vec();
        trim(&mut lo);
        (lo, hi.to_vec())
    };
    let ((a0, a1), (b0, b1)) = (split(a), split(b));
    let low = mul_mag(&a0, &b0);
    let high = mul_mag(&a1, &b1);
    let mid = mul_mag(&add_mag(&a0, &a1), &add_mag(&b0, &b1));
    let mid = sub_mag(&sub_mag(&mid, &low), &high);
    let mut out = low;
    for (part, at) in [(mid, half), (high, 2 * half)] {
        if part.is_empty() {
            continue;
        }
        if out.len() < at {
            out.resize(at, 0);
        }
        let top = add_mag(&out[at..], &part);
        out.truncate(at);
        out.extend(top);
    }
    trim(&mut out);
    out
}

/// Divides by one digit and gives the rest.
fn div_small(a: &mut Vec<u32>, d: u32) -> u32 {
    let mut rest = 0u64;
    for x in a.iter_mut().rev() {
        let t = rest << 32 | *x as u64;
        *x = (t / d as u64) as u32;
        rest = t % d as u64;
    }
    trim(a);
    rest as u32
}

/// Long division, Knuth's algorithm D.
fn div_mag(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
    if cmp_mag(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    if b.len() == 1 {
        let mut q = a.to_vec();
        let r = div_small(&mut q, b[0]);
        return (q, if r == 0 { Vec::new() } else { vec![r] });
    }
    let shift = b[b.len() - 1].leading_zeros();
    let v = shl_mag(b, shift as usize);
    let mut u = shl_mag(a, shift as usize);
    if u.len() == a.len() {
        u.push(0);
    }
    let n = v.len();
    let mut q = vec![0u32; u.len() - n];
    for j in (0..u.len() - n).rev() {
        let top = (u[j + n] as u64) << 32 | u[j + n - 1] as u64;
        let mut guess = top / v[n - 1] as u64;
        let mut rest = top % v[n - 1] as u64;
        while guess >> 32 != 0 || guess * v[n - 2] as u64 > (rest << 32 | u[j + n - 2] as u64) {
            guess -= 1;
            rest += v[n - 1] as u64;
            if rest >> 32 != 0 {
                break;
            }
        }
        let (mut borrow, mut carry) = (0i64, 0u64);
        for i in 0..n {
            let p = guess * v[i] as u64 + carry;
            carry = p >> 32;
            let t = u[i + j] as i64 - borrow - (p & 0xFFFF_FFFF) as i64;
            u[i + j] = t as u32;
            borrow = (t < 0) as i64;
        }
        let t = u[j + n] as i64 - borrow - carry as i64;
        u[j + n] = t as u32;
        if t < 0 {
            guess -= 1;
            let mut carry = 0u64;
            for i in 0..n {
                let s = u[i + j] as u64 + v[i] as u64 + carry;
                u[i + j] = s as u32;
                carry = s >> 32;
            }
            u[j + n] = (u[j + n] as u64 + carry) as u32;
        }
        q[j] = guess as u32;
    }
    trim(&mut q);
    u.truncate(n);
    trim(&mut u);
    (q, shr_mag(&u, shift as usize).0)
}

fn shl_mag(a: &[u32], n: usize) -> Vec<u32> {
    if a.is_empty() {
        return Vec::new();
    }
    let (words, bits) = (n / 32, n % 32);
    let mut out = vec![0u32; words];
    out.reserve(a.len() + 1);
    let mut carry = 0u32;
    for &x in a {
        out.push(if bits == 0 { x } else { x << bits | carry });
        carry = if bits == 0 { 0 } else { x >> (32 - bits) };
    }
    if carry != 0 {
        out.push(carry);
    }
    out
}

/// Also tells whether bits were lost.
fn shr_mag(a: &[u32], n: usize) -> (Vec<u32>, bool) {
    let (words, bits) = (n / 32, n % 32);
    if words >= a.len() {
        return (Vec::new(), !a.is_empty());
    }
    let mut lost = a[..words].iter().any(|&x| x != 0);
    let a = &a[words..];
    if bits == 0 {
        return (a.to_vec(), lost);
    }
    lost |= a[0] << (32 - bits) != 0;
    let mut out: Vec<u32> = (0..a.len())
        .map(|i| a[i] >> bits | a.get(i + 1).copied().unwrap_or(0) << (32 - bits))
        .collect();
    trim(&mut out);
    (out, lost)
}

impl Big {
    fn new(neg: bool, mut mag: Vec<u32>) -> Big {
        trim(&mut mag);
        Big {
            neg: neg && !mag.is_empty(),
            mag,
        }
    }

    pub fn bytes(&self) -> usize {
        self.mag.len() * 4
    }

    pub fn len(&self) -> usize {
        self.mag.len()
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }

    pub fn is_neg(&self) -> bool {
        self.neg
    }

    pub fn from_i64(n: i64) -> Big {
        let m = n.unsigned_abs();
        Big::new(n < 0, vec![m as u32, (m >> 32) as u32])
    }

    pub fn from_u64(m: u64) -> Big {
        Big::new(false, vec![m as u32, (m >> 32) as u32])
    }

    /// The number must be whole.
    pub fn from_f64(n: f64) -> Big {
        let a = n.abs();
        if a < 18446744073709551616.0 {
            let m = a as u64;
            return Big::new(n < 0.0, vec![m as u32, (m >> 32) as u32]);
        }
        let bits = a.to_bits();
        let exp = (bits >> 52) as usize - 1075;
        let m = bits & ((1 << 52) - 1) | 1 << 52;
        Big::new(n < 0.0, shl_mag(&[m as u32, (m >> 32) as u32], exp))
    }

    pub fn to_f64(&self) -> f64 {
        let bits = self.bit_len();
        let r = if bits <= 64 {
            self.low_u64() as f64
        } else if bits > 1024 {
            f64::INFINITY
        } else {
            // Keep 64 bits and one that says whether anything was cut off.
            let (top, lost) = shr_mag(&self.mag, bits - 64);
            let m = top[0] as u64 | (top[1] as u64) << 32 | lost as u64;
            m as f64 * 2f64.powi(bits as i32 - 64)
        };
        if self.neg { -r } else { r }
    }

    fn bit_len(&self) -> usize {
        self.mag
            .last()
            .map_or(0, |t| self.mag.len() * 32 - t.leading_zeros() as usize)
    }

    fn low_u64(&self) -> u64 {
        let at = |i: usize| self.mag.get(i).copied().unwrap_or(0) as u64;
        at(0) | at(1) << 32
    }

    /// The lowest 64 bits, as if the number had endless sign bits.
    pub fn wrap_u64(&self) -> u64 {
        let m = self.low_u64();
        if self.neg { m.wrapping_neg() } else { m }
    }

    /// Text as in `BigInt("...")`. `None` if it is not a whole number.
    pub fn parse(text: &str) -> Option<Big> {
        let t = text.trim_matches(|c: char| crate::string::is_space(c as u32));
        if t.is_empty() {
            return Some(Big::default());
        }
        let radix = match t.get(..2).map(|p| p.to_ascii_lowercase()).as_deref() {
            Some("0x") => 16,
            Some("0o") => 8,
            Some("0b") => 2,
            _ => 10,
        };
        if radix != 10 {
            return Big::digits(&t[2..], radix, false);
        }
        match t.strip_prefix('-') {
            Some(rest) => Big::digits(rest, 10, true),
            None => Big::digits(t.strip_prefix('+').unwrap_or(t), 10, false),
        }
    }

    /// Text that the lexer has checked.
    pub fn parse_literal(text: &str) -> Big {
        Big::parse(text).unwrap_or_default()
    }

    fn digits(text: &str, radix: u32, neg: bool) -> Option<Big> {
        if text.is_empty() || text.len() > MAX_DIGITS * 8 {
            return None;
        }
        // As many digits at once as fit in 32 bits.
        let (step, _) = chunk(radix);
        let mut mag: Vec<u32> = Vec::new();
        let b = text.as_bytes();
        let mut i = 0;
        let mut first = b.len() % step;
        if first == 0 {
            first = step;
        }
        while i < b.len() {
            let end = if i == 0 { first } else { i + step };
            let mut v = 0u32;
            for &c in &b[i..end] {
                v = v * radix + (c as char).to_digit(radix)?;
            }
            let mut carry = v as u64;
            let mul = (radix as u64).pow((end - i) as u32);
            for x in mag.iter_mut() {
                let t = *x as u64 * mul + carry;
                *x = t as u32;
                carry = t >> 32;
            }
            if carry != 0 {
                mag.push(carry as u32);
            }
            i = end;
        }
        Some(Big::new(neg, mag))
    }

    pub fn to_string_radix(&self, radix: u32) -> String {
        if self.is_zero() {
            return "0".into();
        }
        let (step, div) = chunk(radix);
        let mut m = self.mag.clone();
        let mut out: Vec<u8> = Vec::new();
        while !m.is_empty() {
            let mut part = div_small(&mut m, div);
            for _ in 0..step {
                if m.is_empty() && part == 0 {
                    break;
                }
                out.push(char::from_digit(part % radix, radix).unwrap_or('0') as u8);
                part /= radix;
            }
        }
        if self.neg {
            out.push(b'-');
        }
        out.reverse();
        out.into_iter().map(|b| b as char).collect()
    }

    pub fn negate(&self) -> Big {
        Big::new(!self.neg, self.mag.clone())
    }

    pub fn add(&self, o: &Big) -> Big {
        if self.neg == o.neg {
            return Big::new(self.neg, add_mag(&self.mag, &o.mag));
        }
        match cmp_mag(&self.mag, &o.mag) {
            Ordering::Less => Big::new(o.neg, sub_mag(&o.mag, &self.mag)),
            _ => Big::new(self.neg, sub_mag(&self.mag, &o.mag)),
        }
    }

    pub fn sub(&self, o: &Big) -> Big {
        self.add(&o.negate())
    }

    pub fn mul(&self, o: &Big) -> Big {
        Big::new(self.neg != o.neg, mul_mag(&self.mag, &o.mag))
    }

    /// Quotient, cut towards zero, and remainder. The divisor is not zero.
    pub fn div_rem(&self, o: &Big) -> (Big, Big) {
        let (q, r) = div_mag(&self.mag, &o.mag);
        (Big::new(self.neg != o.neg, q), Big::new(self.neg, r))
    }

    /// `None` if the result would be too big.
    pub fn pow(&self, mut e: u64) -> Option<Big> {
        let mut base = self.clone();
        let mut out = Big::from_i64(1);
        if self.mag.len() == 1 && self.mag[0] == 1 || self.is_zero() {
            return Some(if e == 0 || e & 1 == 0 && self.neg {
                out
            } else {
                base
            });
        }
        if e.saturating_mul(self.bit_len() as u64 - 1) > MAX_DIGITS as u64 * 32 {
            return None;
        }
        while e > 0 {
            if e & 1 == 1 {
                out = out.mul(&base);
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(&base);
            }
        }
        Some(out)
    }

    /// Shifts left, or right for negative numbers. `None` if the result would be too big.
    pub fn shift(&self, n: i64) -> Option<Big> {
        if n >= 0 {
            if self.is_zero() {
                return Some(Big::default());
            }
            if n as u64 > MAX_DIGITS as u64 * 32 {
                return None;
            }
            return Some(Big::new(self.neg, shl_mag(&self.mag, n as usize)));
        }
        let (m, lost) = shr_mag(&self.mag, n.unsigned_abs().min(1 << 40) as usize);
        let r = Big::new(self.neg, m);
        // Round towards minus infinity.
        Some(if self.neg && lost {
            r.sub(&Big::from_i64(1))
        } else {
            r
        })
    }

    /// `op` on the bits of both, with endless sign bits.
    pub fn bits(&self, o: &Big, op: fn(u32, u32) -> u32) -> Big {
        let n = self.mag.len().max(o.mag.len()) + 1;
        let (a, b) = (self.twos(n), o.twos(n));
        let r: Vec<u32> = a.into_iter().zip(b).map(|(x, y)| op(x, y)).collect();
        Big::from_twos(r)
    }

    fn twos(&self, n: usize) -> Vec<u32> {
        let mut m = self.mag.clone();
        m.resize(n, 0);
        if self.neg {
            negate_twos(&mut m);
        }
        m
    }

    fn from_twos(mut m: Vec<u32>) -> Big {
        let neg = m.last().is_some_and(|t| t >> 31 != 0);
        if neg {
            negate_twos(&mut m);
        }
        Big::new(neg, m)
    }

    /// The lowest `bits` bits, read as a signed or unsigned number.
    pub fn wrap(&self, bits: u64, signed: bool) -> Big {
        if bits == 0 {
            return Big::default();
        }
        if !self.neg && bits > self.bit_len() as u64 || signed && bits > self.bit_len() as u64 + 1 {
            return self.clone();
        }
        if bits > MAX_DIGITS as u64 * 32 {
            return self.clone();
        }
        let n = (bits as usize).div_ceil(32);
        let mut m = self.twos(n + 1);
        m.truncate(n);
        let top = (bits % 32) as u32;
        if top != 0 {
            m[n - 1] &= (1 << top) - 1;
        }
        let sign = m[n - 1] >> (if top == 0 { 31 } else { top - 1 }) & 1;
        if signed && sign == 1 {
            let full = shl_mag(&[1], bits as usize);
            trim(&mut m);
            return Big::new(true, sub_mag(&full, &m));
        }
        Big::new(false, m)
    }

    pub fn cmp(&self, o: &Big) -> Ordering {
        match (self.neg, o.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => cmp_mag(&self.mag, &o.mag),
            (true, true) => cmp_mag(&o.mag, &self.mag),
        }
    }

    /// Compares with a number that is not NaN.
    pub fn cmp_f64(&self, n: f64) -> Ordering {
        if n == f64::INFINITY {
            return Ordering::Less;
        }
        if n == f64::NEG_INFINITY {
            return Ordering::Greater;
        }
        let whole = n.trunc();
        self.cmp(&Big::from_f64(whole)).then_with(|| {
            if n > whole {
                Ordering::Less
            } else if n < whole {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })
    }
}

fn negate_twos(m: &mut [u32]) {
    let mut carry = true;
    for x in m {
        let (v, c) = (!*x).overflowing_add(carry as u32);
        *x = v;
        carry = c;
    }
}

/// How many digits fit in 32 bits, and the base to that power.
fn chunk(radix: u32) -> (usize, u32) {
    let (mut n, mut p) = (1, radix);
    while let Some(q) = p.checked_mul(radix) {
        n += 1;
        p = q;
    }
    (n, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> Big {
        Big::parse(s).unwrap()
    }

    #[test]
    fn arithmetic() {
        let a = b("123456789012345678901234567890123456789");
        let c = b("-987654321098765432109876543210");
        assert_eq!(
            a.add(&c).to_string_radix(10),
            "123456788024691357802469135780246913579"
        );
        assert_eq!(
            a.mul(&c).to_string_radix(10),
            "-121932631137021795226185032733744855963362292333223746380111126352690"
        );
        let (q, r) = a.div_rem(&c);
        assert_eq!(q.to_string_radix(10), "-124999998");
        assert_eq!(q.mul(&c).add(&r), a);
        assert_eq!(
            b("2").pow(200).unwrap().to_string_radix(16),
            format!("1{}", "0".repeat(50))
        );
    }

    #[test]
    fn big_products_agree_with_division() {
        let a = b("7").pow(3000).unwrap();
        let c = b("11").pow(2500).unwrap();
        let (q, r) = a.mul(&c).div_rem(&c);
        assert_eq!(q, a);
        assert!(r.is_zero());
    }

    #[test]
    fn bits_of_negative_numbers() {
        assert_eq!(b("-1").bits(&b("255"), |x, y| x & y), b("255"));
        assert_eq!(b("-5").bits(&b("3"), |x, y| x | y), b("-5"));
        assert_eq!(b("-5").shift(-1), Some(b("-3")));
        assert_eq!(b("255").wrap(8, true), b("-1"));
        assert_eq!(b("-1").wrap(64, false), b("18446744073709551615"));
        assert_eq!(b("128").wrap(8, true), b("-128"));
        assert_eq!(b("-128").wrap(8, true), b("-128"));
    }

    #[test]
    fn conversions() {
        assert_eq!(
            Big::from_f64(1e30).to_string_radix(10),
            "1000000000000000019884624838656"
        );
        assert_eq!(b("9007199254740993").to_f64(), 9007199254740992.0);
        assert_eq!(b("36893488147419103233").to_f64(), 36893488147419103232.0);
        assert_eq!(b("0xff"), b("255"));
        assert!(Big::parse("1.5").is_none() && Big::parse("-0x1").is_none());
        assert_eq!(b("10").cmp_f64(10.5), Ordering::Less);
    }
}
