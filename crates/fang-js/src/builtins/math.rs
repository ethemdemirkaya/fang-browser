//! `Math`

use super::*;
use crate::number::{from_f16, pow, to_f16};
use crate::vm::{Args, Res};
use std::f64::consts;

fn one(vm: &mut Vm, a: &Args, f: fn(f64) -> f64) -> Res<Value> {
    let v = vm.arg(a, 0);
    let n = vm.to_number(v)?;
    Ok(Value::num(f(n)))
}

pub(crate) const ITEMS: &[Item] = &[
    Item::Num("E", consts::E),
    Item::Num("LN10", consts::LN_10),
    Item::Num("LN2", consts::LN_2),
    Item::Num("LOG10E", consts::LOG10_E),
    Item::Num("LOG2E", consts::LOG2_E),
    Item::Num("PI", consts::PI),
    Item::Num("SQRT1_2", consts::FRAC_1_SQRT_2),
    Item::Num("SQRT2", consts::SQRT_2),
    m("abs", 1, |vm, a| one(vm, a, f64::abs)),
    m("acos", 1, |vm, a| one(vm, a, f64::acos)),
    m("acosh", 1, |vm, a| one(vm, a, f64::acosh)),
    m("asin", 1, |vm, a| one(vm, a, f64::asin)),
    m("asinh", 1, |vm, a| {
        one(vm, a, |x| {
            if x == 0.0 || x.is_infinite() {
                x
            } else {
                x.asinh()
            }
        })
    }),
    m("atan", 1, |vm, a| one(vm, a, f64::atan)),
    m("atanh", 1, |vm, a| {
        one(vm, a, |x| {
            if x == 0.0 {
                x
            } else {
                // More exact near 1 than the function of the standard library.
                let a = x.abs();
                (0.5 * (2.0 * a / (1.0 - a)).ln_1p()).copysign(x)
            }
        })
    }),
    m("atan2", 2, |vm, a| {
        let (y, x) = (vm.arg(a, 0), vm.arg(a, 1));
        let (y, x) = (vm.to_number(y)?, vm.to_number(x)?);
        Ok(Value::num(y.atan2(x)))
    }),
    m("cbrt", 1, |vm, a| one(vm, a, f64::cbrt)),
    m("ceil", 1, |vm, a| one(vm, a, f64::ceil)),
    m("clz32", 1, |vm, a| {
        let v = vm.arg(a, 0);
        Ok(Value::int(vm.to_uint32(v)?.leading_zeros() as i32))
    }),
    m("cos", 1, |vm, a| one(vm, a, f64::cos)),
    m("cosh", 1, |vm, a| one(vm, a, f64::cosh)),
    m("exp", 1, |vm, a| one(vm, a, f64::exp)),
    m("expm1", 1, |vm, a| one(vm, a, f64::exp_m1)),
    m("floor", 1, |vm, a| {
        let v = vm.arg(a, 0);
        if v.is_int() {
            Ok(v)
        } else {
            one(vm, a, f64::floor)
        }
    }),
    m("fround", 1, |vm, a| one(vm, a, |x| x as f32 as f64)),
    m("f16round", 1, |vm, a| one(vm, a, |x| from_f16(to_f16(x)))),
    m("hypot", 2, |vm, a| {
        let mut all = Vec::with_capacity(a.len);
        for i in 0..a.len {
            let v = vm.arg(a, i);
            all.push(vm.to_number(v)?);
        }
        if all.iter().any(|n| n.is_infinite()) {
            return Ok(Value::num(f64::INFINITY));
        }
        // Scaled, so that squares of big or small numbers do not get lost.
        let big = all.iter().fold(0.0f64, |m, n| {
            if n.is_nan() || m.is_nan() {
                f64::NAN
            } else {
                m.max(n.abs())
            }
        });
        if big == 0.0 || big.is_nan() {
            return Ok(Value::num(big));
        }
        Ok(Value::num(
            sum(all.iter().map(|n| (n / big) * (n / big))).sqrt() * big,
        ))
    }),
    m("imul", 2, |vm, a| {
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        let (x, y) = (vm.to_int32(x)?, vm.to_int32(y)?);
        Ok(Value::int(x.wrapping_mul(y)))
    }),
    m("log", 1, |vm, a| one(vm, a, f64::ln)),
    m("log1p", 1, |vm, a| one(vm, a, f64::ln_1p)),
    m("log10", 1, |vm, a| one(vm, a, f64::log10)),
    m("log2", 1, |vm, a| one(vm, a, f64::log2)),
    m("max", 2, |vm, a| {
        extreme(vm, a, f64::NEG_INFINITY, |x, y| {
            x > y || x == y && y.is_sign_negative()
        })
    }),
    m("min", 2, |vm, a| {
        extreme(vm, a, f64::INFINITY, |x, y| {
            x < y || x == y && x.is_sign_negative()
        })
    }),
    m("pow", 2, |vm, a| {
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        let (x, y) = (vm.to_number(x)?, vm.to_number(y)?);
        Ok(Value::num(pow(x, y)))
    }),
    m("random", 0, |vm, _| Ok(Value::num(vm.random_number()))),
    m("round", 1, |vm, a| {
        one(vm, a, |x| {
            if x.fract() == 0.0 || !x.is_finite() {
                return x;
            }
            let f = x.floor();
            let r = if x - f >= 0.5 { f + 1.0 } else { f };
            if r == 0.0 && x < 0.0 { -0.0 } else { r }
        })
    }),
    m("sign", 1, |vm, a| {
        one(vm, a, |x| {
            if x == 0.0 || x.is_nan() {
                x
            } else {
                x.signum()
            }
        })
    }),
    m("sin", 1, |vm, a| one(vm, a, f64::sin)),
    m("sinh", 1, |vm, a| one(vm, a, f64::sinh)),
    m("sqrt", 1, |vm, a| one(vm, a, f64::sqrt)),
    m("sumPrecise", 1, |vm, a| {
        let list = vm.arg(a, 0);
        if list.is_nullish() {
            return vm.type_error("Math.sumPrecise needs something to go through");
        }
        let mut s = Precise::default();
        vm.for_each_of(list, |vm, v| match v.as_num() {
            Some(n) => {
                s.add(n);
                Ok(())
            }
            None => vm.type_error("Math.sumPrecise needs numbers"),
        })?;
        Ok(Value::num(s.result()))
    }),
    m("tan", 1, |vm, a| one(vm, a, f64::tan)),
    m("tanh", 1, |vm, a| one(vm, a, f64::tanh)),
    m("trunc", 1, |vm, a| one(vm, a, f64::trunc)),
    tag("Math"),
];

