//! Movement: tabs that make room, light that follows the mouse, scrolling, and pages and menus
//! that appear softly. The rules are in docs/HAREKET.md.
//!
//! Nothing here decides anything. It compares what is there with what was drawn last, and
//! goes from one to the other. Without a window, or if Windows is set to show no animations,
//! everything is in its place at once.

use super::card::Card;
use super::input::{Drag, Over};
use super::view::{GROUND, pixel};
use super::{Action, App, Inner, Overlay};
use crate::tabs::Tab;
use fang_image::Image;
use fang_ui::motion::{BUTTON_GLOW, Curve, FADE, FADE_AWAY, SWITCH, Slide, TAB, TAB_GLOW};
use fang_ui::{Closing, Element, Hit, Look, STRIP_HEIGHT, TabView};
use std::mem::{Discriminant, discriminant};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How much of the window has to be drawn again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    /// Tabs and toolbar.
    Top,
    /// The new pixels of the page.
    Pixels,
    /// What lies below them.
    Page,
    All,
}

impl Part {
    /// Both parts.
    pub fn and(self, other: Option<Self>) -> Self {
        match other {
            Some(Self::Page | Self::Pixels) if matches!(self, Self::Page | Self::Pixels) => {
                self.max(other.unwrap_or(self))
            }
            Some(other) if other != self => Self::All,
            _ => self,
        }
    }
}

/// A tab as it was drawn last.
struct Placed {
    id: u64,
    x: Slide,
    width: Slide,
    title: Box<str>,
    icon: Option<Rc<Image>>,
    pinned: bool,
    asleep: bool,
    active: bool,
}

struct Scroll {
    place: Slide,
    tab: u64,
}

/// What the page area shows. When it changes within a tab, the new page appears softly.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    tab: u64,
    request: Option<u64>,
    inner: Option<Discriminant<Inner>>,
}

#[derive(Default)]
pub struct Motion {
    pub on: bool,
    /// The time of the last picture. A click is about what could be seen then.
    now: Option<Instant>,
    /// Width of the window that `tabs` belongs to.
    window: f32,
    tabs: Vec<Placed>,
    closing: Vec<Placed>,
    end: Option<Slide>,
    /// See [`fang_ui::Moving::widest`].
    pub widest: Option<f32>,
    glow: Vec<(Hit, Slide)>,
    scroll: Option<Scroll>,
    shown: Option<Shown>,
    /// The pixels of the page before, and how far the new one has appeared.
    old_page: Option<(Vec<u32>, Slide)>,
    overlay: Option<(Discriminant<Overlay>, Slide)>,
    /// A menu or dialog has just closed.
    closed: bool,
    /// The window with the menu or dialog that closed, and how far it has gone.
    old_window: Option<(Vec<u32>, Slide)>,
    /// Lights on our own pages: place in the page, the kind of what is there, and how bright.
    inner_glow: Vec<(usize, Discriminant<Action>, Slide)>,
    /// The switch that was pressed last.
    switch: Option<(usize, Slide)>,
    pub card: Card,
}

fn glow_length(hit: Hit) -> Duration {
    match hit {
        Hit::Tab(_) => TAB_GLOW,
        _ => BUTTON_GLOW,
    }
}

/// What lights up when the mouse is there. The cross of a tab is also a part of the tab.
fn lit(over: Option<Hit>) -> [Option<Hit>; 2] {
    let tab = match over {
        Some(Hit::CloseTab(index)) => Some(Hit::Tab(index)),
        _ => None,
    };
    [over, tab]
}

impl Motion {
    pub fn now(&self) -> Instant {
        self.now.unwrap_or_else(Instant::now)
    }

    pub fn stop_scroll(&mut self) {
        self.scroll = None;
    }

    /// Left edge and width of the tabs. Empty if they are where they belong, or if they have
    /// changed since the last picture. Whole pixels, so that text and ground move together.
    pub fn places(&self, tabs: &[Tab], now: Instant, scale: f32) -> Vec<(f32, f32)> {
        let same = self.tabs.len() == tabs.len()
            && self
                .tabs
                .iter()
                .zip(tabs)
                .all(|(old, new)| old.id == new.id);
        let moving = |tab: &Placed| tab.x.is_moving(now) || tab.width.is_moving(now);
        if !same || !self.tabs.iter().any(moving) {
            return Vec::new();
        }
        let whole = |at: f32| (at * scale).round() / scale;
        let places = self.tabs.iter().map(|tab| {
            let left = whole(tab.x.at(now));
            (left, whole(tab.x.at(now) + tab.width.at(now)) - left)
        });
        places.collect()
    }

