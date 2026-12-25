//! What a style says about movement: `transition`, `animation` and `@keyframes`.

use crate::parser::{Declaration, find, split};
use crate::style::words;
use crate::value::number;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// Longer lists are cut.
const MAX_LIST: usize = 32;
const MAX_FRAMES: usize = 200;
/// In seconds. It keeps the numbers exact enough.
const MAX_TIME: f32 = 1e6;

/// Values that few elements set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    pub transitions: Vec<Transition>,
    pub animations: Vec<Animation>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    /// A property, or "all".
    pub property: Box<str>,
    pub timing: Timing,
}

/// In seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Timing {
    pub duration: f32,
    pub delay: f32,
    pub curve: Curve,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    pub name: Box<str>,
    pub timing: Timing,
    /// Can be infinite.
    pub count: f32,
    pub direction: Direction,
    /// It has an effect before it starts, and after its end.
    pub fills: (bool, bool),
    pub paused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// How far something is after a part of its time.
#[derive(Clone, Debug, PartialEq)]
pub enum Curve {
    Even,
    /// The two inner points of a Bézier curve from (0, 0) to (1, 1).
    Bezier([f32; 4]),
    /// Number of steps, and whether there is a jump at the start and at the end.
    Steps(u32, bool, bool),
    /// Times with their values.
    Points(Arc<[(f32, f32)]>),
}

pub(crate) const EASE: Curve = Curve::Bezier([0.25, 0.1, 0.25, 1.0]);

/// A `@keyframes` rule: times from 0 to 1 with what is set there.
pub(crate) type Keyframes = Rc<[Keyframe]>;

#[derive(Debug)]
pub(crate) struct Keyframe {
    pub at: f32,
    /// Between this one and the next.
    pub curve: Option<Curve>,
    pub declarations: Vec<Declaration>,
}

pub(crate) type AllKeyframes = HashMap<Box<str>, Keyframes>;

impl Curve {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let Some((name, args)) = text.split_once('(') else {
            return Some(match text {
                "linear" => Self::Even,
                "ease" => EASE,
                "ease-in" => Self::Bezier([0.42, 0.0, 1.0, 1.0]),
                "ease-out" => Self::Bezier([0.0, 0.0, 0.58, 1.0]),
                "ease-in-out" => Self::Bezier([0.42, 0.0, 0.58, 1.0]),
                "step-start" => Self::Steps(1, true, false),
                "step-end" => Self::Steps(1, false, true),
                _ => return None,
            });
        };
        let args: Vec<&str> = args.strip_suffix(')')?.split(',').map(str::trim).collect();
        match name {
            "cubic-bezier" => {
                let numbers: Vec<f32> =
                    args.iter().map(|arg| number(arg)).collect::<Option<_>>()?;
                let points: [f32; 4] = numbers.try_into().ok()?;
                let is_time = |x: f32| (0.0..=1.0).contains(&x);
                (is_time(points[0]) && is_time(points[2])).then_some(Self::Bezier(points))
            }
            "steps" => {
                let count: u32 = args.first()?.parse().ok()?;
                let (start, end) = match args.get(1).copied().unwrap_or("end") {
                    "start" | "jump-start" => (true, false),
                    "end" | "jump-end" => (false, true),
                    "jump-both" => (true, true),
                    "jump-none" if count > 1 => (false, false),
                    _ => return None,
                };
                (count > 0).then_some(Self::Steps(count, start, end))
            }
            "linear" => {
                let mut points: Vec<(Option<f32>, f32)> = Vec::new();
                for arg in args.into_iter().take(MAX_FRAMES) {
                    let words = words(arg);
                    let value = words.iter().find_map(|word| number(word))?;
                    let times = words.iter().filter_map(|word| word.strip_suffix('%'));
                    let times: Vec<f32> = times.filter_map(number).collect();
                    if times.is_empty() {
                        points.push((None, value));
                    }
                    points.extend(times.iter().map(|time| (Some(time / 100.0), value)));
                }
                spread(points).map(|points| Self::Points(points.into()))
            }
            _ => None,
        }
    }

    /// `before`: the time has not begun yet, which matters for steps.
    pub fn at(&self, time: f32, before: bool) -> f32 {
        match self {
            Self::Even => time,
            Self::Bezier(points) => bezier(*points, time),
            Self::Steps(count, start, end) => {
                let count = *count as f32;
                let mut step = (time * count).floor() + f32::from(u8::from(*start));
                if before && (time * count).fract() == 0.0 {
                    step -= 1.0;
                }
                let jumps = count - 1.0 + f32::from(u8::from(*start)) + f32::from(u8::from(*end));
                // Outside of its time it stays at the ends.
                if time >= 0.0 {
                    step = step.max(0.0);
                }
                if time <= 1.0 {
                    step = step.min(jumps);
                }
                step / jumps
            }
            Self::Points(points) => {
                let next = points.partition_point(|point| point.0 <= time);
                let next = next.clamp(1, points.len() - 1);
                let ((from, a), (to, b)) = (points[next - 1], points[next]);
                if to <= from {
                    return b;
                }
                a + (b - a) * (time - from) / (to - from)
            }
        }
    }

    /// The time of the next jump after this one, if there is nothing between jumps.
    pub(crate) fn next_step(&self, time: f32) -> Option<f32> {
        match self {
            Self::Steps(count, ..) => {
                let count = *count as f32;
                Some(((time * count + 1e-4).floor() + 1.0) / count)
            }
            _ => None,
        }
    }
}