fn extreme(vm: &mut Vm, a: &Args, start: f64, better: fn(f64, f64) -> bool) -> Res<Value> {
    let mut best = start;
    for i in 0..a.len {
        let v = vm.arg(a, i);
        let n = vm.to_number(v)?;
        if n.is_nan() || !best.is_nan() && better(n, best) {
            best = n;
        }
    }
    Ok(Value::num(best))
}

/// A sum with a second number for what rounding lost.
fn sum(all: impl Iterator<Item = f64>) -> f64 {
    let (mut s, mut lost) = (0.0f64, 0.0f64);
    for x in all {
        let t = s + x;
        lost += if s.abs() >= x.abs() {
            (s - t) + x
        } else {
            (x - t) + s
        };
        s = t;
    }
    s + lost
}

/// An exact sum. The number is kept as a big integer in units of the smallest double.
#[derive(Default)]
struct Precise {
    /// 64 bit digits of the positive and of the negative part.
    parts: [Vec<u64>; 2],
    special: Option<f64>,
    any: bool,
}

impl Precise {
    fn add(&mut self, n: f64) {
        if !n.is_finite() {
            self.special = Some(self.special.unwrap_or(0.0) + n);
            return;
        }
        if n != 0.0 || n.is_sign_positive() {
            self.any = true;
        }
        let bits = n.to_bits();
        let exp = (bits >> 52 & 0x7FF) as usize;
        let mut mantissa = bits & ((1 << 52) - 1);
        let shift = if exp == 0 {
            0
        } else {
            mantissa |= 1 << 52;
            exp - 1
        };
        let v = &mut self.parts[n.is_sign_negative() as usize];
        let (word, bit) = (shift / 64, shift % 64);
        if v.len() < word + 3 {
            v.resize(word + 3, 0);
        }
        let wide = (mantissa as u128) << bit;
        let mut carry = 0;
        let mut i = word;
        for part in [wide as u64, (wide >> 64) as u64] {
            let s = v[i] as u128 + part as u128 + carry;
            v[i] = s as u64;
            carry = s >> 64;
            i += 1;
        }
        while carry != 0 {
            if i == v.len() {
                v.push(0);
            }
            let s = v[i] as u128 + carry;
            v[i] = s as u64;
            carry = s >> 64;
            i += 1;
        }
    }

    fn result(mut self) -> f64 {
        if let Some(s) = self.special {
            return s;
        }
        let n = self.parts[0].len().max(self.parts[1].len());
        self.parts.iter_mut().for_each(|p| p.resize(n, 0));
        let [plus, minus] = &self.parts;
        let less = plus.iter().rev().lt(minus.iter().rev());
        let (big, small) = if less { (minus, plus) } else { (plus, minus) };
        let mut borrow = false;
        let diff: Vec<u64> = big
            .iter()
            .zip(small)
            .map(|(&x, &y)| {
                let (d, b1) = x.overflowing_sub(y);
                let (d, b2) = d.overflowing_sub(borrow as u64);
                borrow = b1 || b2;
                d
            })
            .collect();
        let Some(top) = diff.iter().rposition(|&d| d != 0) else {
            return if self.any { 0.0 } else { -0.0 };
        };
        let high = top * 64 + 63 - diff[top].leading_zeros() as usize;
        let bit = |i: usize| diff[i / 64] >> (i % 64) & 1;
        let r = if high < 53 {
            f64::from_bits(diff[0])
        } else {
            // Round to 53 bits, half to even.
            let low = high - 52;
            let mut m = 0u64;
            for i in (low..=high).rev() {
                m = m << 1 | bit(i);
            }
            let half = bit(low - 1) == 1;
            let rest = (0..low - 1).any(|i| bit(i) == 1);
            let mut exp = low as u64 + 1;
            if half && (rest || m & 1 == 1) {
                m += 1;
                if m == 1 << 53 {
                    m >>= 1;
                    exp += 1;
                }
            }
            if exp >= 0x7FF {
                f64::INFINITY
            } else {
                f64::from_bits(exp << 52 | m & ((1 << 52) - 1))
            }
        };
        if less { -r } else { r }
    }
}

impl Vm {
    /// xorshift64*. Not for secrets.
    pub(crate) fn random_number(&mut self) -> f64 {
        let mut x = self.random;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.random = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}
