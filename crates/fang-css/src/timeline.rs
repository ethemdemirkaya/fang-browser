//! Everything on a page that moves at this moment, and how far it is.

use crate::cascade::{Frame, Styles};
use crate::mix::{FIELDS, Field, pass_on};
use crate::motion::{Animation, Curve, Direction, Timing};
use crate::style::{Display, Moving, Style};
use fang_dom::{Document, Namespace, NodeId};
use std::collections::HashMap;
use std::sync::Arc;

/// More elements than this do not move at the same time.
const MAX_MOVING: usize = 1000;
/// Events that nobody has asked for yet.
const MAX_EVENTS: usize = 10_000;

/// A box of an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    Own,
    Before,
    After,
}

pub(crate) type Key = (NodeId, Part);

const PARTS: [Part; 3] = [Part::Own, Part::Before, Part::After];

/// All times are in seconds.
#[derive(Debug, Default)]
pub struct Timeline {
    moving: HashMap<Key, Mover>,
    /// The same elements, parents first.
    order: Vec<Key>,
    events: Vec<MotionEvent>,
    last_tag: u16,
}

#[derive(Debug)]
struct Mover {
    tag: u16,
    /// What the rules say.
    base: Style,
    /// What was seen last.
    shown: Arc<Style>,
    changes: Vec<Change>,
    runs: Vec<Run>,
    /// Places in the list of styles: from the rules alone, with what moves in the parents, and
    /// with everything.
    origin: u32,
    under: u32,
    slot: u32,
    effect: Effect,
}

/// How much work a new position is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Effect {
    moving: Moving,
    /// Boxes get another place, or texts another colour.
    layout: bool,
    /// Boxes inside follow.
    inherited: bool,
    /// A part of this drawing.
    drawing: Option<NodeId>,
}

/// A transition on its way.
#[derive(Debug)]
struct Change {
    field: Field,
    from: Arc<Style>,
    start: f64,
    timing: Timing,
    /// Where it would end if it turned around now, and how much of its time it was given.
    back: Arc<Style>,
    share: f32,
    begun: bool,
}

/// A running animation.
#[derive(Debug)]
struct Run {
    animation: Animation,
    /// Its place in the list of the style.
    at: usize,
    start: f64,
    /// The time that had passed when it was paused.
    paused: Option<f64>,
    /// How often it began, as far as scripts know.
    seen: Option<u64>,
    ended: bool,
    rests: Rests,
}

/// The parts of an animation where nothing happens.
#[derive(Debug, Default)]
struct Rests {
    /// Here is something new at every moment.
    smooth: Vec<(f32, f32)>,
    /// Everywhere else, only at these moments.
    jumps: Vec<f32>,
}

impl Rests {
    fn new(frames: &[Frame], animation: &Animation, base: &Style) -> Self {
        let mut out = Self::default();
        for field in fields(frames) {
            let own = frames.iter().filter(|frame| frame.fields.contains(&field));
            let own = own.map(|frame| (frame.at, &frame.style, frame.curve.as_ref()));
            let ways = std::iter::once((0.0, base, None)).chain(own);
            let ways: Vec<_> = ways.chain([(1.0, base, None)]).collect();
            for way in ways.windows(2) {
                let ((from, one, curve), (to, other, _)) = (way[0], way[1]);
                out.jumps.push(from);
                // A first keyframe takes the place of the style.
                if to <= from || field.is_same(one, other) {
                    continue;
                }
                match curve.unwrap_or(&animation.timing.curve) {
                    Curve::Steps(count, ..) if *count <= 100 => {
                        let step = (to - from) / *count as f32;
                        out.jumps
                            .extend((1..*count).map(|at| from + step * at as f32));
                    }
                    _ => out.smooth.push((from, to)),
                }
            }
        }
        out.jumps.push(1.0);
        out.jumps.sort_unstable_by(f32::total_cmp);
        out.jumps.dedup();
        out
    }
}

/// Something that scripts can hear about.
#[derive(Clone, Debug, PartialEq)]
pub struct MotionEvent {
    pub node: NodeId,
    pub part: Part,
    pub kind: MotionKind,
    /// The property, or the name of the keyframes.
    pub name: Box<str>,
    pub elapsed: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
    TransitionRun,
    TransitionStart,
    TransitionEnd,
    TransitionCancel,
    AnimationStart,
    AnimationIteration,
    AnimationEnd,
    AnimationCancel,
}

/// What has to be done after time went by.
#[derive(Debug, Default, PartialEq)]
pub struct Changed {
    /// Boxes that only look different. They have these numbers in [`Moving::tag`].
    pub tags: Vec<u16>,
    /// The page has to be laid out again.
    pub layout: bool,
    /// Drawings with a new look.
    pub drawings: Vec<NodeId>,
}

impl Changed {
    pub fn is_nothing(&self) -> bool {
        *self == Self::default()
    }
}