/// Points without a time get one between their neighbours.
fn spread(points: Vec<(Option<f32>, f32)>) -> Option<Vec<(f32, f32)>> {
    let last = points.len().checked_sub(1).filter(|last| *last > 0)?;
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(points.len());
    for (at, (time, value)) in points.iter().enumerate() {
        let least = out.last().map_or(0.0, |point| point.0);
        let time = time.unwrap_or_else(|| {
            let later = (at..=last).find_map(|at| Some((at, points[at].0?)));
            let (next, end) = later.unwrap_or((last, 1.0));
            match (at, next - at) {
                (0, _) => 0.0,
                (_, 0) => end,
                (_, left) => least + (end - least) / (left + 1) as f32,
            }
        });
        out.push((time.max(least), *value));
    }
    Some(out)
}

fn bezier([x1, y1, x2, y2]: [f32; 4], time: f32) -> f32 {
    if time <= 0.0 || time >= 1.0 {
        // Outside it goes on in the direction that it has at the end.
        let (start, x, y) = match time <= 0.0 {
            true => (0.0, x1, y1),
            false => (1.0, 1.0 - x2, 1.0 - y2),
        };
        let slope = if x > 0.0 { y / x } else { 0.0 };
        return start + (time - start) * slope;
    }
    let along = |a: f32, b: f32, t: f32| {
        let left = 1.0 - t;
        3.0 * left * left * t * a + 3.0 * left * t * t * b + t * t * t
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if along(x1, x2, middle) < time {
            low = middle;
        } else {
            high = middle;
        }
    }
    along(y1, y2, low)
}

fn time(text: &str) -> Option<f32> {
    let value = match text.strip_suffix("ms") {
        Some(text) => number(text)? / 1000.0,
        None => number(text.strip_suffix('s')?)?,
    };
    Some(value.clamp(-MAX_TIME, MAX_TIME))
}

fn direction(word: &str) -> Option<Direction> {
    Some(match word {
        "normal" => Direction::Normal,
        "reverse" => Direction::Reverse,
        "alternate" => Direction::Alternate,
        "alternate-reverse" => Direction::AlternateReverse,
        _ => return None,
    })
}

fn fills(word: &str) -> Option<(bool, bool)> {
    Some(match word {
        "none" => (false, false),
        "forwards" => (false, true),
        "backwards" => (true, false),
        "both" => (true, true),
        _ => return None,
    })
}

fn count(word: &str) -> Option<f32> {
    match word {
        "infinite" => Some(f32::INFINITY),
        _ => number(word).filter(|count| *count >= 0.0),
    }
}

fn paused(word: &str) -> Option<bool> {
    match word {
        "running" => Some(false),
        "paused" => Some(true),
        _ => None,
    }
}