    /// Left edge of the place after the last tab.
    pub fn end(&self, now: Instant) -> Option<f32> {
        self.end.map(|end| end.at(now))
    }

    pub fn closing(&self, now: Instant) -> impl Iterator<Item = Closing<'_>> {
        self.closing.iter().map(move |tab| Closing {
            tab: TabView {
                title: &tab.title,
                loading: false,
                asleep: tab.asleep,
                icon: tab.icon.as_deref(),
                pinned: tab.pinned,
            },
            x: tab.x.at(now),
            width: tab.width.at(now),
            active: tab.active,
        })
    }

    pub fn glow(&self, over: Option<Hit>, now: Instant) -> Vec<(Hit, f32)> {
        if !self.on {
            return lit(over)
                .into_iter()
                .flatten()
                .map(|hit| (hit, 1.0))
                .collect();
        }
        let glow = self.glow.iter();
        glow.map(|(hit, slide)| (*hit, slide.at(now))).collect()
    }

    /// How far the menu or dialog has appeared. `None` if it is there.
    pub fn overlay(&self, now: Instant) -> Option<f32> {
        let (_, slide) = self.overlay.as_ref()?;
        slide.is_moving(now).then(|| slide.at(now))
    }

    pub fn old_page(&self, now: Instant) -> Option<(&[u32], f32)> {
        let (pixels, slide) = self.old_page.as_ref()?;
        slide.is_moving(now).then(|| (&pixels[..], slide.at(now)))
    }

    pub fn old_window(&self, now: Instant) -> Option<(&[u32], f32)> {
        let (pixels, slide) = self.old_window.as_ref()?;
        slide.is_moving(now).then(|| (&pixels[..], slide.at(now)))
    }

    /// Lights on our own pages. One that belongs to something that is not there any more is
    /// left out.
    pub fn inner_glow(&self, over: Over, elements: &[Element<Action>]) -> Vec<(usize, f32)> {
        if !self.on {
            return match over {
                Over::Inner(index) => vec![(index, 1.0)],
                _ => Vec::new(),
            };
        }
        let now = self.now();
        let there = |(index, action, _): &&(usize, Discriminant<Action>, Slide)| {
            let element = elements.get(*index);
            element
                .and_then(|element| element.action.as_ref())
                .map(discriminant)
                == Some(*action)
        };
        let glow = self.inner_glow.iter().filter(there);
        glow.map(|(index, _, slide)| (*index, slide.at(now)))
            .collect()
    }

    pub fn place_switch(&self, elements: &mut [Element<Action>]) {
        if let Some((index, slide)) = &self.switch
            && let Some(Element {
                look: Look::Switch(on),
                ..
            }) = elements.get_mut(*index)
        {
            *on = slide.at(self.now());
        }
    }

    fn move_inner_glow(
        &mut self,
        over: Option<(usize, Discriminant<Action>)>,
        now: Instant,
    ) -> bool {
        if let Some((index, action)) = over
            && !self
                .inner_glow
                .iter()
                .any(|glow| (glow.0, glow.1) == (index, action))
        {
            let slide = Slide::resting(0.0, now);
            self.inner_glow.push((index, action, slide));
        }
        for (index, action, slide) in &mut self.inner_glow {
            let to = f32::from(u8::from(over == Some((*index, *action))));
            slide.go(to, now, BUTTON_GLOW, Curve::Even);
        }
        self.inner_glow
            .retain(|(_, _, slide)| slide.target() > 0.0 || slide.is_moving(now));
        let moving = |slide: &Slide| slide.is_moving(now);
        self.inner_glow.iter().any(|(_, _, slide)| moving(slide))
    }

    fn move_glow(&mut self, over: Option<Hit>, now: Instant) -> bool {
        let lit = lit(over);
        for hit in lit.into_iter().flatten() {
            if !self.glow.iter().any(|(other, _)| *other == hit) {
                self.glow.push((hit, Slide::resting(0.0, now)));
            }
        }
        for (hit, slide) in &mut self.glow {
            let (to, curve) = if lit.contains(&Some(*hit)) {
                (1.0, Curve::Out)
            } else {
                (0.0, Curve::In)
            };
            slide.go(to, now, glow_length(*hit), curve);
        }
        self.glow
            .retain(|(_, slide)| slide.target() > 0.0 || slide.is_moving(now));
        self.glow.iter().any(|(_, slide)| slide.is_moving(now))
    }
}

/// Whether Windows is set to show animations.
pub fn wants_animations() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut on: windows_sys::core::BOOL = 1;
    // SAFETY: this question is answered with one BOOL.
    unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0);
    }
    on != 0
}

