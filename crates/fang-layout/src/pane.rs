//! Parts of a page that are cut off, or that do not move like the rest of it: boxes with
//! `overflow`, and boxes with `position: fixed` or `sticky`.
//!
//! All places on a [`Page`] are those of now. When something scrolls, everything in it is
//! moved, so nobody else has to know about it. Only the cutting is left for the painting.

use crate::flow::{Elem, Flow, Mark, across, along, fill_count, sides};
use crate::order::Layer;
use crate::{Effect, Item, Matrix, Page, Paint, Rect};
use fang_css::{Color, Edges, Overflow, Position, Size};
use fang_dom::NodeId;
use std::ops::Range;

/// Width of a scroll bar, and the least length of the part that moves.
const BAR: f32 = 8.0;
const MIN_BAR: f32 = 24.0;
const BAR_COLOR: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 100,
};
/// Less than this is not worth a scroll bar. Rounding alone can cause it.
const LEAST: f32 = 1.0;
/// Larger than any page, but still exact enough to calculate with.
const FAR: f32 = 1e8;
const EVERYWHERE: Rect = Rect {
    x: -FAR,
    y: -FAR,
    width: 2.0 * FAR,
    height: 2.0 * FAR,
};
const OUTSIDE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Cuts off what sticks out. Boxes with `overflow: clip` do not hold sticky boxes.
    Cut { holds: bool },
    Scroll {
        /// Size of the content, and which directions the person may scroll.
        size: (f32, f32),
        axes: (bool, bool),
    },
    /// The part of a scroll bar that moves.
    Bar { down: bool },
    /// Stays at its place in the window.
    Fixed,
    /// A box with `position: fixed` in one with `transform`, which it moves with.
    Held,
    /// Stays in the visible part as long as `limit`, the box around it, can be seen.
    Sticky {
        inset: Edges<Option<f32>>,
        limit: Option<(NodeId, Rect)>,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct Pane {
    kind: Kind,
    node: NodeId,
    /// What can be seen, or the place of a sticky box in the normal flow.
    rect: Rect,
    /// How far the content was moved from where it would be without scrolling.
    moved: (f32, f32),
    /// Where places in here are on the page, if boxes around are turned by `transform`. Links
    /// and boxes have their places on the page, but items are only turned when they are painted.
    turn: Option<Box<Matrix>>,
    /// During layout the first pane inside this one, which are those just before it. Later
    /// the first pane that is not inside. Those inside follow it.
    end: usize,
    items: Range<usize>,
    links: Range<usize>,
    boxes: Range<usize>,
}

/// The panes of a page, outer ones before those inside.
#[derive(Clone, Debug, Default)]
pub struct Panes {
    list: Vec<Pane>,
    outer: Vec<u32>,
    /// Which pane the items, links and boxes belong to, from this one on.
    items: Vec<(u32, u32)>,
    links: Vec<(u32, u32)>,
    boxes: Vec<(u32, u32)>,
    /// The items that open a group.
    groups: Vec<u32>,
}

impl Pane {
    /// Moves the pane, which goes `on_page` as far on the page.
    fn shift(&mut self, by: (f32, f32), on_page: (f32, f32)) {
        self.rect.shift(by.0, by.1);
        if let Kind::Sticky {
            limit: Some((_, limit)),
            ..
        } = &mut self.kind
        {
            limit.shift(by.0, by.1);
        }
        if let Some(turn) = &mut self.turn {
            let back = Matrix::moving(-by.0, -by.1);
            **turn = Matrix::moving(on_page.0, on_page.1).then(**turn).then(back);
        }
    }

    /// The part of the page that it covers.
    fn on_page(&self) -> Rect {
        let turn = self.turn.as_ref();
        turn.map_or(self.rect, |turn| turn.bounds(self.rect))
    }

    fn cuts(&self) -> bool {
        matches!(self.kind, Kind::Cut { .. } | Kind::Scroll { .. })
    }
}

/// Shortens a list with the pane of everything to the places where it changes.
fn runs(owners: &[u32]) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for (at, owner) in owners.iter().enumerate() {
        if runs.last().is_none_or(|(_, last)| last != owner) {
            runs.push((at as u32, *owner));
        }
    }
    runs.shrink_to_fit();
    runs
}

fn ranges(runs: &[(u32, u32)], count: usize) -> impl Iterator<Item = (Range<usize>, u32)> + '_ {
    let ends = runs.iter().skip(1).map(|run| run.0 as usize);
    let starts = runs.iter().zip(ends.chain([count]));
    starts.map(|((start, pane), end)| (*start as usize..end, *pane))
}