/// The lists behind `transition` and `animation`. Each has its own length, and short ones start
/// again.
#[derive(Default)]
struct Lists {
    names: Vec<Box<str>>,
    durations: Vec<f32>,
    delays: Vec<f32>,
    curves: Vec<Curve>,
    counts: Vec<f32>,
    directions: Vec<Direction>,
    fills: Vec<(bool, bool)>,
    paused: Vec<bool>,
}

fn nth<T: Clone>(list: &[T], at: usize, other: T) -> T {
    match list.len() {
        0 => other,
        len => list[at % len].clone(),
    }
}

impl Lists {
    fn apply(&mut self, name: &str, value: &str, moves: bool) {
        let parts = split(value, b',').into_iter().take(MAX_LIST);
        // Names of keyframes keep their case.
        let parts: Vec<(&str, String)> = parts
            .map(|part| (part.trim(), part.trim().to_ascii_lowercase()))
            .collect();
        fn all<T>(parts: &[(&str, String)], read: impl Fn(&str) -> Option<T>, to: &mut Vec<T>) {
            if let Some(found) = parts.iter().map(|(_, part)| read(part)).collect() {
                *to = found;
            }
        }
        match name {
            "" => {
                *self = Self::default();
                for (part, lower) in &parts {
                    self.shorthand(part, lower, moves);
                }
            }
            "name" => self.names = parts.iter().map(|(part, _)| unquoted(part)).collect(),
            "property" => self.names = parts.into_iter().map(|(_, part)| part.into()).collect(),
            "duration" => all(
                &parts,
                |part| Some(time(part)?.max(0.0)),
                &mut self.durations,
            ),
            "delay" => all(&parts, time, &mut self.delays),
            "timing-function" => all(&parts, Curve::parse, &mut self.curves),
            "iteration-count" => all(&parts, count, &mut self.counts),
            "direction" => all(&parts, direction, &mut self.directions),
            "fill-mode" => all(&parts, fills, &mut self.fills),
            "play-state" => all(&parts, paused, &mut self.paused),
            _ => {}
        }
    }

    /// One part of a shorthand. `moves`: it is one of `animation`.
    fn shorthand(&mut self, part: &str, lower: &str, moves: bool) {
        let (mut times, mut name) = ([None; 2], None);
        let (mut curve, mut runs) = (None, None);
        let (mut turns, mut keeps, mut rests) = (None, None, None);
        for (word, lower) in words(part).into_iter().zip(words(lower)) {
            if let Some(found) = time(lower) {
                let free = times.iter_mut().find(|time| time.is_none());
                free.into_iter().for_each(|time| *time = Some(found));
            } else if curve.is_none() && Curve::parse(lower).is_some() {
                curve = Curve::parse(lower);
            } else if moves && runs.is_none() && count(lower).is_some() {
                runs = count(lower);
            } else if moves && turns.is_none() && direction(lower).is_some() {
                turns = direction(lower);
            } else if moves && keeps.is_none() && fills(lower).is_some() {
                keeps = fills(lower);
            } else if moves && rests.is_none() && paused(lower).is_some() {
                rests = paused(lower);
            } else {
                name = Some(if moves { unquoted(word) } else { lower.into() });
            }
        }
        let other = if moves { "none" } else { "all" };
        self.names.push(name.unwrap_or_else(|| other.into()));
        self.durations.push(times[0].unwrap_or(0.0).max(0.0));
        self.delays.push(times[1].unwrap_or(0.0));
        self.curves.push(curve.unwrap_or(EASE));
        self.counts.push(runs.unwrap_or(1.0));
        self.directions.push(turns.unwrap_or(Direction::Normal));
        self.fills.push(keeps.unwrap_or_default());
        self.paused.push(rests.unwrap_or_default());
    }

    fn timing(&self, at: usize) -> Timing {
        Timing {
            duration: nth(&self.durations, at, 0.0),
            delay: nth(&self.delays, at, 0.0),
            curve: nth(&self.curves, at, EASE),
        }
    }
}