/// The length of a picture if Windows does not tell, and the longest wait for the next one.
const FRAME: Duration = Duration::from_millis(16);
const MAX_FRAME: Duration = Duration::from_millis(50);

/// Waits until the screen shows the next picture, so that movement is even on every screen.
/// `DwmFlush` would do the same, but on a busy computer it sometimes takes very long, and
/// the window is frozen until then.
pub fn wait_for_screen() {
    std::thread::sleep(next_picture().unwrap_or(FRAME));
}

fn next_picture() -> Option<Duration> {
    use windows_sys::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    // SAFETY: the structure and the numbers are plain data, for which zero is valid, and the
    // calls only write to them. Without a window, the first one is about the whole screen.
    let (known, info, now, second) = unsafe {
        let mut info: DWM_TIMING_INFO = std::mem::zeroed();
        info.cbSize = size_of::<DWM_TIMING_INFO>() as u32;
        let known = DwmGetCompositionTimingInfo(std::ptr::null_mut(), &raw mut info) >= 0;
        let (mut now, mut second) = (0, 0);
        QueryPerformanceCounter(&raw mut now);
        QueryPerformanceFrequency(&raw mut second);
        (known, info, now, second)
    };
    let (period, last) = (info.qpcRefreshPeriod, info.qpcVBlank);
    if !known {
        return None;
    }
    until_next(now.try_into().ok()?, last, period, second.try_into().ok()?)
}

/// The time from `now` to the next picture, if there was one at `last` and there is one every
/// `period`. `last` can also be in the future. A second has `second` ticks.
fn until_next(now: u64, last: u64, period: u64, second: u64) -> Option<Duration> {
    if period == 0 || second == 0 {
        return None;
    }
    let left = if last > now {
        // Zero would mean two pictures at once.
        (last - now - 1) % period + 1
    } else {
        period - (now - last) % period
    };
    let left = Duration::try_from_secs_f64(left as f64 / second as f64).ok()?;
    Some(left.min(MAX_FRAME))
}

impl App {
    /// Follows the setting of Windows. Things move only after this was called.
    pub fn read_animations(&mut self) {
        self.motion.on = wants_animations();
    }

    /// What has to be drawn now, if anything asked for it.
    pub fn take_due(&self) -> Option<Part> {
        self.due.take()
    }

    /// Asks for the next picture of a movement.
    pub fn ask_again(&self, part: Part) {
        match part {
            Part::Top => self.redraw_top(),
            Part::Pixels => self.redraw_pixels(),
            Part::Page => self.redraw_page(),
            Part::All => self.redraw(),
        }
    }

    fn shown(&self) -> Shown {
        let tab = self.tabs.current();
        Shown {
            tab: tab.id,
            request: tab.shown.filter(|_| self.inner.is_none()),
            inner: self.inner.as_ref().map(discriminant),
        }
    }

    /// Whether the window still has the same page as in the last picture, with nothing over it
    /// and nothing that goes away softly.
    pub fn shows_same_page(&self) -> bool {
        let motion = &self.motion;
        let same = motion.shown.is_some_and(|shown| shown == self.shown());
        same && !self.full_screen
            && !motion.closed
            && motion.old_window.is_none()
            && !self.is_covered()
    }

    /// Whether a new page has to appear softly. Then [`Self::keep_page`] needs the pixels of
    /// the old one.
    pub fn wants_old_page(&mut self) -> bool {
        let shown = self.shown();
        let old = self.motion.shown.replace(shown);
        // Changing to another open tab is instant, but the page of a new tab appears.
        let new_tab = matches!(self.inner, Some(Inner::Start(_)));
        self.motion.on && old.is_some_and(|old| old != shown && (old.tab == shown.tab || new_tab))
    }

    pub fn keep_page(&mut self, mut pixels: Vec<u32>, now: Instant) {
        if matches!(self.inner, Some(Inner::Start(_))) {
            // Two pages full of text over each other look wrong. This one comes out of the dark.
            pixels.fill(pixel(GROUND));
        }
        let mut slide = Slide::resting(0.0, now);
        slide.go(1.0, now, FADE, Curve::Out);
        self.motion.old_page = Some((pixels, slide));
    }

    /// Whether a menu or dialog has just closed and has to go softly. Then
    /// [`Self::keep_window`] needs the pixels with it.
    pub fn wants_old_window(&mut self) -> bool {
        std::mem::take(&mut self.motion.closed)
    }

