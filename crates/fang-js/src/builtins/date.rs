//! `Date`

use super::*;
use crate::convert::Hint;
use crate::vm::{Args, Res};

const DAY: f64 = 86_400_000.0;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Days since 1970 of a day in the Gregorian calendar. The month starts at 0 and may be
/// outside of the year.
fn days(year: f64, month: f64, day: f64) -> f64 {
    let year = year + (month / 12.0).floor();
    let month = month.rem_euclid(12.0) as i64;
    // Years start in March here, so that the odd day comes last.
    let y = year as i64 - (month < 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((month + 10) % 12) + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) as f64 + day - 1.0
}

/// Year, month from 0 and day from 1 of a number of days.
fn civil(days: f64) -> (i64, i64, i64) {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = (mp + 2) % 12;
    (
        yoe + era * 400 + (month < 2) as i64,
        month,
        doy - (153 * mp + 2) / 5 + 1,
    )
}

/// The parts of a time: year, month, day, hour, minute, second, millisecond, day of week.
fn parts(t: f64) -> [f64; 8] {
    let d = (t / DAY).floor();
    let ms = t - d * DAY;
    let (y, m, day) = civil(d);
    [
        y as f64,
        m as f64,
        day as f64,
        (ms / 3_600_000.0).floor(),
        (ms / 60_000.0).floor() % 60.0,
        (ms / 1000.0).floor() % 60.0,
        ms % 1000.0,
        (d + 4.0).rem_euclid(7.0),
    ]
}

/// A time from parts. NaN if one of them is not a finite number.
fn make(p: &[f64]) -> f64 {
    if p[..7].iter().any(|n| !n.is_finite()) || p[0].abs() > 400_000.0 || p[1].abs() > 5_000_000.0 {
        return f64::NAN;
    }
    let p: Vec<f64> = p.iter().map(|n| n.trunc()).collect();
    days(p[0], p[1], 1.0) * DAY
        + (p[2] - 1.0) * DAY
        + p[3] * 3_600_000.0
        + p[4] * 60_000.0
        + p[5] * 1000.0
        + p[6]
}

fn clip(t: f64) -> f64 {
    if t.abs() <= 8.64e15 {
        t.trunc() + 0.0
    } else {
        f64::NAN
    }
}

impl Vm {
    fn zone(&mut self, utc: f64) -> f64 {
        self.ask_host(|h| h.time_zone(utc)) as f64
    }

    fn to_local(&mut self, t: f64) -> f64 {
        if t.is_nan() {
            t
        } else {
            t + self.zone(t) * 60_000.0
        }
    }

    /// The other way. The difference is asked twice, because it can change on that day.
    fn to_utc(&mut self, t: f64) -> f64 {
        if !t.is_finite() || t.abs() > 1e16 {
            return f64::NAN;
        }
        let first = t - self.zone(t) * 60_000.0;
        t - self.zone(first) * 60_000.0
    }
}

pub(crate) const CTOR: NativeDef = ctor("Date", 7, |vm, a| {
    if a.new_target.is_undefined() {
        let now = vm.ask_host(|h| h.now()).floor();
        let text = full_text(vm, now);
        return Ok(vm.string(&text));
    }
    let t = match a.len {
        0 => vm.ask_host(|h| h.now()).floor(),
        1 => {
            let v = vm.arg(a, 0);
            if let Some(o) = v.as_obj()
                && let Kind::Date(t) = vm.heap.obj(o).kind
            {
                t
            } else {
                let v = vm.to_primitive(v, Hint::Default)?;
                match v.as_str() {
                    Some(s) => {
                        let text = vm.heap.flat(s).to_rust();
                        parse(vm, &text)
                    }
                    None => clip(vm.to_number(v)?),
                }
            }
        }
        _ => {
            let t = from_args(vm, a)?;
            clip(vm.to_utc(t))
        }
    };
    let p = vm.proto_for(a.new_target, |i| i.date_proto)?;
    Ok(Value::obj(vm.object_of(p, Kind::Date(t))))
});