fn unquoted(name: &str) -> Box<str> {
    name.trim_matches(['"', '\'']).into()
}

/// The part of a property name after `transition` or `animation`, and whether it is the latter.
fn part(name: &str) -> Option<(&str, bool)> {
    let transition = name.strip_prefix("transition");
    let (rest, moves) = match transition {
        Some(rest) => (rest, false),
        None => (name.strip_prefix("animation")?, true),
    };
    Some((rest.trim_start_matches('-'), moves))
}

pub(crate) fn is_motion(name: &str) -> bool {
    part(name).is_some()
}

/// Puts the properties together. Nothing if they have no effect.
pub(crate) fn build(raw: &[(Box<str>, Box<str>)], parent: Option<&Motion>) -> Option<Arc<Motion>> {
    let mut lists = [Lists::default(), Lists::default()];
    let mut inherited = [false; 2];
    for (name, value) in raw {
        let Some((rest, moves)) = part(name) else {
            continue;
        };
        let at = usize::from(moves);
        inherited[at] = value.eq_ignore_ascii_case("inherit");
        match value.to_ascii_lowercase().as_str() {
            "inherit" => {}
            "initial" | "unset" | "revert" | "revert-layer" if rest.is_empty() => {
                lists[at] = Lists::default();
            }
            _ => lists[at].apply(rest, value, moves),
        }
    }
    let [changes, moves] = lists;
    let mut motion = Motion::default();
    let names = match changes.names.is_empty() {
        true => &["all".into()][..],
        false => &changes.names[..],
    };
    for (at, name) in names
        .iter()
        .enumerate()
        .filter(|(_, name)| ***name != *"none")
    {
        motion.transitions.push(Transition {
            property: name.clone(),
            timing: changes.timing(at),
        });
    }
    // One without time still counts if it takes the place of an earlier one.
    let lasts = |timing: &Timing| {
        timing.duration > 0.0 && timing.duration + timing.delay > 0.0 || timing.delay > 0.0
    };
    if !motion.transitions.iter().any(|one| lasts(&one.timing)) {
        motion.transitions.clear();
    }
    for (at, name) in moves.names.iter().enumerate() {
        if &**name == "none" || name.is_empty() {
            continue;
        }
        motion.animations.push(Animation {
            name: name.clone(),
            timing: moves.timing(at),
            count: nth(&moves.counts, at, 1.0),
            direction: nth(&moves.directions, at, Direction::Normal),
            fills: nth(&moves.fills, at, (false, false)),
            paused: nth(&moves.paused, at, false),
        });
    }
    if let Some(parent) = parent {
        if inherited[0] {
            motion.transitions.clone_from(&parent.transitions);
        }
        if inherited[1] {
            motion.animations.clone_from(&parent.animations);
        }
    }
    (motion != Motion::default()).then(|| Arc::new(motion))
}