/// Where an animation is.
enum Phase {
    Before,
    /// How far it is on its way, and how often it was at the end.
    Active(f32, u64),
    After(f32),
}

impl Run {
    fn local(&self, now: f64) -> f64 {
        self.paused.unwrap_or(now - self.start)
    }

    /// The time without the delay.
    fn length(&self) -> f64 {
        match self.animation.count {
            0.0 => 0.0,
            count => f64::from(self.animation.timing.duration) * f64::from(count),
        }
    }

    fn end(&self) -> f64 {
        f64::from(self.animation.timing.delay) + self.length()
    }

    fn phase(&self, now: f64) -> Phase {
        let Animation { timing, count, .. } = &self.animation;
        let time = self.local(now) - f64::from(timing.delay);
        if time < 0.0 {
            return Phase::Before;
        }
        if time >= self.length() {
            let part = if *count > 0.0 && count.fract() == 0.0 {
                1.0
            } else {
                count.fract()
            };
            let turns = (count.ceil() - 1.0).max(0.0) as u64;
            return Phase::After(self.directed(part, turns));
        }
        let turns = time / f64::from(timing.duration);
        let part = self.directed(turns.fract() as f32, turns as u64);
        Phase::Active(part, turns as u64)
    }

    /// The time until the next jump, if nothing happens before it.
    fn next_jump(&self, now: f64) -> Option<f64> {
        let Phase::Active(part, turn) = self.phase(now) else {
            return None;
        };
        if self.directed(0.0, turn) > 0.0 {
            return None;
        }
        let mut smooth = self.rests.smooth.iter();
        if smooth.any(|(from, to)| (*from..*to).contains(&part)) {
            return None;
        }
        let next = self.rests.jumps.iter().find(|jump| **jump > part + 1e-4)?;
        Some(f64::from(next - part) * f64::from(self.animation.timing.duration))
    }

    fn directed(&self, part: f32, turn: u64) -> f32 {
        let back = match self.animation.direction {
            Direction::Normal => false,
            Direction::Reverse => true,
            Direction::Alternate => turn % 2 == 1,
            Direction::AlternateReverse => turn.is_multiple_of(2),
        };
        if back { 1.0 - part } else { part }
    }

    /// How far it is, if it can be seen.
    fn part(&self, now: f64) -> Option<f32> {
        let (before, after) = self.animation.fills;
        match self.phase(now) {
            Phase::Before => before.then(|| self.directed(0.0, 0)),
            Phase::Active(part, _) => Some(part),
            Phase::After(part) => after.then_some(part),
        }
    }

    /// Whether something still happens.
    fn is_done(&self, now: f64) -> bool {
        self.paused.is_none() && now - self.start >= self.end()
    }
}

impl Change {
    fn progress(&self, now: f64) -> f32 {
        let time = now - self.start - f64::from(self.timing.delay);
        if time < 0.0 {
            return 0.0;
        }
        let part = (time / f64::from(self.timing.duration.max(1e-6))).min(1.0);
        self.timing.curve.at(part as f32, false)
    }

    fn end(&self) -> f64 {
        self.start + f64::from(self.timing.delay) + f64::from(self.timing.duration)
    }
}

/// Sets what an animation does at a part of its way.
fn animate(frames: &[Frame], animation: &Animation, part: f32, base: &Style, out: &mut Style) {
    for field in fields(frames) {
        let own = || frames.iter().filter(|frame| frame.fields.contains(&field));
        let before = own().filter(|frame| frame.at <= part).last();
        let after = own().find(|frame| frame.at > part);
        // Without a first or last keyframe, the style of the element counts there.
        let from = before.map_or((0.0, base), |frame| (frame.at, &frame.style));
        let to = after.map_or((1.0, base), |frame| (frame.at, &frame.style));
        if to.0 <= from.0 {
            field.mix(from.1, from.1, 1.0, out);
            continue;
        }
        let curve = before.and_then(|frame| frame.curve.as_ref());
        // An animation says how each step goes, and the keyframes can say it for one of them.
        let curve = curve.unwrap_or(&animation.timing.curve);
        let part = curve.at((part - from.0) / (to.0 - from.0), false);
        field.mix(from.1, to.1, part, out);
    }
}

/// Everything that these keyframes change.
fn fields(frames: &[Frame]) -> impl Iterator<Item = Field> {
    let is_set = |field: &Field| frames.iter().any(|frame| frame.fields.contains(field));
    FIELDS.into_iter().filter(is_set)
}

impl Mover {
    fn new(base: Style, tag: u16) -> Self {
        Self {
            tag,
            shown: Arc::new(base.clone()),
            base,
            changes: Vec::new(),
            runs: Vec::new(),
            origin: 0,
            under: 0,
            slot: 0,
            effect: Effect::default(),
        }
    }

