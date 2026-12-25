//! Values of the grid properties.

use crate::parser::{find, split};
use crate::value::{Size, Units, length, number};

/// Grid lines and spans are cut to this, so a page cannot ask for a huge grid.
pub const MAX_LINES: i32 = 1000;

/// Smallest or largest size of a grid row or column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrackSize {
    Size(Size),
    /// Share of the free space.
    Fr(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track {
    pub min: TrackSize,
    pub max: TrackSize,
}

impl Track {
    pub const AUTO: Self = Self::both(TrackSize::Size(Size::Auto));

    const fn both(size: TrackSize) -> Self {
        Self {
            min: size,
            max: size,
        }
    }
}

/// `grid-template-columns` or `grid-template-rows`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracks {
    pub list: Vec<Track>,
    /// Tracks of `repeat(auto-fill, ...)` and where they go in `list`.
    pub repeat: Vec<Track>,
    pub repeat_at: usize,
    /// `auto-fit`: repeated tracks without items disappear.
    pub fit: bool,
    /// Names of lines, counted from 0. Those after repeated tracks are counted from the end,
    /// where -1 is the last line.
    pub names: Vec<(Box<str>, i32)>,
}

/// One end of `grid-row` or `grid-column`.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Line {
    #[default]
    Auto,
    /// Counted from 1, or from the end when negative.
    At(i32),
    Span(i32),
    Area(Box<str>),
}

/// A named area. Rows and columns are counted from 0; the end is not included.
#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub name: Box<str>,
    pub rows: (u16, u16),
    pub columns: (u16, u16),
}

/// Names of lines beyond this are ignored.
const MAX_NAMES: usize = 512;

/// Splits on spaces outside brackets. Line names such as `[start]` are words too.
fn values(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let end = match rest.strip_prefix('[') {
            Some(names) => names.find(']').map_or(rest.len(), |end| end + 2),
            None => find(rest, b" \t\r\n["),
        };
        out.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    out
}

fn track_size(text: &str, units: Units) -> Option<TrackSize> {
    Some(match text.trim() {
        "auto" => TrackSize::Size(Size::Auto),
        "min-content" => TrackSize::Size(Size::MinContent),
        "max-content" => TrackSize::Size(Size::MaxContent),
        text => match text.strip_suffix("fr") {
            Some(share) => TrackSize::Fr(number(share)?.clamp(0.0, 10_000.0)),
            None => TrackSize::Size(length(text, units)?),
        },
    })
}

fn track(text: &str, units: Units) -> Option<Track> {
    let inside = |name: &str| text.strip_prefix(name)?.strip_suffix(')');
    if let Some(args) = inside("minmax(") {
        let [min, max] = split(args, b',')[..] else {
            return None;
        };
        return Some(Track {
            min: track_size(min, units)?,
            max: track_size(max, units)?,
        });
    }
    if let Some(limit) = inside("fit-content(") {
        return Some(Track {
            min: TrackSize::Size(Size::Auto),
            max: TrackSize::Size(length(limit, units)?),
        });
    }
    let size = track_size(text, units)?;
    // "1fr" never gets smaller than its content.
    Some(match size {
        TrackSize::Fr(_) => Track {
            min: TrackSize::Size(Size::Auto),
            max: size,
        },
        _ => Track::both(size),
    })
}

/// A plain list of tracks, as in `grid-auto-rows`.
pub(crate) fn track_list(text: &str, units: Units) -> Option<Vec<Track>> {
    values(text)
        .into_iter()
        .filter(|word| !word.starts_with('['))
        .take(MAX_LINES as usize)
        .map(|word| track(word, units))
        .collect()
}

impl Tracks {
    fn add_names(&mut self, word: &str) {
        let at = self.list.len() as i32;
        let names = word.trim_matches(['[', ']']).split_ascii_whitespace();
        let room = MAX_NAMES.saturating_sub(self.names.len());
        self.names
            .extend(names.take(room).map(|name| (name.into(), at)));
    }

    pub(crate) fn parse(text: &str, units: Units) -> Option<Self> {
        let mut out = Self::default();
        if text == "none" || text == "subgrid" {
            return Some(out);
        }
        // Names from here on lie behind the repeated tracks.
        let mut behind = usize::MAX;
        for word in values(text) {
            if word.starts_with('[') {
                out.add_names(word);
                continue;
            }
            let repeated = word
                .strip_prefix("repeat(")
                .and_then(|word| word.strip_suffix(')'));
            let Some(args) = repeated else {
                out.list.push(track(word, units)?);
                continue;
            };
            let (count, inner) = args.split_once(',')?;
            let tracks = track_list(inner, units)?;
            match count.trim() {
                "auto-fill" | "auto-fit" => {
                    out.repeat = tracks;
                    out.repeat_at = out.list.len();
                    out.fit = count.trim() == "auto-fit";
                    behind = out.names.len();
                }
                count => {
                    let count = number(count)?.clamp(1.0, MAX_LINES as f32) as usize;
                    if inner.contains('[') {
                        for _ in 0..count {
                            if out.list.len() >= MAX_LINES as usize {
                                break;
                            }
                            for word in values(inner) {
                                match word.starts_with('[') {
                                    true => out.add_names(word),
                                    false => out.list.push(track(word, units)?),
                                }
                            }
                        }
                        continue;
                    }
                    let room = (MAX_LINES as usize).saturating_sub(out.list.len());
                    let all = tracks.iter().cycle().take(count * tracks.len()).take(room);
                    out.list.extend(all);
                }
            }
        }
        out.list.truncate(MAX_LINES as usize);
        out.repeat_at = out.repeat_at.min(out.list.len());
        let last = out.list.len() as i32;
        for (_, at) in out.names.iter_mut().skip(behind) {
            *at -= last + 1;
        }
        Some(out)
    }
}