/// Reads the inside of `@keyframes`.
pub(crate) fn keyframes(
    mut css: &str,
    declarations: impl Fn(&str) -> Vec<Declaration>,
) -> Keyframes {
    let mut out: Vec<Keyframe> = Vec::new();
    while out.len() < MAX_FRAMES {
        let end = find(css, b"{");
        let Some(body) = css.get(end + 1..) else {
            break;
        };
        let close = find(body, b"}");
        for at in css[..end].split(',') {
            let at = match at.trim().to_ascii_lowercase().as_str() {
                "from" => Some(0.0),
                "to" => Some(1.0),
                at => at.strip_suffix('%').and_then(number).map(|at| at / 100.0),
            };
            let Some(at) = at.filter(|at| (0.0..=1.0).contains(at)) else {
                continue;
            };
            let mut declarations = declarations(&body[..close]);
            // Only the curve counts here, and important values do not exist.
            let is_curve = |own: &Declaration| own.property.is("animation-timing-function");
            let curve = declarations.iter().rfind(|own| is_curve(own));
            let curve = curve.and_then(|own| Curve::parse(&own.value.to_ascii_lowercase()));
            declarations.retain(|own| !own.important && !own.property.is_motion());
            out.push(Keyframe {
                at,
                curve,
                declarations,
            });
        }
        css = body.get(close + 1..).unwrap_or("");
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(css: &str) -> Motion {
        let raw = css.split(';').filter_map(|part| part.split_once(':'));
        let raw: Vec<_> = raw
            .map(|(name, value)| (name.trim().into(), value.into()))
            .collect();
        build(&raw, None).map_or_else(Motion::default, |motion| (*motion).clone())
    }

    #[test]
    fn reads_transitions() {
        let found = read("transition: opacity .2s ease-in 100ms, Transform 1s steps(2, start)");
        let [first, second] = &found.transitions[..] else {
            panic!("{found:?}");
        };
        assert_eq!(
            (&*first.property, &*second.property),
            ("opacity", "transform")
        );
        assert_eq!((first.timing.duration, first.timing.delay), (0.2, 0.1));
        assert_eq!(second.timing.curve, Curve::Steps(2, true, false));
        let found = read("transition-property: a, b, c; transition-duration: 1s, 2s");
        let times: Vec<_> = found
            .transitions
            .iter()
            .map(|one| one.timing.duration)
            .collect();
        assert_eq!(times, [1.0, 2.0, 1.0]);
        for nothing in [
            "transition: none",
            "transition: all 0s",
            "transition-delay: -1s",
            "x:y",
        ] {
            assert_eq!(read(nothing), Motion::default(), "{nothing}");
        }
        assert_eq!(&*read("transition: 1s").transitions[0].property, "all");
    }

    #[test]
    fn reads_animations() {
        let found = read("animation: 2s linear .5s infinite alternate both paused Spin, 'x' 1s");
        let one = &found.animations[0];
        assert_eq!(
            (&*one.name, one.timing.duration, one.timing.delay),
            ("Spin", 2.0, 0.5)
        );
        assert!(one.count.is_infinite() && one.paused && one.fills == (true, true));
        assert_eq!(
            (one.direction, &one.timing.curve),
            (Direction::Alternate, &Curve::Even)
        );
        assert_eq!(
            (&*found.animations[1].name, found.animations[1].count),
            ("x", 1.0)
        );
        assert_eq!(read("animation: none"), Motion::default());
        // The shorthand takes everything back.
        let found = read("animation-duration: 9s; animation: a 1s; animation-iteration-count: 3");
        assert_eq!(
            (
                found.animations[0].timing.duration,
                found.animations[0].count
            ),
            (1.0, 3.0)
        );
    }

    #[test]
    fn follows_curves() {
        let at = |curve: &str, time| Curve::parse(curve).unwrap().at(time, false);
        assert_eq!((at("ease", 0.0), at("ease", 1.0)), (0.0, 1.0));
        assert!((at("ease", 0.5) - 0.8024).abs() < 1e-3);
        assert!((at("ease-in-out", 0.5) - 0.5).abs() < 1e-3);
        assert!(at("cubic-bezier(.5, 2, .5, 2)", 0.6) > 1.0);
        let steps = |curve: &str| [0.0, 0.3, 0.5, 0.9, 1.0].map(|time| at(curve, time));
        assert_eq!(steps("steps(2)"), [0.0, 0.0, 0.5, 0.5, 1.0]);
        assert_eq!(steps("steps(2, start)"), [0.5, 0.5, 1.0, 1.0, 1.0]);
        assert_eq!(steps("steps(2, jump-none)"), [0.0, 0.0, 1.0, 1.0, 1.0]);
        assert_eq!(at("linear(0, 0.5 20%, 1)", 0.2), 0.5);
        assert!((at("linear(0, 0.5 20%, 1)", 0.6) - 0.75).abs() < 1e-6);
        for wrong in [
            "steps(0)",
            "cubic-bezier(2,0,0,0)",
            "linear(1)",
            "steps(1, jump-none)",
            "x",
        ] {
            assert_eq!(Curve::parse(wrong), None, "{wrong}");
        }
        let steps = Curve::parse("steps(4)").unwrap();
        assert_eq!(
            (steps.next_step(0.0), steps.next_step(0.25)),
            (Some(0.25), Some(0.5))
        );
    }
}