    fn style(&self, styles: &Styles, under: &Style, now: f64) -> Style {
        let mut style = under.clone();
        for change in &self.changes {
            let part = change.progress(now);
            change.field.mix(&change.from, under, part, &mut style);
        }
        for run in &self.runs {
            if let Some(part) = run.part(now) {
                let frames = styles.frames(self.origin, run.at);
                animate(frames, &run.animation, part, under, &mut style);
            }
        }
        style.moving = self.effect.moving;
        style
    }

    /// What moves at this moment.
    fn effect(&self, doc: &Document, styles: &Styles, node: NodeId, now: f64) -> Effect {
        let active = |run: &&Run| matches!(run.phase(now), Phase::Active(..));
        let runs = self.runs.iter().filter(active);
        let runs = runs.flat_map(|run| fields(styles.frames(self.origin, run.at)));
        let begun = |change: &&Change| now >= change.start + f64::from(change.timing.delay);
        let changes = self.changes.iter().filter(begun).map(|change| change.field);
        let mut effect = Effect::default();
        let is_box = self.base.display.is_box();
        for field in changes.chain(runs) {
            let moving = &mut effect.moving;
            moving.tag = self.tag;
            effect.inherited |= field.is_inherited() && !(field == Field::Opacity && is_box);
            match field {
                Field::Opacity | Field::Filter if is_box => moving.whole = true,
                Field::Transform | Field::Origin if is_box => {
                    (moving.whole, moving.turns) = (true, true);
                }
                // It does nothing in lines.
                Field::Transform | Field::Origin | Field::Filter => {}
                Field::Background
                | Field::BackgroundPosition
                | Field::BackgroundSize
                | Field::Shadow
                | Field::BorderColor(_)
                    if is_box =>
                {
                    moving.back = true;
                }
                // With its place known, it can rest while it is far away.
                _ => (effect.layout, moving.back) = (true, is_box),
            }
        }
        if effect.moving.tag > 0 {
            effect.drawing = drawing(doc, node);
        }
        if effect.drawing.is_some() {
            (effect.moving, effect.layout) = (Moving::default(), false);
        }
        effect
    }
}

/// The drawing that an element is a part of.
fn drawing(doc: &Document, node: NodeId) -> Option<NodeId> {
    let is_svg = |id: &NodeId| {
        let element = doc.element(*id);
        element.is_some_and(|element| element.namespace == Namespace::Svg)
    };
    let mut above = std::iter::successors(Some(node), |id| doc.parent(*id)).take_while(is_svg);
    let own = above.next()?;
    // The outermost element is a box like others.
    above.last().filter(|root| *root != own)
}

impl Styles {
    /// Whether anything has a transition or an animation.
    pub fn can_move(&self) -> bool {
        !self.ids.is_empty()
    }

    /// The styles of the boxes that move now.
    pub fn moving(&self) -> impl Iterator<Item = &Style> {
        let new = self.list.get(self.resting..).unwrap_or_default();
        new.iter().filter(|style| style.moving.tag > 0)
    }

    /// The place of a box in the list of styles, as the rules say it.
    fn origin(&self, (node, part): Key) -> Option<u32> {
        if part != Part::Own {
            return Some(self.generated.get(&(node, part == Part::After))?.0);
        }
        match self.canvas_from {
            Some((id, place)) if id == node => Some(place),
            _ => self.index.get(node.index()).copied(),
        }
    }

    /// Like `origin`, if this node was there.
    fn known(&self, key: Key) -> Option<&Style> {
        self.ids.get(key.0.index())?.filter(|id| *id == key.0)?;
        let style = &self.list[self.origin(key)? as usize];
        (style.display != Display::None).then_some(style)
    }

    fn frames(&self, origin: u32, animation: usize) -> &[Frame] {
        let all = self.frames.get(&origin);
        all.and_then(|all| all.get(animation))
            .map_or(&[], Vec::as_slice)
    }

    fn place(&self, (node, part): Key) -> u32 {
        match part {
            Part::Own => self.index.get(node.index()).copied(),
            _ => self
                .generated
                .get(&(node, part == Part::After))
                .map(|own| own.0),
        }
        .unwrap_or(0)
    }

    /// Gives a box a style of its own.
    fn put(&mut self, key: Key, style: Style) -> u32 {
        let old = self.place(key);
        let new = self.list.len() as u32;
        self.vars.push(self.vars[old as usize].clone());
        self.list.push(style);
        self.link(key, new);
        new
    }

    fn link(&mut self, key: Key, to: u32) {
        let (node, part) = key;
        let place = match part {
            Part::Own => self.index.get_mut(node.index()),
            _ => {
                let own = self.generated.get_mut(&(node, part == Part::After));
                own.map(|own| &mut own.0)
            }
        };
        if let Some(place) = place {
            self.moved.push((key, std::mem::replace(place, to)));
        }
    }

    /// Takes everything back that moves.
    fn rest(&mut self) {
        while let Some((key, old)) = self.moved.pop() {
            self.link(key, old);
            self.moved.pop();
        }
        self.list.truncate(self.resting);
        self.vars.truncate(self.resting);
        if let Some((_, place)) = self.canvas_from {
            self.canvas = Some(self.list[place as usize].clone());
        }
    }