impl Panes {
    /// Puts the panes that layout found into their final order. Returns the pane of every item.
    pub(crate) fn new(mut list: Vec<Pane>, page: &Page) -> (Self, Vec<u32>) {
        if list.is_empty() {
            return Default::default();
        }
        // Panes were finished before those around them.
        let count = list.len();
        list.reverse();
        for pane in &mut list {
            pane.end = count - pane.end;
        }
        let mut outer = vec![OUTSIDE; count];
        let owners = |count| vec![OUTSIDE; count];
        let mut item_owners = owners(page.items.len());
        let mut link_owners = owners(page.links.len());
        let mut box_owners = owners(page.boxes.len());
        let mut open: Vec<usize> = Vec::new();
        for (at, pane) in list.iter().enumerate() {
            while open.last().is_some_and(|last| list[*last].end <= at) {
                open.pop();
            }
            outer[at] = open.last().map_or(OUTSIDE, |last| *last as u32);
            open.push(at);
            item_owners[pane.items.clone()].fill(at as u32);
            link_owners[pane.links.clone()].fill(at as u32);
            box_owners[pane.boxes.clone()].fill(at as u32);
        }
        let panes = Self {
            list,
            outer,
            items: Vec::new(),
            links: runs(&link_owners),
            boxes: runs(&box_owners),
            groups: Vec::new(),
        };
        (panes, item_owners)
    }

    /// Takes over the items in their final order.
    pub(crate) fn set_items(&mut self, items: &[Item], owners: &[u32]) {
        let opens = |(_, item): &(usize, &Item)| matches!(item, Item::Open(_));
        let groups = items.iter().enumerate().filter(opens);
        self.groups = groups.map(|(at, _)| at as u32).collect();
        if self.list.is_empty() {
            return;
        }
        self.items = runs(owners);
        // Boxes that nobody can see have lost their bars, and cannot be scrolled either.
        let mut has_items = vec![false; self.list.len()];
        for (_, owner) in &self.items {
            if let Some(known) = has_items.get_mut(*owner as usize) {
                *known = true;
            }
        }
        for at in 0..self.list.len() {
            let is_bar = |bar: &usize| {
                self.list[*bar].node == self.list[at].node
                    && matches!(self.list[*bar].kind, Kind::Bar { .. })
            };
            let mut bars = (at.saturating_sub(2)..at).filter(is_bar);
            if matches!(self.list[at].kind, Kind::Scroll { .. }) && !bars.any(|bar| has_items[bar])
            {
                self.list[at].kind = Kind::Cut { holds: true };
            }
        }
    }

    /// Makes room for items before all others, which belong to no pane.
    pub(crate) fn insert_first(&mut self, count: usize) {
        let starts = self.items.iter_mut().map(|run| &mut run.0);
        for at in starts.chain(&mut self.groups) {
            *at += count as u32;
        }
        if !self.items.is_empty() && count > 0 {
            self.items.insert(0, (0, OUTSIDE));
        }
    }

    /// Which items belong together. Without panes, all of them do.
    fn runs(&self) -> &[(u32, u32)] {
        match &self.items[..] {
            [] => &[(0, OUTSIDE)],
            runs => runs,
        }
    }

    /// The pane and those around it.
    fn chain(&self, pane: u32) -> impl Iterator<Item = usize> + '_ {
        let known = |pane: u32| (pane != OUTSIDE).then_some(pane as usize);
        std::iter::successors(known(pane), move |at| known(self.outer[*at]))
    }

    /// The part of the page where something in this pane can be seen.
    fn clip(&self, pane: u32) -> Rect {
        self.chain(pane)
            .map(|at| &self.list[at])
            .filter(|pane| pane.cuts())
            .fold(EVERYWHERE, |clip, pane| clip.intersect(&pane.on_page()))
    }

    /// The pane that an item belongs to, and where the next one begins.
    fn owner(&self, item: usize) -> (u32, usize) {
        let next = self.items.partition_point(|run| run.0 as usize <= item);
        let end = self
            .items
            .get(next)
            .map_or(usize::MAX, |run| run.0 as usize);
        let owner = next.checked_sub(1).map(|run| self.items[run].1);
        (owner.unwrap_or(OUTSIDE), end)
    }

    fn is_fixed(&self, pane: u32) -> bool {
        let mut chain = self.chain(pane);
        chain.any(|at| self.list[at].kind == Kind::Fixed)
    }
}