/// A time from the arguments year, month and so on.
fn from_args(vm: &mut Vm, a: &Args) -> Res<f64> {
    let mut p = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (i, slot) in p.iter_mut().enumerate().take(a.len) {
        let v = vm.arg(a, i);
        *slot = vm.to_number(v)?;
    }
    p[0] = full_year(p[0]);
    Ok(make(&p))
}

/// Years from 0 to 99 mean the last century.
fn full_year(y: f64) -> f64 {
    let t = y.trunc();
    if (0.0..=99.0).contains(&t) {
        1900.0 + t
    } else {
        y
    }
}

pub(crate) const STATICS: &[Item] = &[
    m("now", 0, |vm, _| {
        Ok(Value::num(vm.ask_host(|h| h.now()).floor()))
    }),
    m("parse", 1, |vm, a| {
        let v = vm.arg(a, 0);
        let text = vm.to_text(v)?;
        Ok(Value::num(parse(vm, &text)))
    }),
    prototype(|i| i.date_proto),
    m("UTC", 7, |vm, a| {
        from_args(vm, a).map(|t| Value::num(clip(t)))
    }),
];

fn this(vm: &mut Vm, a: &Args) -> Res<(ObjId, f64)> {
    if let Some(o) = a.this.as_obj()
        && let Kind::Date(t) = vm.heap.obj(o).kind
    {
        return Ok((o, t));
    }
    vm.type_error("this is not a Date")
}

/// One part of the time, local or in UTC.
fn get(vm: &mut Vm, a: &Args, part: usize, local: bool) -> Res<Value> {
    let (_, t) = this(vm, a)?;
    if t.is_nan() {
        return Ok(Value::NAN);
    }
    let t = if local { vm.to_local(t) } else { t };
    Ok(Value::num(parts(t)[part]))
}

/// Changes parts from `first` on, at most `max` of them.
fn set(vm: &mut Vm, a: &Args, first: usize, max: usize, local: bool) -> Res<Value> {
    let (o, t) = this(vm, a)?;
    let mut new = Vec::new();
    for i in 0..a.len.clamp(1, max) {
        let v = vm.arg(a, i);
        new.push(vm.to_number(v)?);
    }
    let t = if t.is_nan() {
        if first != 0 {
            return Ok(Value::NAN);
        }
        0.0
    } else if local {
        vm.to_local(t)
    } else {
        t
    };
    let mut p = parts(t);
    p[first..first + new.len()].copy_from_slice(&new);
    let t = make(&p);
    let t = clip(if local { vm.to_utc(t) } else { t });
    Ok(store(vm, o, t))
}

fn store(vm: &mut Vm, o: ObjId, t: f64) -> Value {
    if let Kind::Date(x) = &mut vm.heap.obj_mut(o).kind {
        *x = t;
    }
    Value::num(t)
}

fn year_text(y: f64) -> String {
    if y < 0.0 {
        format!("-{:04}", -y)
    } else {
        format!("{y:04}")
    }
}

fn date_text(p: &[f64; 8]) -> String {
    format!(
        "{} {} {:02} {}",
        DAYS[p[7] as usize],
        MONTHS[p[1] as usize],
        p[2],
        year_text(p[0])
    )
}

fn time_text(p: &[f64; 8], zone: f64) -> String {
    let (sign, z) = if zone < 0.0 {
        ('-', -zone)
    } else {
        ('+', zone)
    };
    format!(
        "{:02}:{:02}:{:02} GMT{sign}{:02}{:02}",
        p[3],
        p[4],
        p[5],
        (z / 60.0).floor(),
        z % 60.0
    )
}

fn full_text(vm: &mut Vm, t: f64) -> String {
    if t.is_nan() {
        return "Invalid Date".into();
    }
    let zone = vm.zone(t);
    let p = parts(t + zone * 60_000.0);
    format!("{} {}", date_text(&p), time_text(&p, zone))
}