    /// Everything inside of a box gets what it inherits from it.
    fn spread(&mut self, doc: &Document, from: NodeId, old: u32, new: u32) {
        let mut done: HashMap<(u32, u32), u32> = HashMap::new();
        let mut open = vec![(from, old, new)];
        while let Some((parent, old, new)) = open.pop() {
            let pseudo = [(parent, Part::Before), (parent, Part::After)];
            let pseudo = pseudo.into_iter().filter(|key| self.origin(*key).is_some());
            let children = doc.children(parent).map(|id| (id, Part::Own));
            for key in pseudo.chain(children).collect::<Vec<_>>() {
                let place = self.place(key);
                let next = *done.entry((place, new)).or_insert_with(|| {
                    let own = &self.list[place as usize];
                    let mut child = own.clone();
                    pass_on(
                        &self.list[old as usize],
                        &self.list[new as usize],
                        &mut child,
                    );
                    if child == *own {
                        return place;
                    }
                    self.list.push(child);
                    self.vars.push(self.vars[place as usize].clone());
                    self.list.len() as u32 - 1
                });
                if next != place {
                    self.link(key, next);
                    if key.1 == Part::Own {
                        open.push((key.0, place, next));
                    }
                }
            }
        }
    }
}

impl Timeline {
    /// Whether nothing moves or is going to.
    pub fn is_empty(&self) -> bool {
        self.moving.is_empty()
    }

    /// What has happened since the last call.
    pub fn events(&mut self) -> Vec<MotionEvent> {
        std::mem::take(&mut self.events)
    }

    /// Goes on with new styles. What changed since the old ones gets there little by little, if
    /// the page wants that.
    pub fn update(&mut self, doc: &Document, old: Option<Styles>, new: &mut Styles, now: f64) {
        if new.ids.is_empty() && self.moving.is_empty() {
            return;
        }
        let old = old.map(|mut old| {
            old.rest();
            old
        });
        let mut before = std::mem::take(&mut self.moving);
        self.order.clear();
        for node in doc.ids() {
            for part in PARTS {
                let key = (node, part);
                if part == Part::Own && doc.element(node).is_none() {
                    break;
                }
                let Some(origin) = new.origin(key) else {
                    continue;
                };
                let base = &new.list[origin as usize];
                let mover = before.remove(&key);
                if base.motion().is_none() && mover.is_none() || base.display == Display::None {
                    // One that is still in the list has to say that it is over.
                    before.extend(mover.map(|mover| (key, mover)));
                    continue;
                }
                let last = old.as_ref().and_then(|old| old.known(key));
                if let Some(mover) = self.renew(key, new, origin, last, mover, now)
                    && self.moving.len() < MAX_MOVING
                {
                    self.moving.insert(key, mover);
                    self.order.push(key);
                }
            }
        }
        for (key, mover) in before {
            for change in &mover.changes {
                self.say_change(key, change, MotionKind::TransitionCancel, now);
            }
            for run in &mover.runs {
                self.say_cancelled(key, run, now);
            }
        }
        self.place(doc, new, now);
    }

    /// Follows the new style of one box. Nothing is left if it does not move.
    fn renew(
        &mut self,
        key: Key,
        styles: &Styles,
        origin: u32,
        last: Option<&Style>,
        mover: Option<Mover>,
        now: f64,
    ) -> Option<Mover> {
        let base = &styles.list[origin as usize];
        let motion = base.motion();
        let animations = motion.map_or(&[][..], |motion| &motion.animations);
        let mover_base = mover.as_ref().map(|mover| &mover.base);
        let same = mover_base.or(last).is_none_or(|last| last == base);
        if mover.is_none() && same && animations.is_empty() {
            return None;
        }
        let mut mover = mover.unwrap_or_else(|| {
            let tag = self.new_tag();
            Mover::new(last.unwrap_or(base).clone(), tag)
        });
        let changes = std::mem::take(&mut mover.changes);
        if same {
            mover.changes = changes;
        } else {
            mover.changes = self.renew_changes(key, &mover, changes, base, now);
        }
        let mut runs = std::mem::take(&mut mover.runs);
        for (at, animation) in animations.iter().enumerate() {
            if styles.frames(origin, at).is_empty() {
                continue;
            }
            let is_same = |run: &Run| run.animation.name == animation.name;
            let run = match runs.iter().position(is_same) {
                Some(old) => {
                    let mut run = runs.remove(old);
                    match (run.paused, animation.paused) {
                        (None, true) => run.paused = Some(now - run.start),
                        (Some(passed), false) => {
                            (run.start, run.paused) = (now - passed, None);
                        }
                        _ => {}
                    }
                    run.animation.clone_from(animation);
                    let rests = Rests::new(styles.frames(origin, at), animation, base);
                    Run { at, rests, ..run }
                }
                None => Run {
                    animation: animation.clone(),
                    at,
                    start: now,
                    paused: animation.paused.then_some(0.0),
                    seen: None,
                    ended: false,
                    rests: Rests::new(styles.frames(origin, at), animation, base),
                },
            };
            mover.runs.push(run);
        }
        for run in &runs {
            self.say_cancelled(key, run, now);
        }
        (mover.base, mover.origin) = (base.clone(), origin);
        (!mover.changes.is_empty() || !mover.runs.is_empty()).then_some(mover)
    }