impl Page {
    /// How an item is cut by the boxes around it, and the end of the items that are cut in the
    /// same way. For what is in a group, `group` is the item that opens it, and only boxes
    /// inside that group count.
    pub fn cut(&self, item: usize, group: Option<usize>) -> (Rect, usize) {
        let (owner, end) = self.panes.owner(item);
        let outer = group.map_or(OUTSIDE, |group| self.panes.owner(group).0);
        let chain = self.panes.chain(owner);
        let clip = chain
            .take_while(|at| *at as u32 != outer)
            .map(|at| &self.panes.list[at])
            .filter(|pane| pane.cuts())
            .fold(EVERYWHERE, |clip, pane| clip.intersect(&pane.rect));
        (clip, end)
    }

    /// The part of the page where this item can be seen.
    pub fn clip_of(&self, item: usize) -> Rect {
        self.panes.clip(self.panes.owner(item).0)
    }

    /// Finds out how much room the content of groups needs now.
    pub(crate) fn fit_groups(&mut self) {
        for group in self.panes.groups.iter().rev() {
            let start = *group as usize;
            let Item::Open(own) = &self.items[start] else {
                continue;
            };
            let (end, mut around) = (start + 1 + own.count, Rect::default());
            let (mut at, mut run) = (start + 1, 0);
            let mut clip = EVERYWHERE;
            while at < end {
                if at >= run {
                    (clip, run) = self.cut(at, Some(start));
                }
                let bounds = match &self.items[at] {
                    Item::Open(inner) => {
                        at += inner.count;
                        inner.outside()
                    }
                    item => item.bounds(),
                };
                around = around.join(&bounds.intersect(&clip));
                at += 1;
            }
            if let Item::Open(own) = &mut self.items[start] {
                own.bounds = around;
            }
        }
    }

    /// The parts of the clickable areas that can be seen. Later ones are above earlier ones.
    pub fn areas(&self) -> impl DoubleEndedIterator<Item = (Rect, NodeId)> {
        self.seen(&self.links, &self.panes.links)
    }

    /// The same for the boxes of elements.
    pub fn seen_boxes(&self) -> impl DoubleEndedIterator<Item = (Rect, NodeId)> {
        self.seen(&self.boxes, &self.panes.boxes)
    }