pub(crate) fn iso_text(t: f64) -> String {
    let p = parts(t);
    let year = if (0.0..=9999.0).contains(&p[0]) {
        format!("{:04}", p[0])
    } else {
        format!("{}{:06}", if p[0] < 0.0 { '-' } else { '+' }, p[0].abs())
    };
    format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        p[1] + 1.0,
        p[2],
        p[3],
        p[4],
        p[5],
        p[6]
    )
}

/// A text of the local time made by `f`.
fn text(vm: &mut Vm, a: &Args, f: fn(&[f64; 8], f64) -> String) -> Res<Value> {
    let (_, t) = this(vm, a)?;
    if t.is_nan() {
        return Ok(vm.string("Invalid Date"));
    }
    let zone = vm.zone(t);
    let s = f(&parts(t + zone * 60_000.0), zone);
    Ok(vm.string(&s))
}

fn local_date(p: &[f64; 8]) -> String {
    format!("{}/{}/{}", p[1] + 1.0, p[2], p[0])
}

fn local_time(p: &[f64; 8]) -> String {
    let h = if p[3] % 12.0 == 0.0 {
        12.0
    } else {
        p[3] % 12.0
    };
    format!(
        "{h}:{:02}:{:02} {}",
        p[4],
        p[5],
        if p[3] < 12.0 { "AM" } else { "PM" }
    )
}

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.date_ctor),
    m("getDate", 0, |vm, a| get(vm, a, 2, true)),
    m("getDay", 0, |vm, a| get(vm, a, 7, true)),
    m("getFullYear", 0, |vm, a| get(vm, a, 0, true)),
    m("getHours", 0, |vm, a| get(vm, a, 3, true)),
    m("getMilliseconds", 0, |vm, a| get(vm, a, 6, true)),
    m("getMinutes", 0, |vm, a| get(vm, a, 4, true)),
    m("getMonth", 0, |vm, a| get(vm, a, 1, true)),
    m("getSeconds", 0, |vm, a| get(vm, a, 5, true)),
    m("getTime", 0, |vm, a| Ok(Value::num(this(vm, a)?.1))),
    m("getTimezoneOffset", 0, |vm, a| {
        let (_, t) = this(vm, a)?;
        if t.is_nan() {
            return Ok(Value::NAN);
        }
        Ok(Value::num(0.0 - vm.zone(t)))
    }),
    m("getUTCDate", 0, |vm, a| get(vm, a, 2, false)),
    m("getUTCDay", 0, |vm, a| get(vm, a, 7, false)),
    m("getUTCFullYear", 0, |vm, a| get(vm, a, 0, false)),
    m("getUTCHours", 0, |vm, a| get(vm, a, 3, false)),
    m("getUTCMilliseconds", 0, |vm, a| get(vm, a, 6, false)),
    m("getUTCMinutes", 0, |vm, a| get(vm, a, 4, false)),
    m("getUTCMonth", 0, |vm, a| get(vm, a, 1, false)),
    m("getUTCSeconds", 0, |vm, a| get(vm, a, 5, false)),
    m("getYear", 0, |vm, a| {
        let y = get(vm, a, 0, true)?;
        Ok(y.as_num().map_or(y, |y| Value::num(y - 1900.0)))
    }),
    m("setDate", 1, |vm, a| set(vm, a, 2, 1, true)),
    m("setFullYear", 3, |vm, a| set(vm, a, 0, 3, true)),
    m("setHours", 4, |vm, a| set(vm, a, 3, 4, true)),
    m("setMilliseconds", 1, |vm, a| set(vm, a, 6, 1, true)),
    m("setMinutes", 3, |vm, a| set(vm, a, 4, 3, true)),
    m("setMonth", 2, |vm, a| set(vm, a, 1, 2, true)),
    m("setSeconds", 2, |vm, a| set(vm, a, 5, 2, true)),
    m("setTime", 1, |vm, a| {
        let (o, _) = this(vm, a)?;
        let v = vm.arg(a, 0);
        let t = clip(vm.to_number(v)?);
        Ok(store(vm, o, t))
    }),
    m("setUTCDate", 1, |vm, a| set(vm, a, 2, 1, false)),
    m("setUTCFullYear", 3, |vm, a| set(vm, a, 0, 3, false)),
    m("setUTCHours", 4, |vm, a| set(vm, a, 3, 4, false)),
    m("setUTCMilliseconds", 1, |vm, a| set(vm, a, 6, 1, false)),
    m("setUTCMinutes", 3, |vm, a| set(vm, a, 4, 3, false)),
    m("setUTCMonth", 2, |vm, a| set(vm, a, 1, 2, false)),
    m("setUTCSeconds", 2, |vm, a| set(vm, a, 5, 2, false)),
    m("setYear", 1, |vm, a| {
        let (o, t) = this(vm, a)?;
        let v = vm.arg(a, 0);
        let y = full_year(vm.to_number(v)?);
        let t = if t.is_nan() { 0.0 } else { vm.to_local(t) };
        let mut p = parts(t);
        p[0] = y;
        let t = clip(vm.to_utc(make(&p)));
        Ok(store(vm, o, t))
    }),
    m("toDateString", 0, |vm, a| text(vm, a, |p, _| date_text(p))),
    m("toISOString", 0, |vm, a| {
        let (_, t) = this(vm, a)?;
        if t.is_nan() {
            return vm.range_error("the date is not valid");
        }
        Ok(vm.string(&iso_text(t)))
    }),
    m("toJSON", 1, |vm, a| {
        let o = vm.to_object(a.this)?;
        let v = vm.to_primitive(Value::obj(o), Hint::Number)?;
        if v.as_num().is_some_and(|n| !n.is_finite()) {
            return Ok(Value::NULL);
        }
        let key = vm.key("toISOString");
        vm.invoke_method(Value::obj(o), key, &[])
    }),
    m("toLocaleDateString", 0, |vm, a| {
        text(vm, a, |p, _| local_date(p))
    }),
    m("toLocaleString", 0, |vm, a| {
        text(vm, a, |p, _| {
            format!("{}, {}", local_date(p), local_time(p))
        })
    }),
    m("toLocaleTimeString", 0, |vm, a| {
        text(vm, a, |p, _| local_time(p))
    }),
    m("toString", 0, |vm, a| {
        text(vm, a, |p, z| {
            format!("{} {}", date_text(p), time_text(p, z))
        })
    }),
    m("toTimeString", 0, |vm, a| text(vm, a, time_text)),
    m("toUTCString", 0, |vm, a| {
        let (_, t) = this(vm, a)?;
        if t.is_nan() {
            return Ok(vm.string("Invalid Date"));
        }
        let p = parts(t);
        let (day, month) = (DAYS[p[7] as usize], MONTHS[p[1] as usize]);
        let s = format!(
            "{day}, {:02} {month} {} {:02}:{:02}:{:02} GMT",
            p[2],
            year_text(p[0]),
            p[3],
            p[4],
            p[5]
        );
        Ok(vm.string(&s))
    }),
    Item::Alias(Name::Text("toGMTString"), "toUTCString"),
    m("valueOf", 0, |vm, a| Ok(Value::num(this(vm, a)?.1))),
    Item::SymMethod(
        |s| s.to_primitive,
        def("[Symbol.toPrimitive]", 1, |vm, a| {
            let Some(o) = a.this.as_obj() else {
                return vm.type_error("this is not an object");
            };
            let hint = vm.arg(a, 0).as_str().map(|s| vm.heap.flat(s).to_rust());
            let hint = match hint.as_deref() {
                Some("number") => Hint::Number,
                Some("string" | "default") => Hint::String,
                _ => return vm.type_error("the hint must be 'default', 'number' or 'string'"),
            };
            vm.ordinary_to_primitive(o, hint)
        }),
        attr::C,
    ),
];