    fn renew_changes(
        &mut self,
        key: Key,
        mover: &Mover,
        mut running: Vec<Change>,
        base: &Style,
        now: f64,
    ) -> Vec<Change> {
        let mut out = Vec::new();
        let transitions = base.motion().map_or(&[][..], |motion| &motion.transitions);
        let old_base = Arc::new(mover.base.clone());
        for field in FIELDS {
            let old = running.iter().position(|change| change.field == field);
            let old = old.map(|at| running.remove(at));
            if old.is_none() && field.is_same(&mover.base, base) {
                continue;
            }
            // The last one with this property counts.
            let wanted = transitions.iter().rfind(|one| field.is_in(&one.property));
            let timing = wanted.map(|one| &one.timing);
            let timing = timing.filter(|timing| timing.duration.max(0.0) + timing.delay > 0.0);
            if old.is_some() && timing.is_some() && field.is_same(&mover.base, base) {
                out.extend(old);
                continue;
            }
            if let Some(old) = &old {
                self.say_change(key, old, MotionKind::TransitionCancel, now);
            }
            let Some(mut timing) = timing.cloned() else {
                continue;
            };
            if field.is_same(&mover.shown, base) || !field.can_mix(&mover.shown, base) {
                continue;
            }
            let (mut back, mut share) = (mover.shown.clone(), 1.0);
            if let Some(old) = old.filter(|old| field.is_same(&old.back, base)) {
                // It turns around on its way, and takes only as long as it took to get here.
                share = (old.progress(now) * old.share + 1.0 - old.share)
                    .abs()
                    .min(1.0);
                timing.duration *= share;
                timing.delay *= if timing.delay < 0.0 { share } else { 1.0 };
                back = old_base.clone();
            }
            let change = Change {
                field,
                from: mover.shown.clone(),
                start: now,
                timing,
                back,
                share,
                begun: false,
            };
            self.say_change(key, &change, MotionKind::TransitionRun, now);
            out.push(change);
        }
        out
    }

    fn new_tag(&mut self) -> u16 {
        loop {
            self.last_tag = self.last_tag.wrapping_add(1).max(1);
            if !self.moving.values().any(|mover| mover.tag == self.last_tag) {
                return self.last_tag;
            }
        }
    }

    /// Puts the styles of this moment into the list.
    fn place(&mut self, doc: &Document, styles: &mut Styles, now: f64) {
        styles.rest();
        for key in &self.order {
            let Some(mover) = self.moving.get_mut(key) else {
                continue;
            };
            mover.effect = mover.effect(doc, styles, key.0, now);
            let is_canvas = styles.canvas_from.is_some_and(|from| from.0 == key.0);
            let is_canvas = is_canvas && key.1 == Part::Own;
            mover.under = match is_canvas {
                true => mover.origin,
                false => styles.place(*key),
            };
            let style = mover.style(styles, &styles.list[mover.under as usize], now);
            mover.shown = Arc::new(style.clone());
            if is_canvas {
                mover.effect.layout |= mover.effect.moving.back;
                mover.slot = styles.put(*key, style.without_background());
                styles.canvas = Some(style);
            } else {
                mover.slot = styles.put(*key, style);
            }
            if mover.effect.inherited && key.1 == Part::Own {
                styles.spread(doc, key.0, mover.under, mover.slot);
            }
        }
    }

    /// Follows the time.
    pub fn advance(&mut self, doc: &Document, styles: &mut Styles, now: f64) -> Changed {
        let mut changed = Changed::default();
        let mut again = false;
        for at in 0..self.order.len() {
            let key = self.order[at];
            let Some(mut mover) = self.moving.remove(&key) else {
                continue;
            };
            self.tell(key, &mut mover, now);
            mover.changes.retain(|change| now < change.end());
            let effect = mover.effect(doc, styles, key.0, now);
            // The background of the page is one of its own.
            let is_canvas = styles.canvas_from.is_some_and(|from| from.0 == key.0);
            let was = mover.effect;
            let layout = is_canvas && effect.moving.back || effect.layout;
            let is_same = Effect {
                layout: was.layout,
                ..effect
            } == was;
            let still = effect == Effect::default() && is_same;
            let under = &styles.list[mover.under as usize];
            let style = (!still).then(|| mover.style(styles, under, now));
            if let Some(style) = style.filter(|style| !is_same || *style != *mover.shown) {
                let drawing = effect.drawing.or(was.drawing);
                changed.drawings.extend(drawing);
                let simple = is_same && !layout && (!effect.inherited || drawing.is_some());
                changed.layout |= !simple && drawing.is_none();
                again |= !is_same || layout || effect.inherited;
                if simple && drawing.is_none() {
                    changed.tags.push(effect.moving.tag);
                }
                mover.shown = Arc::new(style.clone());
                styles.list[mover.slot as usize] = style;
            }
            if !mover.changes.is_empty() || !mover.runs.is_empty() {
                self.moving.insert(key, mover);
            } else {
                again = true;
            }
        }
        if again {
            let moving = &self.moving;
            self.order.retain(|key| moving.contains_key(key));
            self.place(doc, styles, now);
        }
        changed.drawings.dedup();
        changed
    }

