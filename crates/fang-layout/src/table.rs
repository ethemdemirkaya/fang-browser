//! Tables: finding the cells, sizing columns and rows, and placing everything.

use crate::Rect;
use crate::flow::{Context, Elem, Flow, Placed, across, along, margins, sides};
use crate::measure::{Widths, border_box};
use fang_css::{Display, Edges, Size, Style, VerticalAlign};
use fang_dom::NodeId;

/// Cells beyond this column are not shown. HTML has the same limit for `colspan`.
const MAX_COLUMNS: usize = 1000;
const MAX_ROW_SPAN: usize = 65_534;
/// Limit for the width of a table that asks for more than all of the space.
const HUGE: f32 = 100_000.0;

struct Cell<'a> {
    elem: Elem<'a>,
    row: usize,
    rows: usize,
    column: usize,
    columns: usize,
}

impl Cell<'_> {
    fn last_row(&self) -> usize {
        self.row + self.rows - 1
    }
}

/// A row and its group, and the cells if no element is the row.
type Row<'a> = (Option<Elem<'a>>, Option<Elem<'a>>, Vec<Elem<'a>>);

#[derive(Default)]
struct Grid<'a> {
    cells: Vec<Cell<'a>>,
    /// The rows and the group that each one belongs to.
    rows: Vec<(Option<Elem<'a>>, Option<Elem<'a>>)>,
    captions: Vec<Elem<'a>>,
    /// What is inside the table, but placed by `position`.
    absolute: Vec<Elem<'a>>,
    /// `<col>` elements by column.
    cols: Vec<Elem<'a>>,
    columns: Vec<Column>,
    gaps: Gaps,
}

/// What the cells of one column ask for.
#[derive(Clone, Copy, Debug, Default)]
struct Column {
    /// A cell starts here. Columns that are only spanned take no space.
    used: bool,
    min: f32,
    max: f32,
    /// Some cell set a width in pixels.
    fixed: bool,
    percent: f32,
}

/// Space between cells. Collapsed borders overlap, so there the space is negative.
#[derive(Clone, Copy, Debug, Default)]
struct Gaps {
    x: f32,
    y: f32,
    /// Between the outer cells and the content edge of the table.
    edge: Edges4,
}

type Edges4 = (f32, f32, f32, f32);

fn is_row(display: Display) -> bool {
    display == Display::TableRow
}

fn is_group(display: Display) -> bool {
    matches!(
        display,
        Display::TableBody | Display::TableHeader | Display::TableFooter
    )
}

/// Adds `amount` to the columns, in proportion to their weights.
fn spread(
    columns: &mut [Column],
    amount: f32,
    weight: fn(&Column) -> f32,
    add: fn(&mut Column, f32),
) {
    if amount <= 0.0 {
        return;
    }
    let used = columns.iter().filter(|column| column.used).count();
    if used == 0 {
        if let Some(first) = columns.first_mut() {
            first.used = true;
            add(first, amount);
        }
        return;
    }
    let total: f32 = columns.iter().filter(|c| c.used).map(weight).sum();
    for column in columns.iter_mut().filter(|column| column.used) {
        let part = if total > 0.0 {
            weight(column) / total
        } else {
            1.0 / used as f32
        };
        add(column, amount * part);
    }
}

impl<'a> Flow<'a> {
    fn span_count(&self, id: NodeId, name: &str) -> usize {
        self.doc
            .element(id)
            .and_then(|element| element.attr(name)?.trim().parse().ok())
            .unwrap_or(1)
    }

