//! Grid layout: placing items in rows and columns, and sizing those.

use crate::Rect;
use crate::flex::{align_offset, distribute, share};
use crate::flow::{Elem, Flow, across, along, ends, margins, sides};
use crate::measure::Widths;
use fang_css::{
    Area, Justify, Line, MAX_LINES, Overflow, Rare, Size, Style, Track, TrackSize, Tracks,
};
use std::collections::HashSet;

/// Grid cells that are remembered as taken. Items beyond this may overlap.
const MAX_TAKEN: usize = 1_000_000;

/// A range of rows or columns.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    start: usize,
    count: usize,
}

impl Range {
    fn end(self) -> usize {
        self.start + self.count
    }
}

/// What an item asks from the tracks it covers.
#[derive(Clone, Copy)]
struct Demand {
    range: Range,
    min: f32,
    max: f32,
}

/// Turns `grid-row` or `grid-column` into a start, if it is fixed, and a length.
fn find_lines(
    lines: &[Line; 2],
    areas: &[Area],
    names: &[(Box<str>, i32)],
    side: fn(&Area) -> (u16, u16),
    count: usize,
) -> (Option<usize>, usize) {
    let named = |wanted: &str, suffix: &str| {
        let is = |name: &str| name.strip_suffix(suffix) == Some(wanted);
        let at = names.iter().find(|(name, _)| is(name))?.1;
        Some(if at < 0 { count as i32 + 1 + at } else { at })
    };
    let line = |line: &Line, end: bool| -> Option<i32> {
        match line {
            Line::At(at) if *at > 0 => Some(at - 1),
            // -1 is the last line of the explicit grid.
            Line::At(at) => Some((count as i32 + 1 + at).max(0)),
            Line::Area(name) => {
                let whole = &**name;
                let (name, end) = if let Some(name) = name.strip_suffix("-start") {
                    (name, false)
                } else if let Some(name) = name.strip_suffix("-end") {
                    (name, true)
                } else {
                    (&**name, end)
                };
                if let Some(area) = areas.iter().find(|area| &*area.name == name) {
                    let (first, last) = side(area);
                    return Some(i32::from(if end { last } else { first }));
                }
                // "a" also means the lines "a-start" and "a-end".
                let suffix = if end { "-end" } else { "-start" };
                named(whole, suffix).or_else(|| named(whole, ""))
            }
            Line::Auto | Line::Span(_) => None,
        }
    };
    let span = |line: &Line| match line {
        Line::Span(count) => Some(*count),
        _ => None,
    };
    let [first, last] = lines;
    let (start, count) = match (line(first, false), line(last, true)) {
        (Some(a), Some(b)) if a == b => (Some(a), 1),
        (Some(a), Some(b)) => (Some(a.min(b)), (a - b).abs()),
        (Some(a), None) => (Some(a), span(last).unwrap_or(1)),
        (None, Some(b)) => {
            let count = span(first).unwrap_or(1).min(b.max(1));
            (Some((b - count).max(0)), count)
        }
        (None, None) => (None, span(first).or(span(last)).unwrap_or(1)),
    };
    let limit = |n: i32| n.clamp(0, MAX_LINES) as usize;
    (start.map(limit), limit(count).max(1))
}