    /// When something has to be done next, in seconds, or 0 for as soon as possible. Things that
    /// nobody sees only have to reach their end in time. `visible` gets an element, or the
    /// drawing around it.
    pub fn next(&self, now: f64, visible: &dyn Fn(NodeId, Moving) -> bool) -> Option<f64> {
        let mut next: Option<f64> = None;
        let mut add = |time: f64| next = Some(next.map_or(time, |next| next.min(time)).max(0.0));
        for (key, mover) in &self.moving {
            let effect = &mover.effect;
            let place = effect.drawing.unwrap_or(key.0);
            let mut seen = None;
            let mut is_seen = || *seen.get_or_insert_with(|| visible(place, effect.moving));
            for change in &mover.changes {
                let start = change.start + f64::from(change.timing.delay) - now;
                if start > 0.0 {
                    add(start);
                } else if is_seen() {
                    let length = f64::from(change.timing.duration);
                    let jump = change.timing.curve.next_step((-start / length) as f32);
                    let jump = jump.map(|part| f64::from(part.min(1.0)) * length + start);
                    add(jump.unwrap_or(0.0));
                } else {
                    add(change.end() - now);
                }
            }
            for run in mover
                .runs
                .iter()
                .filter(|run| run.paused.is_none() && !run.ended)
            {
                let start = run.start + f64::from(run.animation.timing.delay) - now;
                let end = run.start + run.end() - now;
                if start > 0.0 {
                    add(start);
                } else if is_seen() {
                    add(run.next_jump(now).unwrap_or(0.0).min(end));
                } else if end.is_finite() {
                    add(end);
                }
            }
        }
        next
    }

    /// The drawings with parts that move.
    pub fn drawings(&self) -> impl Iterator<Item = NodeId> {
        self.moving.values().filter_map(|own| own.effect.drawing)
    }