    fn seen<'a>(
        &self,
        areas: &'a [(Rect, NodeId)],
        runs: &[(u32, u32)],
    ) -> impl DoubleEndedIterator<Item = (Rect, NodeId)> + use<'a> {
        let mut clips = vec![];
        for (range, pane) in ranges(runs, areas.len()) {
            clips.push((range.end, self.panes.clip(pane)));
        }
        let areas = areas.iter().enumerate().map(move |(at, (rect, node))| {
            let run = clips.partition_point(|(end, _)| *end <= at);
            let clip = clips.get(run).map_or(EVERYWHERE, |(_, clip)| *clip);
            (rect.intersect(&clip), *node)
        });
        areas.filter(|(area, _)| area.width > 0.0 && area.height > 0.0)
    }

    /// Lowest point that can be seen by scrolling.
    pub(crate) fn bottom(&self) -> f32 {
        let mut bottom = 0.0f32;
        for (range, pane) in ranges(self.panes.runs(), self.items.len()) {
            if self.panes.is_fixed(pane) {
                continue;
            }
            let clip = self.panes.clip(pane);
            let end = clip.y + clip.height;
            for item in &self.items[range] {
                bottom = bottom.max(low(item).min(end));
            }
        }
        bottom
    }

    /// Moves everything in a pane, but not the pane itself. Returns whether anything changed.
    fn move_inside(&mut self, pane: usize, by: (f32, f32)) -> bool {
        if by == (0.0, 0.0) {
            return false;
        }
        let end = self.panes.list[pane].end;
        let inside = pane as u32..end as u32;
        let on_page = match &self.panes.list[pane].turn {
            Some(turn) => {
                let zero = turn.apply(0.0, 0.0);
                let to = turn.apply(by.0, by.1);
                (to.0 - zero.0, to.1 - zero.1)
            }
            None => by,
        };
        for (range, owner) in ranges(&self.panes.items, self.items.len()) {
            if inside.contains(&owner) {
                for item in &mut self.items[range] {
                    item.shift(by.0, by.1);
                }
            }
        }
        for (areas, runs) in [
            (&mut self.links, &self.panes.links),
            (&mut self.boxes, &self.panes.boxes),
        ] {
            for (range, owner) in ranges(runs, areas.len()) {
                if inside.contains(&owner) {
                    for (rect, _) in &mut areas[range] {
                        rect.shift(on_page.0, on_page.1);
                    }
                }
            }
        }
        for inner in &mut self.panes.list[pane + 1..end] {
            inner.shift(by, on_page);
        }
        let old = &mut self.panes.list[pane].moved;
        *old = (old.0 + by.0, old.1 + by.1);
        true
    }

    /// How far a pane can be scrolled in both directions.
    fn reach(&self, pane: usize) -> (f32, f32) {
        let pane = &self.panes.list[pane];
        let Kind::Scroll { size, axes } = pane.kind else {
            return (0.0, 0.0);
        };
        let reach = |size: f32, room: f32, allowed: bool| {
            let more = size - room;
            if allowed && more >= LEAST { more } else { 0.0 }
        };
        (
            reach(size.0, pane.rect.width, axes.0),
            reach(size.1, pane.rect.height, axes.1),
        )
    }

    fn scroll_pane(&mut self, pane: usize, to: (f32, f32)) {
        let reach = self.reach(pane);
        let to = (to.0.clamp(0.0, reach.0), to.1.clamp(0.0, reach.1));
        let old = self.panes.list[pane].moved;
        if self.move_inside(pane, (-to.0 - old.0, -to.1 - old.1)) {
            self.place_bars(pane);
            self.fit_groups();
        }
    }

    /// The boxes under this place of the page that scroll, the innermost first.
    fn scrollers(&self, x: f32, y: f32) -> impl Iterator<Item = usize> {
        let list = &self.panes.list;
        let hit = |at: &usize| {
            matches!(list[*at].kind, Kind::Scroll { .. })
                && self.panes.clip(*at as u32).contains(x, y)
        };
        let top = (0..list.len()).rfind(hit);
        let chain = self.panes.chain(top.map_or(OUTSIDE, |at| at as u32));
        chain.filter(|at| matches!(list[*at].kind, Kind::Scroll { .. }))
    }

    /// Whether something under this place can be scrolled up and down on its own.
    pub fn can_scroll(&self, x: f32, y: f32) -> (bool, bool) {
        let mut can = (false, false);
        for pane in self.scrollers(x, y) {
            let at = -self.panes.list[pane].moved.1;
            can.0 |= at > 0.0;
            can.1 |= at + LEAST / 2.0 < self.reach(pane).1;
        }
        can
    }

    /// The box that the wheel scrolls at this place, and where it will be then.
    pub fn wheel(&self, x: f32, y: f32, by: f32) -> Option<(NodeId, (f32, f32))> {
        self.scrollers(x, y).find_map(|pane| {
            let (at, reach) = (self.panes.list[pane].moved, self.reach(pane));
            let to = (-at.1 + by).clamp(0.0, reach.1);
            (to != -at.1).then_some((self.panes.list[pane].node, (-at.0, to)))
        })
    }

    /// The scroll bar at this place: its box, whether it goes down, and the distance from its
    /// start.
    pub fn bar_at(&self, x: f32, y: f32) -> Option<(NodeId, bool, f32)> {
        let panes = self.panes.list.iter().enumerate();
        let mut bars = panes.filter_map(|(at, pane)| match pane.kind {
            Kind::Bar { down } => {
                let rect = pane.on_page();
                let seen = rect.intersect(&self.panes.clip(at as u32));
                let from = if down { y - rect.y } else { x - rect.x };
                seen.contains(x, y).then_some((pane.node, down, from))
            }
            _ => None,
        });
        bars.next_back()
    }

    /// Where a box is scrolled to when its bar is pulled so that it starts at `start`.
    pub fn pull_bar(&self, node: NodeId, down: bool, start: f32) -> Option<(f32, f32)> {
        let pane = self.scroller(node)?;
        let (list, reach) = (&self.panes.list, self.reach(pane));
        let at = list[pane].moved;
        let bar = list
            .iter()
            .find(|bar| bar.node == node && bar.kind == Kind::Bar { down })?;
        let part = |start: f32, room: f32, bar: f32, reach: f32| {
            start.clamp(0.0, (room - bar).max(0.0)) / (room - bar).max(1.0) * reach
        };
        let (rect, bar) = (list[pane].on_page(), bar.on_page());
        Some(if down {
            let to = part(start - rect.y, rect.height, bar.height, reach.1);
            (-at.0, to)
        } else {
            let to = part(start - rect.x, rect.width, bar.width, reach.0);
            (to, -at.1)
        })
    }

    fn scroller(&self, node: NodeId) -> Option<usize> {
        let mut panes = self.panes.list.iter();
        panes.position(|pane| pane.node == node && matches!(pane.kind, Kind::Scroll { .. }))
    }

    /// Scrolls a box, if it still can be scrolled.
    pub fn scroll_box(&mut self, node: NodeId, to: (f32, f32)) {
        if let Some(pane) = self.scroller(node) {
            self.scroll_pane(pane, to);
        }
    }

    /// How boxes have to be scrolled so that `area`, which belongs to `node`, can be seen.
    pub fn uncover(&self, node: NodeId, area: Rect) -> Option<(NodeId, (f32, f32))> {
        let link = self.links.iter().position(|(_, own)| *own == node)?;
        let runs = &self.panes.links;
        let run = runs.partition_point(|(start, _)| *start as usize <= link);
        let owner = runs.get(run.checked_sub(1)?)?.1;
        let pane = self.panes.chain(owner);
        let pane = pane.into_iter().find(|at| self.reach(*at) != (0.0, 0.0))?;
        let (room, at) = (self.panes.list[pane].on_page(), self.panes.list[pane].moved);
        // As little as needed, and the start is more important than the end.
        let need = |start: f32, size: f32, from: f32, room: f32| {
            let behind = (start + size - from - room).max(0.0);
            behind.min(start - from).max(0.0) + (start - from).min(0.0)
        };
        let dx = need(area.x, area.width, room.x, room.width);
        let dy = need(area.y, area.height, room.y, room.height);
        let to = (-at.0 + dx, -at.1 + dy);
        ((dx, dy) != (0.0, 0.0)).then_some((self.panes.list[pane].node, to))
    }

    /// Moves what has a place in the window, when the page is scrolled to `scroll`.
    pub fn follow(&mut self, scroll: f32, width: f32, height: f32) {
        let window = Rect {
            x: 0.0,
            y: scroll,
            width,
            height,
        };
        let mut moved = false;
        for at in 0..self.panes.list.len() {
            let pane = &self.panes.list[at];
            let by = match pane.kind {
                Kind::Fixed => (0.0, scroll - pane.moved.1),
                Kind::Sticky { inset, limit } => {
                    let mut around = self.panes.chain(self.panes.outer[at]);
                    let holds = |pane: &usize| {
                        let kind = self.panes.list[*pane].kind;
                        matches!(kind, Kind::Cut { holds: true } | Kind::Scroll { .. })
                    };
                    let view = around.find(holds).map(|pane| self.panes.list[pane].rect);
                    let limit = limit.map_or(EVERYWHERE, |(_, limit)| limit);
                    let to = stick(pane.rect, view.unwrap_or(window), inset, limit);
                    (to.0 - pane.moved.0, to.1 - pane.moved.1)
                }
                _ => continue,
            };
            moved |= self.move_inside(at, by);
        }
        if moved {
            self.fit_groups();
        }
    }

    /// Whether something keeps its place in the window while the page scrolls. Then the pixels
    /// of the page cannot simply be moved. Boxes that scroll by themselves do not count: they
    /// move with the page, and only need new pixels when their own content was scrolled.
    pub fn moves_with_view(&self) -> bool {
        let mut panes = self.panes.list.iter();
        panes.any(|pane| matches!(pane.kind, Kind::Fixed | Kind::Sticky { .. }))
            || self.has_fixed_pictures()
    }

    /// Moves the scroll bars of a box to where they belong.
    fn place_bars(&mut self, pane: usize) {
        let (reach, scroller) = (self.reach(pane), self.panes.list[pane].clone());
        let area = scroller.rect;
        // Bars come just before their box here, because they were made just after it.
        for at in pane.saturating_sub(2)..pane {
            let bar = &self.panes.list[at];
            let Kind::Bar { down } = bar.kind else {
                continue;
            };
            if bar.node != scroller.node {
                continue;
            }
            let (room, reach, moved) = if down {
                (area.height, reach.1, -scroller.moved.1)
            } else {
                (area.width, reach.0, -scroller.moved.0)
            };
            let mut rect = Rect::default();
            if reach > 0.0 {
                let length = (room * room / (room + reach)).max(MIN_BAR).min(room);
                let start = (room - length) * moved / reach;
                let thick = BAR.min(area.width).min(area.height);
                rect = if down {
                    Rect {
                        x: area.x + area.width - thick,
                        y: area.y + start,
                        width: thick,
                        height: length,
                    }
                } else {
                    Rect {
                        x: area.x + start,
                        y: area.y + area.height - thick,
                        width: length,
                        height: thick,
                    }
                };
            }
            self.panes.list[at].rect = rect;
            let owned = ranges(&self.panes.items, self.items.len());
            for (range, _) in owned.filter(|(_, owner)| *owner as usize == at) {
                for item in &mut self.items[range] {
                    if let Item::Fill { rect: place, .. } = item {
                        *place = rect;
                    }
                }
            }
        }
    }

    pub(crate) fn place_all_bars(&mut self) {
        for pane in 0..self.panes.list.len() {
            if matches!(self.panes.list[pane].kind, Kind::Scroll { .. }) {
                self.place_bars(pane);
            }
        }
    }
}