/// Reads a date in the form of the standard, or in one of the forms that all browsers
/// know. NaN if it is something else.
fn parse(vm: &mut Vm, s: &str) -> f64 {
    let s = s.trim();
    if s.starts_with("-000000") {
        return f64::NAN;
    }
    match parse_iso(s) {
        Some((t, true)) => clip(vm.to_utc(t)),
        Some((t, false)) => clip(t),
        None => match parse_words(s) {
            Some((t, true)) => clip(vm.to_utc(t)),
            Some((t, false)) => clip(t),
            None => f64::NAN,
        },
    }
}

struct Digits<'a>(&'a [u8]);

impl Digits<'_> {
    fn number(&mut self, n: usize) -> Option<f64> {
        let d = self.0.get(..n)?;
        if !d.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.0 = &self.0[n..];
        Some(d.iter().fold(0.0, |v, b| v * 10.0 + (b - b'0') as f64))
    }

    fn eat(&mut self, c: &[u8]) -> bool {
        match self.0.first() {
            Some(b) if c.contains(b) => {
                self.0 = &self.0[1..];
                true
            }
            _ => false,
        }
    }
}

/// The time, and whether it is local.
fn parse_iso(s: &str) -> Option<(f64, bool)> {
    let mut d = Digits(s.as_bytes());
    let year = if d.eat(b"+") {
        d.number(6)?
    } else if d.eat(b"-") {
        let y = d.number(6)?;
        if y == 0.0 {
            return None;
        }
        -y
    } else {
        d.number(4)?
    };
    let mut p = [year, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    if d.eat(b"-") {
        p[1] = d.number(2)? - 1.0;
        if d.eat(b"-") {
            p[2] = d.number(2)?;
        }
    }
    let mut local = false;
    let mut zone = 0.0;
    if d.eat(b"Tt ") {
        local = true;
        p[3] = d.number(2)?;
        if !d.eat(b":") {
            return None;
        }
        p[4] = d.number(2)?;
        if d.eat(b":") {
            p[5] = d.number(2)?;
            if d.eat(b".,") {
                let n = d.0.iter().take_while(|b| b.is_ascii_digit()).count();
                if n == 0 {
                    return None;
                }
                let v = std::str::from_utf8(&d.0[..n]).ok()?;
                p[6] = (format!("0.{v}").parse::<f64>().ok()? * 1000.0 + 1e-7).floor();
                d.0 = &d.0[n..];
            }
        }
        if d.eat(b"Zz") {
            local = false;
        } else if let Some(&sign @ (b'+' | b'-')) = d.0.first() {
            d.0 = &d.0[1..];
            let h = d.number(2)?;
            d.eat(b":");
            let m = d.number(2)?;
            if h > 23.0 || m > 59.0 {
                return None;
            }
            zone = (h * 60.0 + m) * if sign == b'-' { -1.0 } else { 1.0 };
            local = false;
        }
    }
    let ok = d.0.is_empty()
        && (0.0..12.0).contains(&p[1])
        && p[2] >= 1.0
        && p[2] <= days(p[0], p[1] + 1.0, 1.0) - days(p[0], p[1], 1.0)
        && p[4] < 60.0
        && p[5] < 60.0
        && (p[3] < 24.0 || p[3] == 24.0 && p[4] == 0.0 && p[5] == 0.0 && p[6] == 0.0);
    ok.then(|| (make(&p) - zone * 60_000.0, local))
}

/// Dates like `Tue, 1 Mar 2022 10:00:00 GMT`, `March 1, 2022` or `3/1/2022`.
fn parse_words(s: &str) -> Option<(f64, bool)> {
    let b = s.as_bytes();
    let (mut month, mut day, mut year) = (None, None, None);
    let mut time: Option<[f64; 3]> = None;
    let mut zone: Option<f64> = None;
    let mut pm = None;
    let mut ms = 0.0;
    let mut numbers: Vec<(f64, usize)> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'(' {
            // Comments are skipped.
            let mut depth = 0;
            while i < b.len() {
                depth += (b[i] == b'(') as i32 - (b[i] == b')') as i32;
                i += 1;
                if depth == 0 {
                    break;
                }
            }
        } else if c.is_ascii_digit() {
            let from = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i - from > 9 {
                return None;
            }
            let n: f64 = s[from..i].parse().ok()?;
            if b.get(i) == Some(&b':') && time.is_none() {
                let mut t = [n, 0.0, 0.0];
                for slot in &mut t[1..] {
                    if b.get(i) != Some(&b':') {
                        break;
                    }
                    let from = i + 1;
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    *slot = s[from..i].parse().ok()?;
                }
                if b.get(i) == Some(&b'.') {
                    let from = i;
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    let part = format!("0{}", &s[from..i]).parse::<f64>().ok()?;
                    ms = (part * 1000.0 + 1e-7).floor();
                }
                time = Some(t);
            } else {
                numbers.push((n, i - from));
            }
        } else if c.is_ascii_alphabetic() {
            let from = i;
            while i < b.len() && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            let w = s[from..i].to_ascii_lowercase();
            match w.as_str() {
                "am" => pm = Some(false),
                "pm" => pm = Some(true),
                "z" | "gmt" | "ut" | "utc" => zone = Some(zone.unwrap_or(0.0)),
                "est" => zone = Some(-300.0),
                "edt" => zone = Some(-240.0),
                "cst" => zone = Some(-360.0),
                "cdt" => zone = Some(-300.0),
                "mst" => zone = Some(-420.0),
                "mdt" => zone = Some(-360.0),
                "pst" => zone = Some(-480.0),
                "pdt" => zone = Some(-420.0),
                "t" => {}
                _ if w.len() >= 3 => {
                    if let Some(m) = MONTHS
                        .iter()
                        .position(|m| w.starts_with(&m.to_ascii_lowercase()))
                    {
                        month = Some(m as f64);
                    } else if !DAYS.iter().any(|d| w.starts_with(&d.to_ascii_lowercase())) {
                        return None;
                    }
                }
                _ => return None,
            }
        } else if (c == b'+' || c == b'-') && time.is_some() {
            let from = i + 1;
            i += 1;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b':') {
                i += 1;
            }
            let t = s[from..i].replace(':', "");
            let n: f64 = t.parse().ok()?;
            let minutes = if t.len() <= 2 {
                n * 60.0
            } else {
                (n / 100.0).floor() * 60.0 + n % 100.0
            };
            zone = Some(if c == b'-' { -minutes } else { minutes });
        } else {
            i += 1;
        }
    }
    let full = |(n, len): (f64, usize)| {
        if len > 2 {
            n
        } else if n < 50.0 {
            2000.0 + n
        } else {
            1900.0 + n
        }
    };
    if month.is_some() {
        for &(n, len) in &numbers {
            if day.is_none() && len <= 2 && (1.0..=31.0).contains(&n) {
                day = Some(n);
            } else if year.is_none() {
                year = Some(full((n, len)));
            } else {
                return None;
            }
        }
    } else {
        // Only numbers: the American order, or the year first.
        let [x, y, z] = numbers[..] else { return None };
        if x.1 > 2 || x.0 > 31.0 {
            (year, month, day) = (Some(full(x)), Some(y.0 - 1.0), Some(z.0));
        } else {
            (month, day, year) = (Some(x.0 - 1.0), Some(y.0), Some(full(z)));
        }
    }
    let (month, day, year) = (month?, day.unwrap_or(1.0), year.unwrap_or(2001.0));
    let mut t = time.unwrap_or([0.0; 3]);
    if let Some(pm) = pm {
        if !(1.0..=12.0).contains(&t[0]) {
            return None;
        }
        t[0] = t[0] % 12.0 + if pm { 12.0 } else { 0.0 };
    }
    if !(0.0..12.0).contains(&month)
        || !(1.0..=31.0).contains(&day)
        || t[0] > 24.0
        || t[1] > 59.0
        || t[2] > 59.0
    {
        return None;
    }
    let at = make(&[year, month, day, t[0], t[1], t[2], ms]);
    Some((at - zone.unwrap_or(0.0) * 60_000.0, zone.is_none()))
}