    pub fn keep_window(&mut self, pixels: Vec<u32>, now: Instant) {
        let mut slide = Slide::resting(0.0, now);
        slide.go(1.0, now, FADE_AWAY, Curve::Out);
        self.motion.old_window = Some((pixels, slide));
    }

    /// The switches on the page and whether they are on.
    pub fn switches(&self) -> Vec<(usize, f32)> {
        if !self.motion.on || !matches!(self.inner, Some(Inner::Settings(_))) {
            return Vec::new();
        }
        let elements = self.inner_elements();
        let elements = elements.iter().enumerate();
        let switches = elements.filter_map(|(index, element)| match element.look {
            Look::Switch(on) => Some((index, on)),
            _ => None,
        });
        switches.collect()
    }

    /// Lets the switch slide that was pressed since `before`.
    pub fn move_switches(&mut self, before: &[(usize, f32)]) {
        let after = self.switches();
        let mut both = before.iter().zip(&after);
        if before.len() == after.len()
            && let Some(((index, from), (_, to))) = both.find(|(old, new)| old.1 != new.1)
        {
            // Never before the last picture.
            let now = self.motion.now().max(Instant::now());
            let mut slide = Slide::resting(*from, now);
            slide.go(*to, now, SWITCH, Curve::Even);
            self.motion.switch = Some((*index, slide));
        }
    }

    /// Goes on with everything that moves. Call it before drawing. Returns what has to be drawn
    /// again after this picture.
    pub fn animate(&mut self, now: Instant) -> Option<Part> {
        let card = self.move_card(now);
        if !self.motion.on {
            return card.then_some(Part::All);
        }
        self.motion.now = Some(now);
        let scrolling = self.go_on_scrolling(now);
        let motion = &mut self.motion;
        let fading = |slide: &Slide| slide.is_moving(now);
        if !motion
            .old_page
            .as_ref()
            .is_some_and(|(_, slide)| fading(slide))
        {
            motion.old_page = None;
        }
        let overlay = match &self.overlay {
            Overlay::None => None,
            other => Some(discriminant(other)),
        };
        if motion.overlay.as_ref().map(|(kind, _)| *kind) != overlay {
            motion.closed = overlay.is_none();
            motion.overlay = overlay.map(|kind| {
                let mut slide = Slide::resting(0.0, now);
                slide.go(1.0, now, FADE, Curve::Out);
                (kind, slide)
            });
        }
        let appearing = motion
            .overlay
            .as_ref()
            .is_some_and(|(_, slide)| fading(slide));
        let leaving = motion.old_window.take_if(|(_, slide)| !fading(slide));
        drop(leaving);
        if motion
            .switch
            .as_ref()
            .is_some_and(|(_, slide)| !fading(slide))
        {
            motion.switch = None;
        }
        let all = card
            || appearing
            || motion.old_page.is_some()
            || motion.old_window.is_some()
            || motion.switch.is_some();
        let inner = match self.over {
            Over::Inner(index) => self.action().map(|action| (index, discriminant(&action))),
            _ => None,
        };
        let all = self.motion.move_inner_glow(inner, now) || all;

        let tabs = self.move_tabs(now);
        let over = match self.over {
            Over::Chrome(hit) => Some(hit),
            _ => None,
        };
        let glowing = self.motion.move_glow(over, now);
        if all {
            return Some(Part::All);
        }
        let top = (tabs || glowing).then_some(Part::Top);
        if scrolling {
            Some(Part::Page.and(top))
        } else {
            top
        }
    }