/// How far a sticky box is from its normal place.
fn stick(own: Rect, view: Rect, inset: Edges<Option<f32>>, limit: Rect) -> (f32, f32) {
    let along = |own: (f32, f32), view: (f32, f32), limit: (f32, f32), inset: [Option<f32>; 2]| {
        let mut at = own.0;
        if let Some(end) = inset[1] {
            at = at.min((view.0 + view.1 - end - own.1).max(limit.0.min(own.0)));
        }
        if let Some(start) = inset[0] {
            at = at.max((view.0 + start).min((limit.0 + limit.1 - own.1).max(own.0)));
        }
        at - own.0
    };
    (
        along(
            (own.x, own.width),
            (view.x, view.width),
            (limit.x, limit.width),
            [inset.left, inset.right],
        ),
        along(
            (own.y, own.height),
            (view.y, view.height),
            (limit.y, limit.height),
            [inset.top, inset.bottom],
        ),
    )
}

/// Where an item ends that makes the page higher. Shadows do not.
fn low(item: &Item) -> f32 {
    match item {
        Item::Fill { rect, .. } => rect.y + rect.height,
        Item::Image { rect, clip, .. } => (rect.y + rect.height).min(clip.y + clip.height),
        Item::Text { baseline, .. } => *baseline,
        Item::Shape(shape) => match &shape.paint {
            Paint::Fill { .. } | Paint::Picture { .. } | Paint::Border { .. } => {
                shape.clip.y + shape.clip.height
            }
            _ => 0.0,
        },
        Item::Open(_) | Item::Close => 0.0,
    }
}

