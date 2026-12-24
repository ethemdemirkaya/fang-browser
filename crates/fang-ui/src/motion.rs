//! How things move. Times and curves are the ones of Chromium, see docs/HAREKET.md.

use std::time::{Duration, Instant};

/// Tabs that open, close or make room.
pub const TAB: Duration = Duration::from_millis(200);
/// Light under the mouse on a tab.
pub const TAB_GLOW: Duration = Duration::from_millis(200);
/// Light under the mouse on a button.
pub const BUTTON_GLOW: Duration = Duration::from_millis(250);
/// Switches in the settings.
pub const SWITCH: Duration = Duration::from_millis(80);
/// A menu or dialog that closes.
pub const FADE_AWAY: Duration = Duration::from_millis(100);
/// The card with the whole title of a tab: how it comes, goes, and moves to the next tab.
pub const CARD_IN: Duration = Duration::from_millis(200);
pub const CARD_OUT: Duration = Duration::from_millis(150);
pub const CARD_MOVE: Duration = Duration::from_millis(200);
/// A card that was seen so short ago comes back without waiting.
pub const CARD_AGAIN: Duration = Duration::from_millis(300);
/// Menus, dialogs and new pages.
pub const FADE: Duration = Duration::from_millis(120);
/// Scrolling with the keyboard.
pub const KEY_SCROLL: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Even,
    /// Fast at first.
    Out,
    /// Slow at first.
    In,
    /// The two inner points of a Bézier curve from (0, 0) to (1, 1).
    Bezier(f32, f32, f32, f32),
}

/// Fast at first and very slow at the end.
pub const FAST_OUT_SLOW_IN: Curve = Curve::Bezier(0.4, 0.0, 0.2, 1.0);
const EASE_IN_OUT: Curve = Curve::Bezier(0.42, 0.0, 0.58, 1.0);