/// Gives every item its place. The first range of the result is the one that automatic
/// placement fills first: columns, unless `grid-auto-flow` is `column`.
fn place(wanted: &[[(Option<usize>, usize); 2]], explicit: usize) -> Vec<[Range; 2]> {
    let mut count = explicit.max(1);
    for [(start, length), _] in wanted {
        count = count.max(start.unwrap_or(0) + length);
    }
    let mut taken: HashSet<(u32, u32)> = HashSet::new();
    let is_free = |taken: &HashSet<(u32, u32)>, minor: Range, major: Range| {
        taken.is_empty()
            || (major.start..major.end()).all(|row| {
                (minor.start..minor.end())
                    .all(|column| !taken.contains(&(row as u32, column as u32)))
            })
    };
    let take = |taken: &mut HashSet<(u32, u32)>, minor: Range, major: Range| {
        for row in major.start..major.end() {
            for column in minor.start..minor.end() {
                if taken.len() < MAX_TAKEN {
                    taken.insert((row as u32, column as u32));
                }
            }
        }
    };
    let range = |start, count| Range { start, count };
    let mut out = vec![[range(0, 1); 2]; wanted.len()];
    // Items with a fixed row are placed first, then the others flow around them.
    for (at, [(minor, minors), (major, majors)]) in wanted.iter().enumerate() {
        let Some(major) = major else {
            continue;
        };
        let major = range(*major, *majors);
        let mut minor_range = range(minor.unwrap_or(0), *minors);
        if minor.is_none() {
            while minor_range.end() < count && !is_free(&taken, minor_range, major) {
                minor_range.start += 1;
            }
        }
        take(&mut taken, minor_range, major);
        out[at] = [minor_range, major];
    }
    let (mut row, mut column) = (0, 0);
    for (at, [(minor, minors), (major, majors)]) in wanted.iter().enumerate() {
        if major.is_some() {
            continue;
        }
        if let Some(minor) = minor {
            if *minor < column {
                row += 1;
            }
            column = *minor;
        }
        loop {
            if column + minors > count {
                (row, column) = (row + 1, 0);
            }
            if is_free(&taken, range(column, *minors), range(row, *majors)) {
                break;
            }
            if minor.is_some() {
                row += 1;
            } else {
                column += 1;
            }
        }
        out[at] = [range(column, *minors), range(row, *majors)];
        take(&mut taken, out[at][0], out[at][1]);
        column += minors;
    }
    out
}

/// The tracks that exist in the end: written ones, repeated ones, and automatic ones.
fn all_tracks(
    tracks: &Tracks,
    auto: &[Track],
    space: Option<f32>,
    gap: f32,
    named: usize,
) -> Vec<Track> {
    let mut list = tracks.list.clone();
    if !tracks.repeat.is_empty() {
        let size = |track: &Track| {
            let of = |size: TrackSize| match size {
                TrackSize::Size(size) => size.resolve(space.unwrap_or(0.0)),
                TrackSize::Fr(_) => None,
            };
            of(track.max).or(of(track.min)).unwrap_or(0.0)
        };
        let fixed: f32 = list.iter().map(|track| size(track) + gap).sum();
        let once: f32 = tracks.repeat.iter().map(|track| size(track) + gap).sum();
        let count = ((space.unwrap_or(0.0) + gap - fixed) / once.max(1.0)).floor();
        let count = count.clamp(1.0, MAX_LINES as f32) as usize;
        let repeated = tracks.repeat.iter().copied().cycle();
        let repeated: Vec<_> = repeated
            .take((count * tracks.repeat.len()).min(MAX_LINES as usize))
            .collect();
        list.splice(tracks.repeat_at..tracks.repeat_at, repeated);
    }
    while list.len() < named {
        list.push(auto_track(auto, list.len()));
    }
    list
}

fn auto_track(auto: &[Track], at: usize) -> Track {
    if auto.is_empty() {
        Track::AUTO
    } else {
        auto[at % auto.len()]
    }
}

fn is_auto(size: TrackSize) -> bool {
    matches!(size, TrackSize::Size(Size::Auto))
}