/// The matrix of a group that turns what is inside.
fn turning(item: &Item) -> Option<Matrix> {
    match item {
        Item::Open(group) => match group.effect {
            Effect::Mix { matrix, .. } => matrix,
            Effect::Round(_) => None,
        },
        _ => None,
    }
}

impl<'a> Flow<'a> {
    /// Moves the panes between two marks.
    pub fn shift_panes(&mut self, from: Mark, to: Mark, by: (f32, f32)) {
        for pane in &mut self.panes[from.panes..to.panes] {
            pane.shift(by, by);
        }
    }

    /// Fixed boxes move together with a box that is transformed.
    pub fn hold_fixed(&mut self, from: Mark) {
        for pane in &mut self.panes[from.panes..] {
            if pane.kind == Kind::Fixed {
                pane.kind = Kind::Held;
            }
        }
    }

    /// Tells the panes in a box that it is turned.
    pub fn turn_panes(&mut self, from: Mark, matrix: Matrix) {
        for pane in &mut self.panes[from.panes..] {
            let inner = pane.turn.as_ref().map(|turn| **turn);
            let all = inner.map_or(matrix, |inner| matrix.then(inner));
            pane.turn = Some(Box::new(all));
        }
    }

    /// The place of an item, as far as it is known without shaping its text again.
    fn place_of(&self, item: &Item) -> Rect {
        match item {
            Item::Fill { rect, .. } => *rect,
            Item::Image { clip, .. } => *clip,
            Item::Text {
                x,
                baseline,
                text,
                font,
                ..
            } => {
                let metrics = self.fonts.metrics(*font);
                Rect {
                    x: *x,
                    y: baseline - metrics.ascent,
                    width: self.fonts.width(*font, text),
                    height: metrics.ascent + metrics.descent,
                }
            }
            Item::Shape(shape) => shape.clip,
            Item::Open(_) | Item::Close => Rect::default(),
        }
    }