impl Curve {
    /// How far the movement is after this part of its time. Both go from 0 to 1.
    pub fn at(self, time: f32) -> f32 {
        let time = time.clamp(0.0, 1.0);
        match self {
            Self::Even => time,
            Self::Out => 1.0 - (1.0 - time) * (1.0 - time),
            Self::In => time * time,
            Self::Bezier(x1, y1, x2, y2) => {
                if time == 0.0 || time == 1.0 {
                    return time;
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
        }
    }
}

/// A number on its way to another one.
#[derive(Clone, Copy, Debug)]
pub struct Slide {
    from: f32,
    to: f32,
    start: Instant,
    length: Duration,
    curve: Curve,
}

impl Slide {
    pub fn resting(value: f32, now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            length: Duration::ZERO,
            curve: Curve::Out,
        }
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    fn part(&self, now: Instant) -> f32 {
        let passed = now.saturating_duration_since(self.start).as_secs_f32();
        if self.length.is_zero() {
            1.0
        } else {
            (passed / self.length.as_secs_f32()).min(1.0)
        }
    }

    pub fn at(&self, now: Instant) -> f32 {
        let part = self.part(now);
        if part >= 1.0 {
            return self.to;
        }
        self.from + (self.to - self.from) * self.curve.at(part)
    }

    pub fn is_moving(&self, now: Instant) -> bool {
        self.from != self.to && self.part(now) < 1.0
    }

    /// Goes to another place from where it is now. Nothing changes if it is already going there.
    pub fn go(&mut self, to: f32, now: Instant, length: Duration, curve: Curve) {
        if to != self.to {
            *self = Self {
                from: self.at(now),
                to,
                start: now,
                length,
                curve,
            };
        }
    }

    /// Scrolls on to another place. The speed does not jump, so that several steps of the
    /// wheel become one movement.
    pub fn scroll(&mut self, to: f32, now: Instant, length: Duration) {
        if to == self.to {
            return;
        }
        let from = self.at(now);
        let mut curve = EASE_IN_OUT;
        if self.is_moving(now) && to != from {
            const STEP: Duration = Duration::from_millis(2);
            let speed = (self.at(now + STEP) - from) / STEP.as_secs_f32();
            let slope = (speed * length.as_secs_f32() / (to - from)).clamp(-1000.0, 1000.0);
            curve = Curve::Bezier(0.42, 0.42 * slope, 0.58, 1.0);
        }
        *self = Self {
            from,
            to,
            start: now,
            length,
            curve,
        };
    }
}

/// How long the wheel moves the page: 200 ms for small steps, 100 ms for large ones.
pub fn wheel_length(distance: f32) -> Duration {
    let sixtieths = (12.0 - (distance.abs() - 120.0) / 60.0).clamp(6.0, 12.0);
    Duration::from_millis((sixtieths / 60.0 * 1000.0).round() as u64)
}

/// How long the mouse has to stay on a tab before its card comes. Narrow tabs show less of
/// their title, so theirs comes sooner.
pub fn card_delay(width: f32, narrowest: f32, widest: f32) -> Duration {
    let part = (width - narrowest).max(0.0) + 1.0;
    let part = part.ln() / ((widest - narrowest).max(1.0) + 1.0).ln();
    Duration::from_millis(300 + (part.clamp(0.0, 1.0) * 500.0) as u64)
}

/// The arc of the sign of loading tabs: where it starts and how long it is, in degrees.
pub fn loading_arc(seconds: f32) -> (f32, f32) {
    const LONGEST: f32 = 270.0;
    const SHORTEST: f32 = 5.0;
    let ratio = seconds * 1.5;
    let frame = ratio.floor();
    let mut sweep = LONGEST * FAST_OUT_SLOW_IN.at(ratio - frame);
    let shrinking = frame as i64 % 2 == 0;
    if shrinking {
        sweep -= LONGEST;
    }
    let mut start = 270.0 + seconds / 1.568 * 360.0 + (frame as i64 / 2 % 4) as f32 * LONGEST;
    if sweep.abs() < SHORTEST {
        // The missing part is added behind, where the arc was before and will be next.
        if shrinking {
            sweep = -SHORTEST;
        } else {
            start -= SHORTEST - sweep;
            sweep = SHORTEST;
        }
    }
    let first = if shrinking { start + sweep } else { start };
    (first.rem_euclid(360.0), sweep.abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_millis(200);

    fn after(start: Instant, milliseconds: u64) -> Instant {
        start + Duration::from_millis(milliseconds)
    }

    #[test]
    fn curves_start_and_end_in_the_right_place() {
        for curve in [Curve::Out, Curve::In, FAST_OUT_SLOW_IN, EASE_IN_OUT] {
            assert_eq!((curve.at(0.0), curve.at(1.0)), (0.0, 1.0));
            let steps: Vec<_> = (0..=50).map(|n| curve.at(n as f32 / 50.0)).collect();
            assert!(steps.is_sorted(), "{curve:?}");
        }
        assert!((EASE_IN_OUT.at(0.5) - 0.5).abs() < 0.001);
        assert!(FAST_OUT_SLOW_IN.at(0.5) > 0.7);
    }

    #[test]
    fn turns_around_without_a_jump() {
        let start = Instant::now();
        let mut slide = Slide::resting(0.0, start);
        assert!(!slide.is_moving(start));
        slide.go(100.0, start, LONG, Curve::Out);
        let now = after(start, 100);
        let half = slide.at(now);
        assert!((half - 75.0).abs() < 0.1);
        slide.go(0.0, now, LONG, Curve::Out);
        assert_eq!(slide.at(now), half);
        assert_eq!(slide.at(after(start, 300)), 0.0);
        assert!(!slide.is_moving(after(start, 300)));
    }

    #[test]
    fn steps_of_the_wheel_become_one_movement() {
        let start = Instant::now();
        let mut slide = Slide::resting(0.0, start);
        slide.scroll(100.0, start, wheel_length(100.0));
        let speed =
            |slide: &Slide, at: u64| slide.at(after(start, at + 1)) - slide.at(after(start, at));
        let before = speed(&slide, 99);
        let now = after(start, 100);
        slide.scroll(200.0, now, wheel_length(200.0 - slide.at(now)));
        assert!((speed(&slide, 100) - before).abs() < before * 0.2);
        assert_eq!(slide.at(after(start, 400)), 200.0);
    }

    #[test]
    fn the_wheel_is_quicker_over_long_ways() {
        assert_eq!(wheel_length(100.0), LONG);
        assert_eq!(wheel_length(-120.0), LONG);
        assert_eq!(wheel_length(5000.0), LONG / 2);
    }

    #[test]
    fn cards_of_narrow_tabs_come_sooner() {
        let delay = |width| card_delay(width, 36.0, 242.0).as_millis();
        assert_eq!((delay(36.0), delay(20.0), delay(242.0)), (300, 300, 800));
        assert!((301..800).contains(&delay(80.0)));
    }

    #[test]
    fn the_loading_arc_never_jumps() {
        let mut last = loading_arc(0.0);
        for step in 1..5000 {
            let next = loading_arc(step as f32 / 1000.0);
            assert!((5.0..=270.0).contains(&next.1));
            let turned = (next.0 - last.0 + 180.0).rem_euclid(360.0) - 180.0;
            assert!(turned.abs() < 3.0, "{step}: {last:?} {next:?}");
            assert!((next.1 - last.1).abs() < 3.0, "{step}: {last:?} {next:?}");
            last = next;
        }
    }
}