/// Decides the size of every track. Without `space` they get as big as they want.
fn size_tracks(
    tracks: &[Track],
    demands: &mut [Demand],
    space: Option<f32>,
    gap: f32,
    stretch: bool,
) -> Vec<f32> {
    let fixed = |size: TrackSize| match size {
        // Percentages of an unknown size act like `auto`.
        TrackSize::Size(size) if size.is_relative() => size.resolve(space?),
        TrackSize::Size(size) => size.px(),
        TrackSize::Fr(_) => None,
    };
    let share = |track: &Track| match track.max {
        TrackSize::Fr(share) => Some(share),
        TrackSize::Size(_) => None,
    };
    let mut sizes: Vec<f32> = tracks
        .iter()
        .map(|track| fixed(track.min).unwrap_or(0.0).max(0.0))
        .collect();
    // How far each track wants to grow.
    let mut limits: Vec<f32> = tracks
        .iter()
        .map(|track| fixed(track.max).unwrap_or(0.0).max(0.0))
        .collect();

    // Items over few tracks first, so that wide ones only add what is missing.
    demands.sort_by_key(|demand| demand.range.count);
    for demand in demands.iter() {
        let range = demand.range.start..demand.range.end().min(tracks.len());
        if range.is_empty() {
            continue;
        }
        let gaps = gap * (range.len() - 1) as f32;
        let flexible = tracks[range.clone()].iter().any(|t| share(t).is_some());
        let grow = |sizes: &mut [f32], wanted: f32, open: &dyn Fn(&Track) -> bool| {
            let missing = wanted - gaps - sizes[range.clone()].iter().sum::<f32>();
            let count = tracks[range.clone()].iter().filter(|t| open(t)).count();
            if missing > 0.0 && count > 0 {
                for at in range.clone().filter(|at| open(&tracks[*at])) {
                    sizes[at] += missing / count as f32;
                }
            }
        };
        let wants_max = |size| matches!(size, TrackSize::Size(Size::MaxContent));
        grow(&mut sizes, demand.min, &|track| {
            fixed(track.min).is_none() && (!flexible || share(track).is_some())
        });
        grow(&mut sizes, demand.max, &|track| wants_max(track.min));
        grow(&mut limits, demand.min, &|track| {
            !flexible && fixed(track.max).is_none()
        });
        grow(&mut limits, demand.max, &|track| {
            !flexible && (is_auto(track.max) || wants_max(track.max))
        });
    }
    for (limit, size) in limits.iter_mut().zip(&sizes) {
        *limit = limit.max(*size);
    }

    let gaps = gap * tracks.len().saturating_sub(1) as f32;
    let shares = || tracks.iter().filter_map(share);
    let Some(space) = space else {
        // The biggest item decides how much one share is worth.
        let mut unit = 0.0f32;
        for demand in demands.iter().filter(|demand| demand.range.count == 1) {
            if let Some(share) = tracks.get(demand.range.start).and_then(share) {
                unit = unit.max(demand.max / share.max(1.0));
            }
        }
        for (at, track) in tracks.iter().enumerate() {
            sizes[at] = share(track).map_or(limits[at], |share| sizes[at].max(unit * share));
        }
        return sizes;
    };

    let free = |sizes: &[f32]| space - gaps - sizes.iter().sum::<f32>();
    // Grow all tracks equally until each one reaches its limit.
    let mut open: Vec<usize> = (0..tracks.len())
        .filter(|at| limits[*at] > sizes[*at])
        .collect();
    open.sort_by(|a, b| (limits[*a] - sizes[*a]).total_cmp(&(limits[*b] - sizes[*b])));
    let mut left = free(&sizes).max(0.0);
    let count = open.len();
    for (done, at) in open.into_iter().enumerate() {
        let part = (left / (count - done) as f32).min(limits[at] - sizes[at]);
        sizes[at] += part;
        left -= part;
    }

    if shares().next().is_some() {
        // Tracks whose content is bigger than their share keep that size.
        let mut keeps: Vec<bool> = tracks.iter().map(|track| share(track).is_none()).collect();
        for _ in 0..32 {
            let kept = |at: &usize| keeps[*at];
            let used: f32 = (0..tracks.len()).filter(kept).map(|at| sizes[at]).sum();
            let total: f32 = (0..tracks.len())
                .filter(|at| !keeps[*at])
                .filter_map(|at| share(&tracks[at]))
                .sum();
            let unit = (space - gaps - used).max(0.0) / total.max(1.0);
            let mut changed = false;
            for (at, track) in tracks.iter().enumerate() {
                if !keeps[at] && share(track).unwrap_or(0.0) * unit < sizes[at] {
                    keeps[at] = true;
                    changed = true;
                }
            }
            if !changed {
                for (at, track) in tracks.iter().enumerate().filter(|(at, _)| !keeps[*at]) {
                    sizes[at] = share(track).unwrap_or(0.0) * unit;
                }
                break;
            }
        }
    } else if stretch {
        let count = tracks.iter().filter(|track| is_auto(track.max)).count();
        let part = free(&sizes).max(0.0) / count.max(1) as f32;
        for (at, _) in tracks.iter().enumerate().filter(|(_, t)| is_auto(t.max)) {
            sizes[at] += part;
        }
    }
    sizes
}