    /// Notices tabs that came, left or changed their place. Returns whether any is moving.
    fn move_tabs(&mut self, now: Instant) -> bool {
        // The next tab comes under the mouse only while the mouse stays at the tabs.
        let at_tabs = (0.0..STRIP_HEIGHT).contains(&self.mouse.1);
        let old_window = std::mem::replace(&mut self.motion.window, self.size.0);
        let jump = old_window != self.size.0 || self.motion.tabs.is_empty();
        if !at_tabs || jump {
            self.motion.widest = None;
        }
        let (slots, end, dragged) = self.with_state(|state| {
            let count = state.tabs.len();
            let slots: Vec<_> = (0..count).map(|index| state.slot(index)).collect();
            (slots, state.slot(count).x, state.dragged)
        });

        let mut old = std::mem::take(&mut self.motion.tabs);
        let mut tabs = Vec::with_capacity(slots.len());
        let same = old.len() == slots.len()
            && old
                .iter()
                .zip(self.tabs.list())
                .all(|(old, new)| old.id == new.id);
        for (index, (tab, slot)) in self.tabs.list().iter().zip(&slots).enumerate() {
            let title = self.title(tab);
            let active = index == self.tabs.active();
            let mut placed = match old.iter().position(|old| old.id == tab.id) {
                Some(at) => old.swap_remove(at),
                None => Placed {
                    id: tab.id,
                    x: Slide::resting(slot.x, now),
                    width: Slide::resting(if jump { slot.width } else { 0.0 }, now),
                    title: title.into(),
                    icon: None,
                    pinned: tab.pinned,
                    asleep: tab.is_waiting(),
                    active,
                },
            };
            let length = if jump { Duration::ZERO } else { TAB };
            placed.x.go(slot.x, now, length, Curve::Out);
            placed.width.go(slot.width, now, length, Curve::Out);
            if let Some((_, x)) = dragged.filter(|(dragged, _)| *dragged == index) {
                placed.x = Slide::resting(x, now);
            }
            if *placed.title != *title {
                placed.title = title.into();
            }
            placed.icon = self.tab_icon(tab).cloned();
            (placed.pinned, placed.active) = (tab.pinned, active);
            placed.asleep = tab.is_waiting();
            tabs.push(placed);
        }
        let motion = &mut self.motion;
        if !same {
            // The numbers now belong to other tabs.
            motion
                .glow
                .retain(|(hit, _)| !matches!(hit, Hit::Tab(_) | Hit::CloseTab(_)));
        }
        if jump {
            motion.closing.clear();
        } else {
            for mut tab in old {
                tab.width.go(0.0, now, TAB, Curve::Out);
                motion.closing.push(tab);
            }
        }
        motion.closing.retain(|tab| tab.width.is_moving(now));
        let place = motion.end.get_or_insert(Slide::resting(end, now));
        let length = if jump { Duration::ZERO } else { TAB };
        place.go(end, now, length, Curve::Out);
        motion.tabs = tabs;
        let moving = |tab: &Placed| tab.x.is_moving(now) || tab.width.is_moving(now);
        !motion.closing.is_empty() || motion.tabs.iter().any(moving) || place.is_moving(now)
    }

    /// Closes a tab. The others keep their width, so that the cross of the next one gets under
    /// the mouse.
    pub fn close_with_mouse(&mut self, index: usize) {
        if self.motion.on && index + 1 < self.tabs.list().len() {
            self.motion.widest = Some(self.with_state(|state| state.tab_width()));
        }
        self.close_tab(index);
    }

    // Scrolling.

    /// Scrolls by this distance, which takes a moment.
    pub fn glide(&mut self, way: f32, length: Duration) {
        let scroll = self.tabs.current().scroll;
        if !self.motion.on || matches!(self.drag, Drag::Scroll(_)) {
            return self.scroll_by(way);
        }
        let now = Instant::now();
        let end = (self.page_height() - self.viewport().height).max(0.0);
        let tab = self.tabs.current().id;
        let running = self.motion.scroll.take().filter(|scroll| scroll.tab == tab);
        let mut place = running.map_or(Slide::resting(scroll, now), |scroll| scroll.place);
        place.scroll((place.target() + way).clamp(0.0, end), now, length);
        self.motion.scroll = Some(Scroll { place, tab });
        self.redraw_page();
    }

    fn go_on_scrolling(&mut self, now: Instant) -> bool {
        let tab = self.tabs.current().id;
        let Some(scroll) = self.motion.scroll.take().filter(|s| s.tab == tab) else {
            return false;
        };
        self.set_scroll(scroll.place.at(now));
        let moving = scroll.place.is_moving(now);
        if moving {
            self.motion.scroll = Some(scroll);
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_the_next_picture() {
        let wait = |now, last, period| until_next(now, last, period, 1000);
        let ms = |ms| Some(Duration::from_millis(ms));
        assert_eq!(wait(105, 100, 16), ms(11));
        // The last one that is known can be long ago, or still to come.
        assert_eq!(wait(100 + 16 * 50 + 1, 100, 16), ms(15));
        assert_eq!(wait(100, 107, 16), ms(7));
        assert_eq!(wait(100, 100 + 16 * 3, 16), ms(16));
        assert_eq!(wait(100, 100, 16), ms(16));
        // Never long, and never nothing, whatever Windows says.
        assert_eq!(wait(0, u64::MAX, u64::MAX), Some(MAX_FRAME));
        assert_eq!(wait(5, 0, 0), None);
        assert_eq!(until_next(5, 0, 10, 0), None);
        assert!(next_picture().is_none_or(|time| time > Duration::ZERO && time <= MAX_FRAME));
    }
}