    /// Everything that can be seen of the items from `first` on, which includes what inner
    /// panes from `panes` on show. Shadows are left out if they do not count.
    fn extents(&self, first: usize, panes: usize, shadows: bool) -> Vec<Rect> {
        // Those that are not inside of others, from the last to the first.
        let mut cuts: Vec<(&Range<usize>, Rect)> = Vec::new();
        let mut end = self.panes.len();
        while end > panes {
            let pane = &self.panes[end - 1];
            if pane.cuts() {
                cuts.push((&pane.items, pane.rect));
                end = pane.end;
            } else {
                end -= 1;
            }
        }
        let mut out: Vec<Rect> = Vec::new();
        // The groups around, with what was found before them.
        let mut open = Vec::new();
        let mut at = first;
        while let Some(item) = self.page.items.get(at) {
            if let Some((items, rect)) = cuts.pop_if(|(items, _)| items.start <= at) {
                out.push(rect);
                at = items.end.max(at);
                continue;
            }
            at += 1;
            match item {
                Item::Open(_) => open.push((out.len(), turning(item))),
                Item::Close => {
                    if let Some((from, Some(matrix))) = open.pop() {
                        for rect in &mut out[from..] {
                            *rect = matrix.bounds(*rect);
                        }
                    }
                }
                Item::Shape(shape) if !shadows => match shape.paint {
                    Paint::Shadow { .. } | Paint::TextShadow { .. } => {}
                    _ => out.push(shape.clip),
                },
                _ => out.push(self.place_of(item)),
            }
        }
        out.retain(|rect| !rect.is_empty());
        out
    }

    fn push_pane(&mut self, kind: Kind, node: NodeId, rect: Rect, from: Mark) {
        self.panes.push(Pane {
            kind,
            node,
            rect,
            moved: (0.0, 0.0),
            turn: None,
            end: from.panes,
            items: from.items..self.page.items.len(),
            links: from.links..self.page.links.len(),
            boxes: from.boxes..self.page.boxes.len(),
        });
    }

    /// Cuts the content of a finished box with this border box. `content` is where its normal
    /// content ends, if that is known.
    pub fn cut_box(
        &mut self,
        elem: Elem<'a>,
        from: Mark,
        fills: usize,
        rect: Rect,
        content: Option<f32>,
    ) {
        self.set_limits(elem, from, rect);
        if elem.overflow() != Overflow::Visible && elem.can_cut() {
            // The areas of the box itself come first, and stay where they are.
            let is_own = |areas: &[(Rect, NodeId)], at: usize| {
                areas.get(at).is_some_and(|(_, node)| *node == elem.id)
            };
            let has_area = !elem.style.hidden && self.is_target(elem);
            let own_link = has_area && is_own(&self.page.links, from.links);
            let own_box = self.has_box(elem) && is_own(&self.page.boxes, from.boxes);
            let inside = Mark {
                items: fills + fill_count(elem.style),
                links: from.links + usize::from(own_link),
                boxes: from.boxes + usize::from(own_box),
                ..from
            };
            self.cut(elem, inside, rect, content);
        }
    }

    /// The box of a table was noted before the table itself, but moves with it.
    pub fn hold_box(&mut self, elem: Elem<'a>, from: Mark) {
        if let Some(pane) = self.panes[from.panes..].last_mut()
            && pane.node == elem.id
            && matches!(pane.kind, Kind::Fixed | Kind::Sticky { .. })
        {
            pane.boxes.start = from.boxes;
        }
    }

    /// Makes a pane for a finished box that does not move like the rest.
    pub fn stick_box(&mut self, elem: Elem<'a>, from: Mark, rect: Rect) {
        let style = elem.style;
        let inset = style.rare().inset;
        let some = [inset.top, inset.right, inset.bottom, inset.left];
        match style.position {
            Position::Fixed => self.push_pane(Kind::Fixed, elem.id, rect, from),
            Position::Sticky if some.iter().any(|size| *size != Size::Auto) => {
                let inset = Edges {
                    top: inset.top.resolve(self.window.height),
                    right: inset.right.resolve(self.window.width),
                    bottom: inset.bottom.resolve(self.window.height),
                    left: inset.left.resolve(self.window.width),
                };
                let kind = Kind::Sticky { inset, limit: None };
                self.push_pane(kind, elem.id, rect, from);
            }
            _ => {}
        }
    }

