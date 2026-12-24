//! The card under a tab that shows its whole title, its site and how much RAM it uses, or
//! gave back when it went to sleep. It comes when the mouse stays on the tab.

use super::input::{Drag, Over};
use super::motion::Motion;
use super::start::megabytes;
use super::view::{Panel, rect};
use super::{App, Overlay};
use crate::strings::strings;
use crate::tabs::Tab;
use fang_paint::Canvas;
use fang_ui::motion::{
    CARD_AGAIN, CARD_IN, CARD_MOVE, CARD_OUT, Curve, FAST_OUT_SLOW_IN, Slide, card_delay,
};
use fang_ui::{Hit, Look, STRIP_HEIGHT, TAB_MAX, TAB_MIN, Type, draw_panel};
use std::time::{Duration, Instant};

const WIDTH: f32 = 240.0;

struct Shown {
    tab: u64,
    x: Slide,
    light: Slide,
    title: String,
    site: String,
    memory: Option<String>,
}

#[derive(Default)]
pub struct Card {
    shown: Option<Shown>,
    /// The tab under the mouse, and when its card comes.
    due: Option<(u64, Instant)>,
    /// When a card was last seen.
    seen: Option<Instant>,
    /// This tab was pressed. Its card stays away until the mouse leaves it.
    pressed: Option<u64>,
}

/// What is known about a sleeping tab. Those from an earlier session freed nothing now.
pub fn asleep(tab: &Tab) -> String {
    match tab.saved {
        Some(saved) => strings().asleep_saved.replace("{}", &megabytes(saved)),
        None => strings().asleep.to_owned(),
    }
}

impl Motion {
    pub fn card_due(&self) -> Option<Instant> {
        self.card.due.map(|(_, at)| at)
    }

    pub fn has_card(&self) -> bool {
        self.card.shown.is_some()
    }
}

impl App {
    /// The tab under the mouse, if its card may be shown.
    fn card_tab(&self) -> Option<usize> {
        let index = match self.over {
            Over::Chrome(Hit::Tab(index) | Hit::CloseTab(index)) => index,
            _ => return None,
        };
        let free = matches!(self.drag, Drag::None) && matches!(self.overlay, Overlay::None);
        (free && index < self.tabs.list().len()).then_some(index)
    }

    /// The person does something else now.
    pub fn hide_card(&mut self) {
        let tab = self
            .card_tab()
            .and_then(|index| self.tabs.list().get(index));
        let card = &mut self.motion.card;
        card.pressed = tab.map(|tab| tab.id);
        card.due = None;
        if card.shown.take().is_some() {
            self.redraw();
        }
    }

    fn new_card(&self, index: usize, now: Instant) -> Option<Shown> {
        let tab = self.tabs.list().get(index)?;
        let left = self.with_state(|state| state.slot(index).x);
        let x = left.min(self.size.0 - WIDTH - 4.0).max(4.0);
        Some(Shown {
            tab: tab.id,
            x: Slide::resting(x, now),
            light: Slide::resting(0.0, now),
            title: self.title(tab).to_owned(),
            site: (tab.url())
                .and_then(|url| url.host_str())
                .unwrap_or_default()
                .to_owned(),
            memory: if tab.is_waiting() {
                Some(asleep(tab))
            } else {
                let used = tab.memory().map(megabytes);
                used.map(|used| strings().tab_memory.replace("{}", &used))
            },
        })
    }

    /// Shows, moves or hides the card. Returns whether it is moving.
    pub fn move_card(&mut self, now: Instant) -> bool {
        let on = self.motion.on;
        let length = |length: Duration| if on { length } else { Duration::ZERO };
        let index = self.card_tab();
        let id = index.map(|index| self.tabs.list()[index].id);
        let card = &mut self.motion.card;
        if card.pressed != id {
            card.pressed = None;
        }
        let index = index.filter(|_| card.pressed.is_none());
        let id = id.filter(|_| card.pressed.is_none());
        let shown = card.shown.as_ref().map(|shown| shown.tab);
        if card.due.map(|(tab, _)| tab) != id || shown == id {
            card.due = None;
        }
        if let (Some(index), Some(id)) = (index, id)
            && shown != Some(id)
        {
            let again = card
                .seen
                .is_some_and(|seen| now.saturating_duration_since(seen) <= CARD_AGAIN);
            let at = match card.due {
                _ if again || shown.is_some() => now,
                Some((_, at)) => at,
                None => {
                    let width = self.with_state(|state| state.slot(index).width);
                    now + card_delay(width, TAB_MIN, TAB_MAX)
                }
            };
            if at > now {
                self.motion.card.due = Some((id, at));
            } else {
                let new = self.new_card(index, now);
                let card = &mut self.motion.card;
                let old = std::mem::replace(&mut card.shown, new);
                card.due = None;
                if let (Some(old), Some(new)) = (old, &mut card.shown) {
                    let to = new.x.target();
                    (new.x, new.light) = (old.x, old.light);
                    new.x.go(to, now, length(CARD_MOVE), FAST_OUT_SLOW_IN);
                }
            }
        }
        let card = &mut self.motion.card;
        let Some(shown) = &mut card.shown else {
            return false;
        };
        card.seen = Some(now);
        if id == Some(shown.tab) {
            shown.light.go(1.0, now, length(CARD_IN), FAST_OUT_SLOW_IN);
        } else {
            shown.light.go(0.0, now, length(CARD_OUT), Curve::Out);
            if !shown.light.is_moving(now) {
                card.shown = None;
                // One more picture without it.
                return true;
            }
        }
        shown.light.is_moving(now) || shown.x.is_moving(now)
    }

    pub fn draw_card(&self, canvas: &mut Canvas, scale: f32) {
        let Some(card) = &self.motion.card.shown else {
            return;
        };
        let now = self.motion.now();
        let x = (card.x.at(now) * scale).round() / scale;
        let mut panel = Panel::default();
        let lines = usize::from(!card.site.is_empty()) + usize::from(card.memory.is_some());
        let height = 40.0 + 20.0 * lines as f32;
        panel.add(rect(x, STRIP_HEIGHT, WIDTH, height), Look::Box, None);
        let line = |y: f32| rect(x + 12.0, STRIP_HEIGHT + y, WIDTH - 24.0, 20.0);
        panel.text(line(10.0), card.title.as_str(), Type::Normal);
        let mut y = 32.0;
        for text in [Some(&card.site), card.memory.as_ref()]
            .into_iter()
            .flatten()
        {
            if !text.is_empty() {
                panel.dim(line(y), text.as_str());
                y += 20.0;
            }
        }
        if card.light.is_moving(now) {
            let part = card.light.at(now);
            self.draw_softly(&panel.elements, &[], part, canvas, scale);
        } else {
            draw_panel(&panel.elements, &[], &self.fonts, canvas, scale);
        }
    }
}