/// Start of every track, and the end of the last one.
fn starts(sizes: &[f32], justify: Justify, space: Option<f32>, gap: f32) -> (Vec<f32>, f32) {
    let used = sizes.iter().sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32;
    let free = space.map_or(0.0, |space| space - used);
    let (mut at, between) = distribute(justify, free, sizes.len());
    let starts = sizes
        .iter()
        .map(|size| {
            let start = at;
            at += size + gap + between;
            start
        })
        .collect();
    (starts, used)
}

struct Plan<'a> {
    items: Vec<Elem<'a>>,
    /// Columns and rows of each item.
    places: Vec<[Range; 2]>,
    columns: Vec<Track>,
    rows: Vec<Track>,
}

impl<'a> Flow<'a> {
    fn plan(&mut self, rare: &Rare, items: Vec<Elem<'a>>, width: Option<f32>) -> Plan<'a> {
        let named = |side: fn(&Area) -> (u16, u16)| {
            let ends = rare.areas.iter().map(|area| usize::from(side(area).1));
            ends.max().unwrap_or(0)
        };
        let gap = match width {
            Some(width) => rare.column_gap.resolve(width),
            None => rare.column_gap.px(),
        };
        let gap = gap.unwrap_or(0.0);
        let side_x = |area: &Area| area.columns;
        let side_y = |area: &Area| area.rows;
        let auto = &rare.auto_columns;
        let mut columns = all_tracks(&rare.columns, auto, width, gap, named(side_x));
        let auto = &rare.auto_rows;
        let mut rows = all_tracks(&rare.rows, auto, self.cx.height, 0.0, named(side_y));
        let wanted: Vec<_> = items
            .iter()
            .map(|item| {
                let own = item.style.rare();
                let x = find_lines(
                    &own.column,
                    &rare.areas,
                    &rare.columns.names,
                    side_x,
                    columns.len(),
                );
                let y = find_lines(&own.row, &rare.areas, &rare.rows.names, side_y, rows.len());
                if rare.flow_column { [y, x] } else { [x, y] }
            })
            .collect();
        let explicit = if rare.flow_column {
            rows.len()
        } else {
            columns.len()
        };
        let mut places = place(&wanted, explicit);
        if rare.flow_column {
            places.iter_mut().for_each(|place| place.reverse());
        }
        let end = |axis: usize| places.iter().map(|place| place[axis].end()).max();
        let (last_column, last_row) = (end(0).unwrap_or(0), end(1).unwrap_or(0));
        for at in columns.len()..last_column {
            columns.push(auto_track(&rare.auto_columns, at));
        }
        for at in rows.len()..last_row {
            rows.push(auto_track(&rare.auto_rows, at));
        }
        if rare.columns.fit && rare.columns.repeat_at == rare.columns.list.len() {
            columns.truncate(last_column.max(rare.columns.list.len()).max(1));
        }
        Plan {
            items,
            places,
            columns,
            rows,
        }
    }

    fn column_demands(&mut self, plan: &Plan<'a>) -> Vec<Demand> {
        let pairs = plan.items.iter().zip(&plan.places);
        pairs
            .map(|(item, place)| {
                let margin = across(margins(item.style, 0.0));
                let widths = self.outer_widths(*item).add(margin);
                let style = item.style;
                let open = style.width == Size::Auto
                    && style.min_width == Size::Auto
                    && self.picture(*item).is_none();
                // What scrolls or hides its content can always get smaller.
                let min = if open && item.overflow_x() > Overflow::Clip {
                    margin + across(sides(style, 0.0))
                } else {
                    widths.min
                };
                Demand {
                    range: place[0],
                    min: min.min(widths.max),
                    max: widths.max,
                }
            })
            .collect()
    }

    /// Content widths of a grid, without its edges.
    pub fn grid_widths(&mut self, elem: Elem<'a>) -> Widths {
        let rare = elem.style.rare();
        let mut items = self.items(elem);
        items.retain(|item| !item.style.is_absolute());
        let plan = self.plan(rare, items, None);
        let gap = rare.column_gap.px().unwrap_or(0.0);
        let gaps = gap * plan.columns.len().saturating_sub(1) as f32;
        let mut demands = self.column_demands(&plan);
        let max = size_tracks(&plan.columns, &mut demands, None, gap, false);
        for demand in &mut demands {
            demand.max = demand.min;
        }
        let min = size_tracks(&plan.columns, &mut demands, Some(0.0), gap, false);
        let min = min.iter().sum::<f32>() + gaps;
        Widths {
            min,
            max: (max.iter().sum::<f32>() + gaps).max(min),
        }
    }

    /// Lays out the content of a grid.
    pub fn grid(&mut self, elem: Elem<'a>) {
        let rare = elem.style.rare();
        let rtl = elem.style.rtl;
        let mut items = self.items(elem);
        let first = self.waiting.len();
        self.split_absolute(&mut items);
        let absolute = first..self.waiting.len();
        let (left, top, width, height) = (self.cx.left, self.cx.y, self.cx.width, self.cx.height);
        let (gap_x, gap_y) = self.gaps(elem.style);
        let plan = self.plan(rare, items, Some(width));

        let mut demands = self.column_demands(&plan);
        let stretch = rare.justify_content == Justify::Normal;
        let columns = size_tracks(&plan.columns, &mut demands, Some(width), gap_x, stretch);
        let (xs, _) = starts(&columns, rare.justify_content, Some(width), gap_x);
        let area = |starts: &[f32], sizes: &[f32], range: Range| {
            let last = range.end().min(sizes.len()) - 1;
            (
                starts[range.start],
                starts[last] + sizes[last] - starts[range.start],
            )
        };

        // Percentages of an item refer to its area. The height of rows is not known yet.
        self.cx.height = None;
        let attempt = self.attempt();
        let mut placed = Vec::with_capacity(plan.items.len());
        let mut demands = Vec::with_capacity(plan.items.len());
        // Place, width and room of every item, to lay it out again.
        let mut spots = Vec::with_capacity(plan.items.len());
        for (item, place) in plan.items.iter().zip(&plan.places) {
            let (x, room) = area(&xs, &columns, place[0]);
            self.cx.width = room;
            let style = item.style;
            let margin = margins(style, room);
            let align = style.rare().justify_self.unwrap_or(rare.justify_items);
            let autos = ends(style.margin, rtl);
            let offset = |free: f32| align_offset(align, autos.0, autos.1, free);
            let free = room - across(margin);
            let item_width = self.item_width(*item, free, offset(0.0).is_some());
            let free = free - item_width;
            let shift = offset(free).unwrap_or(0.0);
            let x = left
                + margin.left
                + if rtl {
                    width - x - room + free - shift
                } else {
                    x + shift
                };
            let done = self.boxed(*item, x, 0.0, item_width, None);
            let outer = done.rect.height + along(margin);
            let open = style.height == Size::Auto
                && style.min_height == Size::Auto
                && self.picture(*item).is_none();
            let min = if open && item.overflow_y() > Overflow::Clip {
                along(margin) + along(sides(style, room))
            } else {
                outer
            };
            demands.push(Demand {
                range: place[1],
                min,
                max: outer,
            });
            placed.push((done, margin));
            spots.push((x, item_width, room));
        }
        self.cx.width = width;

        let stretch = rare.align_content == Justify::Normal;
        let mut space = height;
        let mut rows = size_tracks(&plan.rows, &mut demands, space, gap_y, stretch);
        let used = |rows: &[f32]| starts(rows, Justify::Start, None, gap_y).1;
        if space.is_none() && used(&rows) < self.cx.min_height {
            space = Some(self.cx.min_height);
            rows = size_tracks(&plan.rows, &mut demands, space, gap_y, stretch);
        }
        let (ys, end) = starts(&rows, rare.align_content, space, gap_y);
        let align_of = |style: &Style| style.rare().align_self.unwrap_or(rare.align_items);
        // The height of an item that fills its rows, if its content has to follow.
        let mut heights = vec![None; placed.len()];
        for (at, (done, margin)) in placed.iter().enumerate() {
            let style = done.elem.style;
            let (start, end) = (style.margin.top, style.margin.bottom);
            let fills = align_offset(align_of(style), start, end, 0.0).is_none()
                && style.height == Size::Auto
                && !self.is_rigid(done.elem);
            let height = area(&ys, &rows, plan.places[at][1]).1 - along(*margin);
            let height = self.limited(style, height.max(0.0));
            let more = height - done.rect.height;
            if fills && (more < -0.5 || more > 0.5 && self.uses_height(done.elem)) {
                heights[at] = Some(height);
            }
        }
        if heights.iter().any(Option::is_some) && self.undo(&attempt) {
            for (at, (x, item_width, room)) in spots.into_iter().enumerate() {
                self.cx.width = room;
                placed[at].0 = self.boxed(plan.items[at], x, 0.0, item_width, heights[at]);
            }
            self.cx.width = width;
        }
        for ((done, margin), place) in placed.iter_mut().zip(&plan.places) {
            let (y, room) = area(&ys, &rows, place[1]);
            let style = done.elem.style;
            let align = align_of(style);
            let free = room - done.rect.height - along(*margin);
            let down = align_offset(align, style.margin.top, style.margin.bottom, free);
            self.move_box(done, 0.0, top + y + margin.top + down.unwrap_or(0.0));
            if down.is_none() && style.height == Size::Auto && !self.is_rigid(done.elem) {
                self.stretch_item(done, room - along(*margin));
            }
            if let Some(baseline) = done.baseline {
                self.cx.baseline.get_or_insert(done.rect.y + baseline);
            }
        }
        self.cx.last_baseline = self.cx.baseline;
        self.cx.y = top + space.unwrap_or(end).max(end);
        let area = Rect {
            x: left,
            y: top,
            width,
            height: self.cx.y - top,
        };
        self.align_absolute(absolute, area, |style: &Style| {
            let own = style.rare().justify_self.unwrap_or(rare.justify_items);
            let x = share(own);
            (if rtl { 1.0 - x } else { x }, share(align_of(style)))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FR: Track = Track {
        min: TrackSize::Size(Size::Auto),
        max: TrackSize::Fr(1.0),
    };

    fn px(size: f32) -> Track {
        Track {
            min: TrackSize::Size(Size::Px(size)),
            max: TrackSize::Size(Size::Px(size)),
        }
    }

    fn demand(start: usize, count: usize, min: f32, max: f32) -> Demand {
        Demand {
            range: Range { start, count },
            min,
            max,
        }
    }

    #[test]
    fn sizes_tracks() {
        let size = |tracks: &[Track], demands: &[Demand], space| {
            size_tracks(tracks, &mut demands.to_vec(), space, 10.0, true)
        };
        assert_eq!(
            size(&[px(50.0), FR, FR], &[], Some(270.0)),
            [50.0, 100.0, 100.0]
        );
        // Content that does not fit takes space from the other shares.
        let big = [demand(0, 1, 150.0, 200.0)];
        assert_eq!(size(&[FR, FR], &big, Some(210.0)), [150.0, 50.0]);
        let auto = [demand(0, 1, 10.0, 50.0), demand(1, 1, 10.0, 90.0)];
        assert_eq!(size(&[Track::AUTO; 2], &auto, Some(110.0)), [50.0, 50.0]);
        assert_eq!(size(&[Track::AUTO; 2], &auto, Some(130.0)), [50.0, 70.0]);
        assert_eq!(size(&[Track::AUTO; 2], &auto, Some(170.0)), [60.0, 100.0]);
        assert_eq!(size(&[Track::AUTO; 2], &auto, None), [50.0, 90.0]);
        let wide = [demand(0, 2, 110.0, 110.0)];
        assert_eq!(size(&[Track::AUTO; 2], &wide, None), [50.0, 50.0]);
        assert_eq!(size(&[], &[], Some(100.0)), []);
    }

    #[test]
    fn places_automatically() {
        let auto = (None, 1);
        let at = |start| (Some(start), 1);
        let place = |items: &[[(Option<usize>, usize); 2]]| -> Vec<(usize, usize)> {
            let places = place(items, 2).into_iter();
            places.map(|[x, y]| (x.start, y.start)).collect()
        };
        assert_eq!(place(&[[auto, auto]; 3]), [(0, 0), (1, 0), (0, 1)]);
        assert_eq!(
            place(&[[at(0), at(0)], [auto, auto], [auto, auto]]),
            [(0, 0), (1, 0), (0, 1)]
        );
        assert_eq!(place(&[[at(1), auto], [at(0), auto]]), [(1, 0), (0, 1)]);
        assert_eq!(place(&[[auto, auto], [(None, 2), auto]]), [(0, 0), (0, 1)]);
        assert_eq!(place(&[[auto, at(0)], [auto, at(0)]]), [(0, 0), (1, 0)]);
    }
}