impl Line {
    pub(crate) fn parse(text: &str) -> Self {
        let limit = |n: f32| (n as i32).clamp(-MAX_LINES, MAX_LINES);
        let mut words = text.split_ascii_whitespace();
        match (words.next(), words.next()) {
            (None | Some("auto"), _) => Self::Auto,
            (Some("span"), count) => {
                Self::Span(limit(count.and_then(number).unwrap_or(1.0)).max(1))
            }
            (Some(first), _) => match number(first) {
                Some(0.0) => Self::Auto,
                Some(line) => Self::At(limit(line)),
                None => Self::Area(first.into()),
            },
        }
    }

    /// `start / end`. A missing end repeats an area name.
    pub(crate) fn pair(text: &str) -> [Self; 2] {
        let (start, end) = text.split_once('/').unwrap_or((text, ""));
        let start = Self::parse(start);
        let end = match (&start, end.trim()) {
            (Self::Area(_), "") => start.clone(),
            (_, end) => Self::parse(end),
        };
        [start, end]
    }
}

/// Reads the strings of `grid-template-areas`.
pub(crate) fn areas(text: &str) -> Vec<Area> {
    let mut found: Vec<Area> = Vec::new();
    let rows = text.split(['"', '\'']).skip(1).step_by(2);
    for (row, line) in rows.take(MAX_LINES as usize).enumerate() {
        let names = line.split_ascii_whitespace().take(MAX_LINES as usize);
        for (column, name) in names.enumerate() {
            if name.starts_with('.') {
                continue;
            }
            let (row, column) = (row as u16, column as u16);
            // Few areas are used in practice, and the limit keeps hostile lists cheap.
            match found.iter().position(|area| &*area.name == name) {
                Some(at) => {
                    let area = &mut found[at];
                    area.rows.1 = area.rows.1.max(row + 1);
                    area.columns.0 = area.columns.0.min(column);
                    area.columns.1 = area.columns.1.max(column + 1);
                }
                None if found.len() < 256 => found.push(Area {
                    name: name.into(),
                    rows: (row, row + 1),
                    columns: (column, column + 1),
                }),
                None => {}
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Viewport;

    const UNITS: Units = Units {
        em: 10.0,
        rem: 10.0,
        viewport: Viewport {
            width: 100.0,
            height: 100.0,
        },
    };

    #[test]
    fn parses_tracks() {
        let tracks = |text| Tracks::parse(text, UNITS);
        let found = tracks("[a] 2em repeat(2, 1fr 50%) minmax(0, 1fr)").unwrap();
        assert_eq!(found.list.len(), 6);
        assert_eq!(found.list[0].max, TrackSize::Size(Size::Px(20.0)));
        assert_eq!(found.list[5].min, TrackSize::Size(Size::Px(0.0)));
        let found = tracks("10px repeat(auto-fill, minmax(5em, 1fr))").unwrap();
        assert_eq!((found.repeat.len(), found.repeat_at), (1, 1));
        assert_eq!(tracks("repeat(99999999, 1px)").unwrap().list.len(), 1000);
        assert_eq!(tracks("1px nope"), None);
        let names = |text| {
            let names = tracks(text).unwrap().names;
            names
                .iter()
                .map(|(name, at)| format!("{name}{at}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("[a b]1px repeat(2,[c] 1fr)[d]"),
            ["a0", "b0", "c1", "c2", "d3"]
        );
        assert_eq!(
            names("[a] 1px repeat(auto-fill, 9px) [b] 1px [c]"),
            ["a0", "b-2", "c-1"]
        );
        assert!(tracks("repeat(9999999,[x] 1px)").unwrap().names.len() <= MAX_NAMES);
        assert_eq!(tracks("repeat("), None);
    }

    #[test]
    fn parses_lines_and_areas() {
        assert_eq!(Line::pair("2 / span 3"), [Line::At(2), Line::Span(3)]);
        assert_eq!(Line::pair("-1"), [Line::At(-1), Line::Auto]);
        assert_eq!(
            Line::pair("99999999999 / x"),
            [Line::At(1000), Line::Area("x".into())]
        );
        let found = areas("'a a .' 'b c c'");
        assert_eq!(found.len(), 3);
        assert_eq!((found[2].rows, found[2].columns), ((1, 2), (1, 3)));
    }
}