    /// Sorts the parts of a table into rows and columns.
    fn grid_of(&mut self, table: Elem<'a>) -> Grid<'a> {
        let mut grid = Grid::default();
        let mut groups: [Vec<Row<'a>>; 3] = Default::default();
        // Whether the last thing was a cell without a row. All of these in a run share one.
        let mut run = false;
        for kid in self.parts(table) {
            let display = kid.style.display;
            match display {
                _ if kid.style.is_absolute() => {
                    // It can already be in the cell for what is no part of the table.
                    if self.styles.cell(table.id).is_none() {
                        grid.absolute.push(kid);
                    }
                    continue;
                }
                Display::TableCaption => grid.captions.push(kid),
                Display::TableColumn => self.add_cols(kid, &mut grid),
                Display::TableColumnGroup => {
                    let inner = self.kids(kid);
                    let cols = inner
                        .iter()
                        .filter(|c| c.style.display == Display::TableColumn);
                    let before = grid.cols.len();
                    cols.for_each(|col| self.add_cols(*col, &mut grid));
                    if grid.cols.len() == before {
                        self.add_cols(kid, &mut grid);
                    }
                }
                _ if is_group(display) => {
                    let place = match display {
                        Display::TableHeader => 0,
                        Display::TableBody => 1,
                        _ => 2,
                    };
                    let rows = &mut groups[place];
                    let mut run = false;
                    for row in self.kids(kid) {
                        if row.style.is_absolute() {
                            grid.absolute.push(row);
                        }
                        self.add_row(rows, row, Some(kid), &mut run);
                    }
                }
                _ => {
                    self.add_row(&mut groups[1], kid, None, &mut run);
                    continue;
                }
            }
            run = false;
        }

        // First free row of every column, because of cells that span rows.
        let mut free: Vec<usize> = Vec::new();
        let mut row = 0;
        for group in groups {
            let end = row + group.len();
            for (elem, parent, loose) in group {
                let cells = elem.map_or(loose, |elem| self.kids(elem));
                let mut column = 0;
                for cell in cells {
                    if self.is_blank(cell) {
                        if cell.style.is_absolute() {
                            grid.absolute.push(cell);
                        }
                        continue;
                    }
                    while free.get(column).is_some_and(|free| *free > row) {
                        column += 1;
                    }
                    if column >= MAX_COLUMNS {
                        break;
                    }
                    let columns = self.span_count(cell.id, "colspan");
                    let columns = columns.clamp(1, MAX_COLUMNS - column);
                    let rows = match self.span_count(cell.id, "rowspan") {
                        0 => MAX_ROW_SPAN,
                        rows => rows.min(MAX_ROW_SPAN),
                    };
                    let rows = rows.min(end - row);
                    if free.len() < column + columns {
                        free.resize(column + columns, 0);
                    }
                    free[column..column + columns].fill(row + rows);
                    grid.cells.push(Cell {
                        elem: cell,
                        row,
                        rows,
                        column,
                        columns,
                    });
                    column += columns;
                }
                grid.rows.push((elem, parent));
                row += 1;
            }
        }
        grid.columns = vec![Column::default(); free.len()];
        for cell in &grid.cells {
            grid.columns[cell.column].used = true;
        }
        grid.gaps = gaps(table.style, &grid.cells);
        self.measure_columns(table, &mut grid);
        grid
    }

    /// Adds a row, or a cell that has none.
    fn add_row(
        &self,
        rows: &mut Vec<Row<'a>>,
        kid: Elem<'a>,
        group: Option<Elem<'a>>,
        run: &mut bool,
    ) {
        if is_row(kid.style.display) {
            *run = false;
            rows.push((Some(kid), group, Vec::new()));
        } else if !self.is_blank(kid) {
            match rows.last_mut().filter(|_| *run) {
                Some((_, _, cells)) => cells.push(kid),
                None => rows.push((None, group, vec![kid])),
            }
            *run = true;
        }
    }

    /// White space between the parts of a table is not a cell.
    pub fn is_blank(&self, elem: Elem<'a>) -> bool {
        elem.style.is_absolute()
            || elem.is_text()
                && elem
                    .text
                    .is_none_or(|(text, _)| text.bytes().all(|byte| byte.is_ascii_whitespace()))
    }

    fn add_cols(&self, col: Elem<'a>, grid: &mut Grid<'a>) {
        let room = MAX_COLUMNS - grid.cols.len();
        let count = self
            .span_count(col.id, "span")
            .clamp(1, MAX_COLUMNS)
            .min(room);
        grid.cols.extend(std::iter::repeat_n(col, count));
    }

    fn measure_columns(&mut self, table: Elem<'a>, grid: &mut Grid<'a>) {
        // In a fixed table only the first row decides.
        let fixed = table.style.table_fixed && table.style.width != Size::Auto;
        let apply = |columns: &mut [Column], style: &Style, widths: Widths, gap: f32| {
            let used = columns.iter().filter(|column| column.used).count();
            let gaps = gap * used.saturating_sub(1) as f32;
            let sides = across(sides(style, 0.0));
            let width = style.width.px().map(|px| border_box(style, px, sides));
            let mut min = widths.min;
            if let Some(px) = style.min_width.px() {
                min = min.max(border_box(style, px, sides));
            }
            let max = width.unwrap_or(widths.max).max(min);
            let percent = match style.width {
                Size::Percent(part) | Size::Calc(_, part) => part.clamp(0.0, 1.0),
                _ => 0.0,
            };
            if let [column] = columns {
                column.used = true;
                column.min = column.min.max(min);
                // A width in pixels is stronger than what other cells would like.
                column.max = match (width.is_some(), column.fixed) {
                    (true, false) => max,
                    (false, true) => column.max,
                    _ => column.max.max(max),
                };
                column.max = column.max.max(column.min);
                column.fixed |= width.is_some();
                column.percent = column.percent.max(percent);
                return;
            }
            let sum = |of: fn(&Column) -> f32| columns.iter().map(of).sum::<f32>();
            let (mins, maxs) = (sum(|c| c.min), sum(|c| c.max));
            let percents = sum(|c| c.percent);
            let open = columns
                .iter()
                .any(|c| c.used && !c.fixed && c.percent == 0.0);
            // Columns without a width of their own grow first.
            let weight = if open {
                |c: &Column| {
                    if c.fixed || c.percent > 0.0 {
                        0.0
                    } else {
                        c.max
                    }
                }
            } else {
                |c: &Column| c.max
            };
            spread(columns, max - gaps - maxs, weight, |c, part| c.max += part);
            spread(columns, min - gaps - mins, weight, |c, part| c.min += part);
            if percents < percent {
                let weight = |c: &Column| if c.percent > 0.0 { 0.0 } else { c.max.max(1.0) };
                if columns.iter().any(|c| c.used && c.percent == 0.0) {
                    spread(columns, percent - percents, weight, |c, part| {
                        c.percent += part;
                    });
                }
            }
            for column in columns {
                column.max = column.max.max(column.min);
            }
        };

        let count = grid.columns.len();
        for (column, col) in grid.cols.iter().enumerate().take(count) {
            apply(
                &mut grid.columns[column..=column],
                col.style,
                Widths::default(),
                0.0,
            );
        }
        // Cells over fewer columns first, so that wide ones only add what is missing.
        let mut order: Vec<usize> = (0..grid.cells.len())
            .filter(|at| !fixed || grid.cells[*at].row == 0)
            .collect();
        order.sort_by_key(|at| grid.cells[*at].columns);
        for at in order {
            let cell = &grid.cells[at];
            let widths = if fixed {
                Widths::default()
            } else {
                self.content_widths(cell.elem)
            };
            let columns = &mut grid.columns[cell.column..cell.column + cell.columns];
            apply(columns, cell.elem.style, widths, grid.gaps.x);
        }
    }

    /// Widths of the whole table including its edges.
    pub fn table_widths(&mut self, table: Elem<'a>) -> Widths {
        let grid = self.grid_of(table);
        let extra = across(sides(table.style, 0.0)) + grid.space_across();
        let sum = |of: fn(&Column) -> f32| grid.columns.iter().map(of).sum::<f32>();
        let min = sum(|column| column.min);
        let mut max = sum(|column| column.max);
        // Percentages ask for a table that is wide enough to make them true.
        let percents = sum(|column| column.percent).min(1.0);
        if percents > 0.0 {
            let rest = sum(|c| if c.percent > 0.0 { 0.0 } else { c.max });
            for column in grid.columns.iter().filter(|column| column.percent > 0.0) {
                max = max.max(column.max / column.percent);
            }
            if rest > 0.0 {
                max = max.max(rest / (1.0 - percents).max(0.001));
            }
            max = max.min(HUGE).max(min);
        }
        let mut widths = Widths { min, max }.add(extra);
        for caption in &grid.captions {
            let margin = across(margins(caption.style, 0.0));
            let caption = self.outer_widths(*caption).add(margin);
            widths.min = widths.min.max(caption.min);
            widths.max = widths.max.max(caption.min);
        }
        widths
    }

    /// Lays out a table with its border box at the given place and width.
    pub fn table(
        &mut self,
        table: Elem<'a>,
        x: f32,
        y: f32,
        width: f32,
        height: Option<f32>,
    ) -> Placed<'a> {
        let from = self.mark();
        let grid = self.grid_of(table);
        let style = table.style;
        let mut edges = sides(style, self.cx.width);
        if style.border_collapse {
            // Collapsed tables have no padding.
            edges = style.border;
        }
        let own_height = height.or_else(|| {
            let height = self.css_height(style, style.height, along(edges))?;
            Some(height + along(edges))
        });

        let inner = Context::new(
            x + edges.left,
            y,
            (width - across(edges)).max(0.0),
            None,
            style,
        );
        let outer = std::mem::replace(&mut self.cx, inner);
        let mut top = self.captions(&grid, false, x, y, width);
        let start = top;
        let fills = self.reserve(style);
        let edge = grid.gaps.edge;
        top += edges.top + edge.0;
        self.cx.y = top;
        for kid in &grid.absolute {
            self.absolute(*kid);
        }
        let baseline = self.rows(&grid, top, own_height.map(|h| h - along(edges)));
        let bottom = self.cx.y + edge.2 + edges.bottom;
        let bottom = bottom.max(start + own_height.unwrap_or(0.0));
        let rect = Rect {
            x,
            y: start,
            width,
            height: bottom - start,
        };
        self.fill_boxes(fills, style, rect);
        let end = self.captions(&grid, true, x, bottom, width);
        self.cx = outer;
        self.finish_box(table, from, fills, rect);
        Placed {
            elem: table,
            rect: Rect {
                y,
                height: end - y,
                ..rect
            },
            from,
            to: self.mark(),
            fills,
            baseline: baseline.map(|line| line - y),
            last_baseline: baseline.map(|line| line - y),
        }
    }

    /// Lays out the captions of one side and returns where the next box starts.
    fn captions(&mut self, grid: &Grid<'a>, bottom: bool, x: f32, mut y: f32, width: f32) -> f32 {
        for caption in &grid.captions {
            if caption.style.caption_bottom != bottom {
                continue;
            }
            let margin = margins(caption.style, width);
            let width = (width - across(margin)).max(0.0);
            y += margin.top;
            let placed = self.boxed(*caption, x + margin.left, y, width, None);
            y += placed.rect.height + margin.bottom;
        }
        y
    }

    /// Lays out all cells below `top`, and leaves `cx.y` at the end of the last row.
    /// Returns the baseline of the first row.
    fn rows(&mut self, grid: &Grid<'a>, top: f32, height: Option<f32>) -> Option<f32> {
        let gaps = grid.gaps;
        let widths = grid.fit(self.cx.width - grid.space_across());
        let mut starts = Vec::with_capacity(widths.len() + 1);
        let mut x = self.cx.left + gaps.edge.3;
        for (width, column) in widths.iter().zip(&grid.columns) {
            starts.push(x);
            if column.used {
                x += width + gaps.x;
            }
        }
        starts.push(x);
        let (left, right) = (self.cx.left + gaps.edge.3, x - gaps.x);

        // Backgrounds of groups and rows lie below all cells.
        let mut row_fills = Vec::with_capacity(grid.rows.len());
        let mut group_fills: Vec<(Elem<'a>, usize, usize, usize)> = Vec::new();
        for (row, (_, group)) in grid.rows.iter().enumerate() {
            let Some(group) = group else {
                continue;
            };
            match group_fills.last_mut() {
                Some((last, _, _, end)) if last.id == group.id => *end = row,
                _ => {
                    let fills = self.reserve(group.style);
                    group_fills.push((*group, fills, row, row));
                }
            }
        }
        for (row, _) in &grid.rows {
            row_fills.push(row.map_or(0, |row| self.reserve(row.style)));
        }

        let mut placed: Vec<Placed<'a>> = Vec::with_capacity(grid.cells.len());
        for cell in &grid.cells {
            // The end of the last column that takes space.
            let end = starts[cell.column + cell.columns] - gaps.x;
            let start = starts[cell.column];
            let width = (end - start).max(0.0);
            // The first column is at the right if the text runs from there.
            let x = if self.cx.block.rtl {
                left + right - start - width
            } else {
                start
            };
            placed.push(self.boxed(cell.elem, x, 0.0, width, None));
        }
        let (heights, baselines) = self.row_heights(grid, &placed, height);

        let mut y = top;
        let mut tops = Vec::with_capacity(heights.len());
        for height in &heights {
            tops.push(y);
            y += height + gaps.y;
        }
        for (cell, placed) in grid.cells.iter().zip(&mut placed) {
            let (first, last) = (cell.row, cell.last_row());
            let height = tops[last] + heights[last] - tops[first];
            let free = (height - placed.rect.height).max(0.0);
            let down = match cell.elem.style.vertical_align {
                VerticalAlign::Top => 0.0,
                VerticalAlign::Middle => free / 2.0,
                VerticalAlign::Bottom => free,
                _ => placed.baseline.map_or(0.0, |line| baselines[first] - line),
            };
            self.move_box(placed, 0.0, tops[first] + down);
            let rect = Rect {
                y: tops[first],
                height,
                ..placed.rect
            };
            self.stretch(placed, rect);
        }
        let mut fill = |fills: usize, elem: Elem<'a>, first: usize, last: usize| {
            let rect = Rect {
                x: left,
                y: tops[first],
                width: (right - left).max(0.0),
                height: tops[last] + heights[last] - tops[first],
            };
            self.fill_boxes(fills, elem.style, rect);
        };
        for (row, fills) in row_fills.into_iter().enumerate() {
            if let Some(elem) = grid.rows[row].0 {
                fill(fills, elem, row, row);
            }
        }
        for (group, fills, first, last) in group_fills {
            fill(fills, group, first, last);
        }
        self.cx.y = if heights.is_empty() { top } else { y - gaps.y };
        let first = grid
            .cells
            .iter()
            .zip(&placed)
            .find(|(cell, _)| cell.row == 0);
        first.and_then(|(_, placed)| Some(placed.rect.y + placed.baseline?))
    }

    /// Height and baseline of every row. Extra table height is shared between the rows.
    fn row_heights(
        &mut self,
        grid: &Grid<'a>,
        placed: &[Placed<'a>],
        wanted: Option<f32>,
    ) -> (Vec<f32>, Vec<f32>) {
        let aligned = |cell: &Cell| {
            matches!(
                cell.elem.style.vertical_align,
                VerticalAlign::Baseline | VerticalAlign::Raise(_)
            )
        };
        let mut baselines = vec![0.0f32; grid.rows.len()];
        for (cell, placed) in grid.cells.iter().zip(placed) {
            if let Some(line) = placed.baseline.filter(|_| aligned(cell)) {
                baselines[cell.row] = baselines[cell.row].max(line);
            }
        }
        let mut heights: Vec<f32> = grid
            .rows
            .iter()
            .map(|(row, _)| {
                let style = row.map(|row| row.style);
                style
                    .and_then(|style| style.height.px())
                    .unwrap_or(0.0)
                    .max(style.and_then(|style| style.min_height.px()).unwrap_or(0.0))
            })
            .collect();
        let needed = |cell: &Cell, placed: &Placed| {
            let down = match placed.baseline {
                Some(line) if aligned(cell) => baselines[cell.row] - line,
                _ => 0.0,
            };
            placed.rect.height + down
        };
        // Cells over several rows make the last of them higher, once the others are known.
        let mut tall: Vec<(usize, usize, f32)> = Vec::new();
        for (cell, placed) in grid.cells.iter().zip(placed) {
            let height = needed(cell, placed);
            if cell.rows == 1 {
                heights[cell.row] = heights[cell.row].max(height);
            } else {
                tall.push((cell.last_row(), cell.row, height));
            }
        }
        tall.sort_by_key(|(last, _, _)| *last);
        let mut tall = tall.into_iter().peekable();
        let mut y = 0.0;
        let mut tops = Vec::with_capacity(heights.len());
        for (row, row_height) in heights.iter_mut().enumerate() {
            tops.push(y);
            while let Some((_, first, height)) = tall.next_if(|(last, _, _)| *last == row) {
                *row_height = row_height.max(height - (y - tops[first]));
            }
            y += *row_height + grid.gaps.y;
        }
        let used = y - grid.gaps.y + grid.gaps.edge.0 + grid.gaps.edge.2;
        let extra = wanted.unwrap_or(0.0) - used;
        if extra > 0.0 && !heights.is_empty() {
            // Rows without a height of their own take the extra space.
            let open = |row: &Option<Elem>| row.is_none_or(|row| row.style.height == Size::Auto);
            let count = grid.rows.iter().filter(|(row, _)| open(row)).count();
            let all = count == 0;
            let part = extra / if all { heights.len() } else { count } as f32;
            for (height, (row, _)) in heights.iter_mut().zip(&grid.rows) {
                if all || open(row) {
                    *height += part;
                }
            }
        }
        (heights, baselines)
    }
}

/// Finds the space between cells.
fn gaps(table: &Style, cells: &[Cell]) -> Gaps {
    if !table.border_collapse {
        let (x, y) = table.border_spacing;
        return Gaps {
            x,
            y,
            edge: (y, x, y, x),
        };
    }
    let most = |side: fn(&Edges<f32>) -> f32| {
        let widths = cells.iter().map(|cell| side(&cell.elem.style.border));
        widths.fold(0.0, f32::max)
    };
    let (top, right) = (most(|b| b.top), most(|b| b.right));
    let (bottom, left) = (most(|b| b.bottom), most(|b| b.left));
    let border = table.border;
    // Cells lie on top of the border of the table.
    Gaps {
        x: -left.min(right),
        y: -top.min(bottom),
        edge: (
            -border.top.min(top),
            -border.right.min(right),
            -border.bottom.min(bottom),
            -border.left.min(left),
        ),
    }
}

impl Grid<'_> {
    /// Horizontal space that is not part of any column.
    fn space_across(&self) -> f32 {
        let used = self.columns.iter().filter(|column| column.used).count();
        let (_, right, _, left) = self.gaps.edge;
        self.gaps.x * used.saturating_sub(1) as f32 + left + right
    }

    /// Decides the width of every column.
    ///
    /// There are four steps from narrow to wide: minimum widths, then percentages, then
    /// widths in pixels, then everything in one line. The result lies between two steps.
    fn fit(&self, width: f32) -> Vec<f32> {
        let step = |level: usize| -> Vec<f32> {
            let of = |column: &Column| {
                if column.percent > 0.0 {
                    let wanted = column.min.max(column.percent * width.max(0.0));
                    if level >= 1 { wanted } else { column.min }
                } else if level >= if column.fixed { 2 } else { 3 } {
                    column.max
                } else {
                    column.min
                }
            };
            self.columns.iter().map(of).collect()
        };
        let mut last = step(0);
        let mut last_sum: f32 = last.iter().sum();
        for level in 1..=3 {
            let next = step(level);
            let sum: f32 = next.iter().sum();
            if sum > width {
                let part = ((width - last_sum) / (sum - last_sum)).clamp(0.0, 1.0);
                for (last, next) in last.iter_mut().zip(next) {
                    *last += (next - *last) * part;
                }
                return last;
            }
            (last, last_sum) = (next, sum);
        }

        // There is space left. Columns without a width take it before the others.
        let extra = width - last_sum;
        let kinds: [fn(&Column) -> bool; 3] = [
            |c| c.used && !c.fixed && c.percent == 0.0,
            |c| c.used && c.fixed && c.percent == 0.0,
            |c| c.used,
        ];
        let kind = kinds
            .into_iter()
            .find(|kind| self.columns.iter().any(kind))
            .unwrap_or(|_| false);
        let count = self.columns.iter().filter(|column| kind(column)).count();
        let pairs = || self.columns.iter().zip(&last).filter(|(c, _)| kind(c));
        let total: f32 = pairs().map(|(_, width)| width).sum();
        let mut out = last.clone();
        for (column, width) in self.columns.iter().zip(&mut out) {
            if kind(column) {
                *width += if total > 0.0 {
                    extra * *width / total
                } else {
                    extra / count as f32
                };
            }
        }
        out
    }
}