    /// The styles that a moving box has on its way, to know where it can be.
    pub fn poses<'a>(&'a self, styles: &'a Styles) -> impl Iterator<Item = (u16, &'a Style)> {
        self.moving
            .values()
            .filter(|own| own.effect.moving.turns)
            .flat_map(|mover| {
                let runs = mover.runs.iter();
                let frames = runs.flat_map(|run| styles.frames(mover.origin, run.at));
                let changes = mover.changes.iter().map(|change| &*change.from);
                let poses = frames.map(|frame| &frame.style).chain(changes);
                poses.chain([&mover.base]).map(|style| (mover.tag, style))
            })
    }

    fn say(&mut self, (node, part): Key, kind: MotionKind, name: &str, elapsed: f64) {
        if self.events.len() < MAX_EVENTS {
            self.events.push(MotionEvent {
                node,
                part,
                kind,
                name: name.into(),
                elapsed: elapsed as f32,
            });
        }
    }

    fn say_change(&mut self, key: Key, change: &Change, kind: MotionKind, now: f64) {
        let elapsed = match kind {
            MotionKind::TransitionEnd => f64::from(change.timing.duration),
            MotionKind::TransitionCancel => {
                (now - change.start - f64::from(change.timing.delay)).max(0.0)
            }
            _ => f64::from(-change.timing.delay).max(0.0),
        };
        self.say(key, kind, change.field.name(), elapsed);
    }

    fn say_cancelled(&mut self, key: Key, run: &Run, now: f64) {
        if !run.ended {
            let passed = run.local(now) - f64::from(run.animation.timing.delay);
            let name = &run.animation.name;
            self.say(key, MotionKind::AnimationCancel, name, passed.max(0.0));
        }
    }

    /// Tells scripts what has begun or ended.
    fn tell(&mut self, key: Key, mover: &mut Mover, now: f64) {
        for change in &mut mover.changes {
            if !change.begun && now >= change.start + f64::from(change.timing.delay) {
                change.begun = true;
                self.say_change(key, change, MotionKind::TransitionStart, now);
            }
            if now >= change.end() {
                self.say_change(key, change, MotionKind::TransitionEnd, now);
            }
        }
        for run in &mut mover.runs {
            let name = run.animation.name.clone();
            let duration = f64::from(run.animation.timing.duration);
            let turn = match run.phase(now) {
                Phase::Before => continue,
                Phase::Active(_, turn) => turn,
                Phase::After(_) => (run.animation.count.ceil() - 1.0).max(0.0) as u64,
            };
            match run.seen {
                None => {
                    let skipped = f64::from(-run.animation.timing.delay).max(0.0);
                    self.say(key, MotionKind::AnimationStart, &name, skipped);
                }
                Some(seen) if seen < turn => {
                    let passed = duration * turn as f64;
                    self.say(key, MotionKind::AnimationIteration, &name, passed);
                }
                _ => {}
            }
            run.seen = Some(turn);
            if !run.ended && run.is_done(now) {
                run.ended = true;
                self.say(key, MotionKind::AnimationEnd, &name, run.length());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, Size, Step, Stylesheet, Viewport, compute};

    const VIEW: Viewport = Viewport {
        width: 100.0,
        height: 100.0,
    };

    struct Page {
        doc: Document,
        styles: Styles,
        line: Timeline,
    }

    impl Page {
        fn new(html: &str, css: &str) -> Self {
            let doc = fang_html::parse(html);
            let mut styles = compute(&doc, &[Stylesheet::parse(css, VIEW)], VIEW);
            let mut line = Timeline::default();
            line.update(&doc, None, &mut styles, 0.0);
            Self { doc, styles, line }
        }

        fn change(&mut self, css: &str, now: f64) {
            let mut new = compute(&self.doc, &[Stylesheet::parse(css, VIEW)], VIEW);
            let old = std::mem::replace(&mut self.styles, Styles::default());
            self.line.update(&self.doc, Some(old), &mut new, now);
            self.styles = new;
        }

        fn at(&mut self, now: f64) -> (Changed, Style) {
            let changed = self.line.advance(&self.doc, &mut self.styles, now);
            (changed, self.style("p"))
        }

        fn style(&self, tag: &str) -> Style {
            self.styles.get(self.doc.find(tag).unwrap()).clone()
        }

        fn next(&self, now: f64) -> Option<f64> {
            self.line.next(now, &|_, _| true)
        }

        fn events(&mut self) -> Vec<(MotionKind, Box<str>, f32)> {
            let events = self.line.events().into_iter();
            events
                .map(|event| (event.kind, event.name, event.elapsed))
                .collect()
        }
    }

    #[test]
    fn changes_little_by_little() {
        use MotionKind::*;
        let css = "p{transition:opacity 1s linear, width 2s linear 1s; width:0}";
        let mut page = Page::new("<p>x<b>y", css);
        assert!(page.line.is_empty() && page.next(0.0).is_none());
        page.change(&format!("{css} p{{opacity:0;width:10px;color:red}}"), 10.0);
        assert_eq!(page.style("p").decor().opacity, 1.0);
        // It has no transition.
        assert_eq!(page.style("p").color, Color::rgb(0xff0000));
        let (changed, style) = page.at(10.5);
        assert!(!changed.layout && changed.tags == [style.moving.tag]);
        assert_eq!((style.decor().opacity, style.width), (0.5, Size::ZERO));
        assert!(style.moving.whole && page.style("b").moving == Moving::default());
        assert_eq!(page.next(10.5), Some(0.0));
        let (changed, style) = page.at(11.0);
        assert!(changed.layout && !style.moving.whole);
        assert_eq!(style.decor().opacity, 0.0);
        let (changed, style) = page.at(12.0);
        assert!(changed.layout && style.width == Size::Px(5.0));
        assert_eq!(page.at(13.5).1.width, Size::Px(10.0));
        assert!(page.line.is_empty() && page.next(13.5).is_none());
        assert!(page.at(14.0).0.is_nothing());
        let names = page.events();
        let kinds = |of: &str| -> Vec<_> {
            names
                .iter()
                .filter(|own| &*own.1 == of)
                .map(|own| own.0)
                .collect()
        };
        let all = [TransitionRun, TransitionStart, TransitionEnd];
        assert_eq!(
            (kinds("opacity"), kinds("width")),
            (all.to_vec(), all.to_vec())
        );
    }

    #[test]
    fn turns_around() {
        let css = "p{transition:all 1s linear}";
        let mut page = Page::new("<p>x", css);
        page.change(&format!("{css} p{{height:10px}}"), 1.0);
        // From "auto" there is nothing in between.
        assert!(page.line.is_empty());
        page.change(&format!("{css} p{{height:10px;opacity:0}}"), 2.0);
        page.at(2.25);
        page.change(&format!("{css} p{{height:10px}}"), 2.25);
        assert_eq!(page.style("p").decor().opacity, 0.75);
        assert_eq!(page.at(2.375).1.decor().opacity, 0.875);
        page.at(2.51);
        assert!(page.line.is_empty());
        // Elements that were not shown have nothing to come from.
        page.change(&format!("{css} p{{display:none;opacity:0}}"), 3.0);
        page.change(css, 4.0);
        assert!(page.line.is_empty());
    }

    #[test]
    fn follows_keyframes() {
        use MotionKind::*;
        let css = "@keyframes Go{50%{transform:translateX(10px);animation-timing-function:step-end}\
                   to{transform:none}} \
                   p{animation:Go 2s linear 1s 2 alternate}";
        let mut page = Page::new("<p>x", css);
        assert_eq!(page.next(0.0), Some(1.0));
        let (changed, style) = page.at(1.5);
        assert!(changed.layout && style.moving.turns);
        assert_eq!(
            style.decor().transform,
            [Step::Move(Size::Px(5.0), Size::ZERO)]
        );
        let (changed, style) = page.at(2.5);
        assert!(!changed.layout && changed.tags.len() == 1);
        assert_eq!(
            style.decor().transform,
            [Step::Move(Size::Px(10.0), Size::ZERO)]
        );
        // Nothing happens until the last keyframe.
        assert_eq!(page.next(2.5), Some(0.5));
        // On the way back.
        let found = page.at(4.5).1.decor().transform.clone();
        assert_eq!(found, [Step::Move(Size::Px(5.0), Size::ZERO)]);
        let (changed, style) = page.at(5.0);
        assert!(changed.layout && style.decor().transform.is_empty());
        assert_eq!((page.next(5.0), style.moving), (None, Moving::default()));
        let kinds: Vec<_> = page
            .events()
            .into_iter()
            .map(|event| (event.0, event.2))
            .collect();
        let told = [
            (AnimationStart, 0.0),
            (AnimationIteration, 2.0),
            (AnimationEnd, 4.0),
        ];
        assert_eq!(kinds, told);
        // The same animation does not start again.
        page.change(&format!("{css} p{{color:red}}"), 6.0);
        assert_eq!(page.next(6.0), None);
        page.change("p{}", 7.0);
        assert!(page.line.is_empty() && page.events().is_empty());
    }

    #[test]
    fn keeps_the_end_and_pauses() {
        let css = "@keyframes a{to{opacity:0}} p{animation:a 1s linear forwards}";
        let mut page = Page::new("<p>x", css);
        page.at(0.5);
        page.change(&format!("{css} p{{animation-play-state:paused}}"), 0.5);
        assert_eq!(
            (page.next(0.5), page.at(9.0).1.decor().opacity),
            (None, 0.5)
        );
        page.change(css, 10.0);
        assert_eq!(page.at(10.25).1.decor().opacity, 0.25);
        page.at(11.0);
        assert_eq!(
            (page.next(11.0), page.style("p").decor().opacity),
            (None, 0.0)
        );
        page.change(&format!("{css} p{{color:red}}"), 12.0);
        assert_eq!(page.style("p").decor().opacity, 0.0);
        page.change(&format!("{css} p{{opacity:1 !important}}"), 12.0);
        assert_eq!(page.style("p").decor().opacity, 1.0);
    }

    #[test]
    fn those_inside_follow() {
        let css = "p,i{color:#000;transition:color 1s linear} i{color:lime} u::before{content:'x'}";
        let mut page = Page::new("<body><p>x<b><u>y</u></b><i>z", css);
        page.change(&format!("{css} p{{color:#f00}}"), 0.0);
        let (changed, style) = page.at(0.5);
        assert!(changed.layout && style.color == Color::rgb(0x800000));
        assert_eq!(page.style("u").color, Color::rgb(0x800000));
        let before = page.styles.before(page.doc.find("u").unwrap());
        assert_eq!(before.unwrap().0.color, Color::rgb(0x800000));
        assert_eq!(page.style("i").color, Color::rgb(0xff00));
        page.at(1.0);
        assert_eq!(page.style("u").color, Color::rgb(0xff0000));
    }

    #[test]
    fn rests_when_nobody_looks() {
        let css = "@keyframes a{to{opacity:0}} p{animation:a 1s infinite} b{animation:a 5s}";
        let page = Page::new("<p>x</p><b>y", css);
        assert_eq!(page.line.next(1.0, &|_, _| false), Some(4.0));
        let page = Page::new("<p>x", css);
        assert_eq!(page.line.next(1.0, &|_, _| false), None);
        let css = css.replace("1s", "1s steps(4)");
        let page = Page::new("<p>x", &css);
        assert!((page.next(0.1).unwrap() - 0.15).abs() < 1e-3);
    }

    #[test]
    fn drawings_change_apart() {
        let css = "@keyframes a{to{stroke-dashoffset:0}} \
                   circle{stroke-dashoffset:8;animation:a 1s linear infinite}";
        let mut page = Page::new("<svg><circle r=5 /></svg>", css);
        let svg = page.doc.find("svg").unwrap();
        let changed = page.line.advance(&page.doc, &mut page.styles, 0.5);
        assert_eq!((changed.layout, changed.drawings), (false, vec![svg]));
        assert_eq!(&*page.style("circle").text().vector[0].value, "4");
    }
}