    fn cut(&mut self, elem: Elem<'a>, from: Mark, rect: Rect, content: Option<f32>) {
        let style = elem.style;
        let border = style.border;
        let area = Rect {
            x: rect.x + border.left,
            y: rect.y + border.top,
            width: (rect.width - across(border)).max(0.0),
            height: (rect.height - along(border)).max(0.0),
        };
        let (mut x, mut y) = (elem.overflow_x(), elem.overflow_y());
        let scrolls = x == Overflow::Scroll || y == Overflow::Scroll;
        let all = self.extents(from.items, from.panes, !scrolls);
        if style.hidden {
            // Nobody can scroll a closed menu, and its bars must not show.
            (x, y) = (x.min(Overflow::Hidden), y.min(Overflow::Hidden));
        }
        if x < Overflow::Hidden {
            // `clip` can leave one direction open.
            let mut area = area;
            if x == Overflow::Visible {
                (area.x, area.width) = (EVERYWHERE.x, EVERYWHERE.width);
            }
            if y == Overflow::Visible {
                (area.y, area.height) = (EVERYWHERE.y, EVERYWHERE.height);
            }
            if all.iter().any(|item| !is_inside(item, &area)) {
                self.push_pane(Kind::Cut { holds: false }, elem.id, area, from);
            }
            return;
        }
        if x != Overflow::Scroll && y != Overflow::Scroll {
            let mut inner = self.panes[from.panes..].iter();
            let holds = inner.any(|pane| !matches!(pane.kind, Kind::Cut { .. }));
            if !holds && all.iter().all(|item| is_inside(item, &area)) {
                return;
            }
            self.push_pane(Kind::Cut { holds: true }, elem.id, area, from);
            if !holds {
                self.drop_hidden(from.items, &area);
            }
            return;
        }
        let far = |end: f32, start: f32| if end.is_finite() { end - start } else { 0.0 };
        let right = all.iter().map(|item| item.x + item.width);
        let below = all.iter().map(|item| item.y + item.height).chain(content);
        let size = (
            far(right.fold(area.x, f32::max), area.x),
            far(below.fold(area.y, f32::max), area.y),
        );
        // What sticks to its edges may go as far as the content does.
        for pane in &mut self.panes[from.panes..] {
            if let Kind::Sticky {
                limit: Some((node, limit)),
                ..
            } = &mut pane.kind
                && *node == elem.id
            {
                limit.width = limit.width.max(area.x + size.0 - limit.x);
                limit.height = limit.height.max(area.y + size.1 - limit.y);
            }
        }
        let axes = (x == Overflow::Scroll, y == Overflow::Scroll);
        self.push_pane(Kind::Scroll { size, axes }, elem.id, area, from);
        for down in [true, false] {
            let from = self.mark();
            self.page.items.push(Item::Fill {
                // Something, because empty items are thrown away. It gets its place later.
                rect: Rect {
                    x: area.x,
                    y: area.y,
                    width: 1.0,
                    height: 1.0,
                },
                color: BAR_COLOR,
            });
            self.push_pane(Kind::Bar { down }, elem.id, Rect::default(), from);
            // Above the content, also if parts of it are positioned.
            self.layers.push(Layer {
                start: from.items,
                end: from.items + 1,
                head: 0,
                tail: 0,
                level: 1,
            });
        }
    }

    /// Forgets the items from `first` on that nobody can ever see.
    fn drop_hidden(&mut self, first: usize, area: &Rect) {
        // What is in turned boxes is not where it seems to be.
        let mut turned = 0;
        for at in first..self.page.items.len() {
            let item = &self.page.items[at];
            match item {
                Item::Open(_) if turned > 0 || turning(item).is_some() => turned += 1,
                Item::Close if turned > 0 => turned -= 1,
                Item::Open(_) | Item::Close => {}
                _ if turned > 0 => {}
                _ if !self.place_of(item).intersect(area).is_empty() => {}
                _ => {
                    self.page.items[at] = Item::Fill {
                        rect: Rect::default(),
                        color: Color::TRANSPARENT,
                    }
                }
            }
        }
    }

    /// Tells the sticky boxes inside `elem` which space they may not leave.
    fn set_limits(&mut self, elem: Elem<'a>, from: Mark, rect: Rect) {
        let sides = sides(elem.style, self.cx.width);
        let room = Rect {
            x: rect.x + sides.left,
            y: rect.y + sides.top,
            width: (rect.width - across(sides)).max(0.0),
            height: (rect.height - along(sides)).max(0.0),
        };
        for pane in &mut self.panes[from.panes..] {
            if let Kind::Sticky { limit, .. } = &mut pane.kind {
                limit.get_or_insert((elem.id, room));
            }
        }
    }

    /// Adapts the panes of a finished box that became higher.
    pub fn grow_panes(&mut self, elem: Elem<'a>, from: Mark, to: Mark, extra: f32) {
        for pane in &mut self.panes[from.panes..to.panes] {
            if pane.node == elem.id && !matches!(pane.kind, Kind::Bar { .. }) {
                pane.rect.height += extra;
            }
            if let Kind::Sticky {
                limit: Some((node, limit)),
                ..
            } = &mut pane.kind
                && *node == elem.id
            {
                limit.height += extra;
            }
        }
    }
}

fn is_inside(rect: &Rect, area: &Rect) -> bool {
    // Parts of a pixel do not matter.
    let slack = 0.5;
    rect.x + slack >= area.x
        && rect.y + slack >= area.y
        && rect.x + rect.width <= area.x + area.width + slack
        && rect.y + rect.height <= area.y + area.height + slack
}
