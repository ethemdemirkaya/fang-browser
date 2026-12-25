//! Block layout, and the state that all kinds of layout share.

use crate::control::Control;
pub(crate) use crate::decor::fill_count;
use crate::decor::moved;
use crate::direction::{Levels, Texts, transform};
use crate::float::{Floats, LateFloats};
use crate::inline::{Line, Marker};
use crate::measure::Widths;
use crate::order::{Layer, sort_items};
use crate::pane::{Pane, Panes};
use crate::{Images, Page, Rect};
use fang_css::{
    Align, Color, Display, Edges, Float, ListStyle, Overflow, Size, Style, Styles, Viewport,
};
use fang_dom::{Document, NodeData, NodeId};
use fang_text::{Font, Fonts};
use std::cell::RefCell;
use std::collections::HashMap;

/// Deeper tables, flex boxes and similar are laid out as plain blocks. They need much more
/// stack space than blocks, and hostile pages nest them as deep as the parser allows.
const MAX_NESTING: usize = 48;

/// Style of boxes that belong to no element, such as bare text inside a flex box.
static BLANK: Style = Style::initial();

/// Style of tables that belong to no element.
static TABLES: [Style; 2] = [lone_table(Display::Table), lone_table(Display::InlineTable)];

const fn lone_table(display: Display) -> Style {
    let mut style = Style::initial();
    style.display = display;
    style
}

/// Boxes and items that may be laid out again after their height was found. Without a limit,
/// boxes inside each other would double the work at every level.
const MAX_AGAIN: usize = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Element,
    Text,
    Before,
    After,
    /// The cell for what stands directly in a table.
    Cell,
    /// The first letter of a block, with a style of its own.
    Letter,
    /// A table around parts of a table that stand alone. The first of them gives the node.
    Table,
}

/// Something that can get a box: an element, a text node, or generated content.
#[derive(Clone, Copy)]
pub(crate) struct Elem<'a> {
    pub id: NodeId,
    pub kind: Kind,
    /// Tag name, empty if this is not an element.
    pub name: &'a str,
    pub style: &'a Style,
    /// Text with its style, in place of child nodes.
    pub text: Option<(&'a str, &'a Style)>,
}

impl<'a> Elem<'a> {
    pub fn is_text(&self) -> bool {
        self.kind == Kind::Text
    }

    /// Style that the lines directly inside this box start from.
    pub fn line_style(&self) -> &'a Style {
        self.text.map_or(self.style, |(_, style)| style)
    }

    /// The whole page scrolls, so `overflow` has no effect on its outermost boxes.
    fn is_window(&self) -> bool {
        matches!(self.name, "html" | "body")
    }

    pub fn overflow_x(&self) -> Overflow {
        if self.is_window() {
            return Overflow::Visible;
        }
        self.style.overflow_x
    }

    pub fn overflow_y(&self) -> Overflow {
        if self.is_window() {
            return Overflow::Visible;
        }
        self.style.overflow_y
    }

    /// The stronger one of both directions.
    pub fn overflow(&self) -> Overflow {
        self.overflow_x().max(self.overflow_y())
    }

    /// Whether `overflow` has an effect on this kind of box.
    pub fn can_cut(&self) -> bool {
        !matches!(
            self.style.display,
            Display::Inline | Display::Table | Display::InlineTable
        )
    }
}

/// Lengths of the output lists at some moment. Everything a box adds lies between two marks.
#[derive(Clone, Copy, Default)]
pub(crate) struct Mark {
    pub items: usize,
    pub links: usize,
    pub waiting: usize,
    pub boxes: usize,
    pub panes: usize,
}

/// A finished box. It can still be moved and stretched.
pub(crate) struct Placed<'a> {
    pub elem: Elem<'a>,
    /// Border box, or for a table with a caption everything together.
    pub rect: Rect,
    pub from: Mark,
    pub to: Mark,
    /// First of the items reserved for the background and borders.
    pub fills: usize,
    /// Distance from the top to the first and to the last line of text.
    pub baseline: Option<f32>,
    pub last_baseline: Option<f32>,
}

/// An absolutely positioned box that waits until its containing block is finished.
pub(crate) struct Waiting<'a> {
    pub elem: Elem<'a>,
    pub link: Option<NodeId>,
    /// Where it would be without positioning.
    pub x: f32,
    pub y: f32,
    /// The part of its size that lies before this point: 1 if `x` is the right edge.
    pub share: (f32, f32),
}

/// The state before some boxes, to lay them out a second time.
pub(crate) struct Attempt {
    mark: Mark,
    layers: usize,
    counters: Vec<i32>,
    laid: usize,
}

/// State inside one block formatting context.
pub(crate) struct Context<'a> {
    /// Left edge and width of the current containing block.
    pub left: f32,
    pub width: f32,
    /// Height of the containing block, if it does not depend on the content.
    pub height: Option<f32>,
    /// `min-height` of the box, which flex and grid fill like a real height.
    pub min_height: f32,
    pub y: f32,
    /// Lines that may still be shown, with `-webkit-line-clamp`.
    pub lines: Option<u32>,
    /// `text-indent`, until the first line begins.
    pub indent: f32,
    /// Margin that may still collapse with the next one.
    pub margin: f32,
    /// Top edge of each open block, unknown while its margin can still collapse.
    pub tops: Vec<Option<f32>>,
    /// Style of the block that contains the current line.
    pub block: &'a Style,
    pub line: Line<'a>,
    pub floats: Floats,
    pub late_floats: LateFloats<'a>,
    pub markers: Vec<Marker<'a>>,
    pub baseline: Option<f32>,
    pub last_baseline: Option<f32>,
}

impl<'a> Context<'a> {
    pub fn new(left: f32, y: f32, width: f32, height: Option<f32>, block: &'a Style) -> Self {
        Self {
            left,
            width,
            height,
            min_height: 0.0,
            y,
            lines: None,
            indent: indent(block, width),
            margin: 0.0,
            tops: Vec::new(),
            block,
            line: Line::default(),
            floats: Floats::default(),
            late_floats: Vec::new(),
            markers: Vec::new(),
            baseline: None,
            last_baseline: None,
        }
    }
}

pub(crate) struct Flow<'a> {
    pub doc: &'a Document,
    pub styles: &'a Styles,
    pub fonts: &'a Fonts,
    pub images: &'a dyn Images,
    texts: &'a Texts,
    /// Direction of the texts, if any of them runs from right to left.
    pub levels: Option<Levels>,
    /// The text that is laid out now, with its levels.
    pub current: (&'a str, Vec<(usize, u8)>),
    pub window: Rect,
    pub page: Page,
    pub cx: Context<'a>,
    pub link: Option<NodeId>,
    /// Whether to note the boxes of elements, and the inline element around the position.
    pub notes: bool,
    pub owner: Option<NodeId>,
    /// Number of independent boxes around the current position.
    pub nesting: usize,
    /// Next number for each open list.
    counters: Vec<i32>,
    /// Number of boxes until now, and how many of them may still be laid out again.
    pub laid: usize,
    again: usize,
    pub layers: Vec<Layer>,
    pub waiting: Vec<Waiting<'a>>,
    /// The style for the first letter of the block, until that letter comes.
    pub first_letter: Option<(NodeId, &'a Style)>,
    pub panes: Vec<Pane>,
    /// Where the normal content of the box ends that is finished next.
    pub content_end: Option<f32>,
    /// Content widths that were already measured. Nested tables would otherwise be
    /// measured again at every level.
    pub measured: HashMap<(NodeId, Kind), Widths>,
    pub controls: RefCell<HashMap<NodeId, Option<Control>>>,
}

pub(crate) fn run(
    doc: &Document,
    styles: &Styles,
    fonts: &Fonts,
    viewport: Viewport,
    images: &dyn Images,
) -> Page {
    let texts = transform(doc, styles);
    let window = Rect {
        x: 0.0,
        y: 0.0,
        width: viewport.width,
        height: viewport.height,
    };
    let mut flow = Flow {
        doc,
        styles,
        fonts,
        images,
        texts: &texts,
        levels: None,
        current: ("", Vec::new()),
        window,
        page: Page {
            height: 0.0,
            background: styles
                .canvas()
                .map_or(Color::WHITE, |style| style.background),
            items: Vec::new(),
            links: Vec::new(),
            boxes: Vec::new(),
            panes: Panes::default(),
        },
        cx: Context::new(0.0, 0.0, viewport.width, Some(viewport.height), &BLANK),
        link: None,
        notes: images.wants_boxes(),
        owner: None,
        nesting: 0,
        counters: Vec::new(),
        laid: 0,
        again: MAX_AGAIN,
        layers: Vec::new(),
        waiting: Vec::new(),
        first_letter: None,
        panes: Vec::new(),
        content_end: None,
        measured: HashMap::new(),
        controls: RefCell::default(),
    };
    let roots = doc.children(doc.root());
    let roots = roots.filter(|child| doc.element(*child).is_some());
    let roots: Vec<_> = roots.map(|child| flow.elem(child)).collect();
    flow.levels = flow.find_levels(&roots);
    for elem in roots {
        flow.child(elem);
    }
    flow.end_line();
    flow.commit();
    let height = flow.cx.y.max(flow.cx.floats.bottom());
    flow.place_waiting(0, window, true);
    let root = Rect { height, ..window };
    let (panes, mut owners) = Panes::new(std::mem::take(&mut flow.panes), &flow.page);
    let layers = std::mem::take(&mut flow.layers);
    sort_items(&mut flow.page.items, &mut owners, layers);
    flow.page.panes = panes;
    flow.page.panes.set_items(&flow.page.items, &owners);
    let height = flow.page.bottom().max(height);
    if let Some(style) = styles.canvas().filter(|style| style.is_decorated()) {
        let whole = Rect {
            height: height.max(window.height),
            ..window
        };
        let items = flow.canvas_items(style, whole, root);
        flow.page.panes.insert_first(items.len());
        flow.page.items.splice(0..0, items);
    }
    let mut page = flow.page;
    page.height = height;
    page.place_all_bars();
    page.fit_groups();
    page.links.shrink_to_fit();
    page.boxes.shrink_to_fit();
    fonts.release();
    page
}

/// The font that a style asks for.
pub fn font(style: &Style) -> Font {
    let text = style.text();
    // The cast keeps huge values inside the range.
    let spacing = |px: f32| (px * 64.0).round() as i16;
    Font {
        size: style.font_size,
        family: style.family,
        weight: style.weight,
        lang: style.lang,
        letter_spacing: spacing(text.letter_spacing),
        word_spacing: spacing(text.word_spacing),
        italic: style.italic,
        rtl: false,
    }
}

pub(crate) fn fade(color: Color, opacity: f32) -> Color {
    Color {
        a: (f32::from(color.a) * opacity).round() as u8,
        ..color
    }
}

/// Extra space at the beginning of the first line.
fn indent(block: &Style, width: f32) -> f32 {
    block.text().indent.resolve(width).unwrap_or(0.0)
}

/// The part of the free space that goes to the left of a line.
pub(crate) fn align(block: &Style) -> f32 {
    match block.align {
        Align::Left => 0.0,
        Align::Center => 0.5,
        Align::Right => 1.0,
        Align::Start => f32::from(u8::from(block.rtl)),
        Align::End => f32::from(u8::from(!block.rtl)),
    }
}

/// The left and right values, or the other way round, for content that starts at the right.
pub(crate) fn ends<T: Copy>(edges: Edges<T>, from_right: bool) -> (T, T) {
    if from_right {
        (edges.right, edges.left)
    } else {
        (edges.left, edges.right)
    }
}

/// Left plus right.
pub(crate) fn across(edges: Edges<f32>) -> f32 {
    edges.left + edges.right
}

/// Top plus bottom.
pub(crate) fn along(edges: Edges<f32>) -> f32 {
    edges.top + edges.bottom
}

fn resolve(edges: Edges<Size>, base: f32) -> Edges<f32> {
    let size = |size: Size| size.resolve(base).unwrap_or(0.0);
    Edges {
        top: size(edges.top),
        right: size(edges.right),
        bottom: size(edges.bottom),
        left: size(edges.left),
    }
}

pub(crate) fn margins(style: &Style, base: f32) -> Edges<f32> {
    resolve(style.margin, base)
}

/// Padding plus border.
pub(crate) fn sides(style: &Style, base: f32) -> Edges<f32> {
    let padding = resolve(style.padding, base);
    let border = style.border;
    Edges {
        top: padding.top.max(0.0) + border.top,
        right: padding.right.max(0.0) + border.right,
        bottom: padding.bottom.max(0.0) + border.bottom,
        left: padding.left.max(0.0) + border.left,
    }
}

impl<'a> Flow<'a> {
    pub fn elem(&self, id: NodeId) -> Elem<'a> {
        Elem {
            id,
            kind: Kind::Element,
            name: self.doc.element(id).map_or("", |e| &e.name),
            style: self.styles.get(id),
            text: None,
        }
    }

    /// Everything that gets a box directly inside `elem`, in order.
    pub fn kids(&self, elem: Elem<'a>) -> Vec<Elem<'a>> {
        let mut out = Vec::new();
        self.collect_kids(elem, &mut out);
        if elem.kind == Kind::Cell {
            out.retain(|kid| kid.is_text() || !kid.style.display.is_in_table());
        }
        out
    }

    /// The parts of a table. Everything that is not one is in the same cell.
    pub fn parts(&self, table: Elem<'a>) -> Vec<Elem<'a>> {
        let mut out = self.kids(table);
        let Some(style) = self.styles.cell(table.id) else {
            return out;
        };
        let mut cell = Some(Elem {
            id: table.id,
            kind: Kind::Cell,
            name: "",
            style,
            text: None,
        });
        out.retain_mut(|kid| {
            let is_part = kid.style.display.is_in_table() && !kid.is_text();
            if !is_part && !self.is_blank(*kid) {
                match cell.take() {
                    Some(cell) => *kid = cell,
                    None => return false,
                }
            }
            true
        });
        out
    }

    /// Like `kids`, but parts of a table that stand alone get a table around them.
    pub fn boxes(&self, elem: Elem<'a>) -> Vec<Elem<'a>> {
        let mut kids = self.kids(elem);
        let alone = |kid: &Elem| {
            kid.kind == Kind::Element && kid.style.display.is_table_part() && !self.is_deep()
        };
        if !kids.iter().any(alone) {
            return kids;
        }
        let inline = elem.style.display == Display::Inline;
        let mut last_part: Option<NodeId> = None;
        kids.retain_mut(|kid| {
            if !alone(kid) {
                last_part = last_part.filter(|_| self.is_blank(*kid));
                return last_part.is_none();
            }
            if last_part.replace(kid.id).is_some() {
                return false;
            }
            *kid = Elem {
                id: kid.id,
                kind: Kind::Table,
                name: "",
                style: &TABLES[usize::from(inline)],
                text: None,
            };
            true
        });
        kids
    }

    /// The parts of a table that belongs to no element.
    fn lone_parts(&self, first: NodeId, out: &mut Vec<Elem<'a>>) {
        let mut next = Some(first);
        while let Some(id) = next {
            match self.doc.data(id) {
                NodeData::Text(text) if !text.bytes().all(|byte| byte.is_ascii_whitespace()) => {
                    return;
                }
                NodeData::Element(_) => {
                    let kid = self.elem(id);
                    match kid.style.display {
                        display if display.is_table_part() => out.push(kid),
                        Display::None => {}
                        _ if kid.style.is_absolute() => {}
                        _ => return,
                    }
                }
                _ => {}
            }
            next = self.doc.next_sibling(id);
        }
    }

    fn collect_kids(&self, elem: Elem<'a>, out: &mut Vec<Elem<'a>>) {
        if elem.text.is_some() {
            return;
        }
        if elem.kind == Kind::Table {
            return self.lone_parts(elem.id, out);
        }
        let generated = |found: Option<(&'a Style, &'a str)>, kind| {
            found.map(|(style, text)| Elem {
                id: elem.id,
                kind,
                name: "",
                style,
                text: Some((self.changed(elem.id, kind, text), style)),
            })
        };
        let mut before = self.styles.before(elem.id);
        if elem.name == "summary" && elem.style.list_style == ListStyle::None {
            // Many pages take the triangle away and draw their own.
            before = before.filter(|(_, text)| !matches!(*text, "▸ " | "▾ "));
        }
        out.extend(generated(before, Kind::Before));
        let doc = self.doc;
        let closed = elem.name == "details"
            && (doc.element(elem.id)).is_some_and(|details| details.attr("open").is_none());
        for id in doc.children(elem.id) {
            match doc.data(id) {
                NodeData::Text(_) if closed => {}
                NodeData::Text(text) => out.push(Elem {
                    id,
                    kind: Kind::Text,
                    name: "",
                    style: &BLANK,
                    text: Some((self.changed(id, Kind::Text, text), elem.style)),
                }),
                NodeData::Element(_) => {
                    let kid = self.elem(id);
                    match kid.style.display {
                        Display::None => {}
                        // Styles of the page cannot bring it back.
                        _ if closed && kid.name != "summary" => {}
                        Display::Contents => self.collect_kids(kid, out),
                        _ => out.push(kid),
                    }
                }
                NodeData::Document | NodeData::Comment(_) => {}
            }
        }
        out.extend(generated(self.styles.after(elem.id), Kind::After));
    }

    /// The text after `text-transform`.
    fn changed(&self, id: NodeId, kind: Kind, text: &'a str) -> &'a str {
        self.texts.get(&(id, kind)).map_or(text, String::as_str)
    }

    pub fn blank(&self) -> &'a Style {
        &BLANK
    }

    pub fn mark(&self) -> Mark {
        Mark {
            items: self.page.items.len(),
            links: self.page.links.len(),
            waiting: self.waiting.len(),
            boxes: self.page.boxes.len(),
            panes: self.panes.len(),
        }
    }

    pub fn attempt(&self) -> Attempt {
        Attempt {
            mark: self.mark(),
            layers: self.layers.len(),
            counters: self.counters.clone(),
            laid: self.laid,
        }
    }

    /// Forgets all boxes since `attempt`, unless that happened too often on this page.
    pub fn undo(&mut self, attempt: &Attempt) -> bool {
        let mark = attempt.mark;
        let work = self.laid - attempt.laid + self.page.items.len() - mark.items;
        if work > self.again {
            return false;
        }
        self.again -= work;
        self.page.items.truncate(mark.items);
        self.page.links.truncate(mark.links);
        self.page.boxes.truncate(mark.boxes);
        self.waiting.truncate(mark.waiting);
        self.panes.truncate(mark.panes);
        self.layers.truncate(attempt.layers);
        self.counters.clone_from(&attempt.counters);
        true
    }

    /// Whether the content of a box changes with the height that its container gives it.
    pub fn uses_height(&self, elem: Elem<'a>) -> bool {
        let inside = |elem: Elem| {
            matches!(
                elem.style.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            )
        };
        let part = |size: Size| size.is_relative();
        inside(elem)
            || self
                .kids(elem)
                .iter()
                .any(|kid| part(kid.style.height) || part(kid.style.max_height))
    }

    /// Moves everything that was added between two marks.
    pub fn shift(&mut self, from: Mark, to: Mark, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        for item in &mut self.page.items[from.items..to.items] {
            item.shift(dx, dy);
        }
        for (rect, _) in &mut self.page.links[from.links..to.links] {
            rect.shift(dx, dy);
        }
        for (rect, _) in &mut self.page.boxes[from.boxes..to.boxes] {
            rect.shift(dx, dy);
        }
        for waiting in &mut self.waiting[from.waiting..to.waiting] {
            waiting.x += dx;
            waiting.y += dy;
        }
        self.shift_panes(from, to, (dx, dy));
    }

    pub fn move_box(&mut self, placed: &mut Placed<'a>, dx: f32, dy: f32) {
        self.shift(placed.from, placed.to, dx, dy);
        placed.rect.x += dx;
        placed.rect.y += dy;
    }

    /// Redraws the background and borders of a box with a new size. The content stays.
    pub fn stretch(&mut self, placed: &mut Placed<'a>, rect: Rect) {
        let extra = rect.height - placed.rect.height;
        let style = placed.elem.style;
        let (old, new) = (moved(style, placed.rect), moved(style, rect));
        placed.rect = rect;
        self.grow_control(placed, extra);
        self.shift(placed.from, placed.to, new.0 - old.0, new.1 - old.1);
        self.grow_panes(placed.elem, placed.from, placed.to, extra);
        let (dx, dy) = self.offset(style);
        let rect = Rect {
            x: rect.x + dx + new.0,
            y: rect.y + dy + new.1,
            ..rect
        };
        self.set_box(placed.elem, placed.from, rect);
        self.fill_boxes(placed.fills, style, rect);
    }

    /// Turns the pending margin into space.
    pub fn commit(&mut self) {
        let cx = &mut self.cx;
        cx.y += cx.margin;
        cx.margin = 0.0;
        for top in cx.tops.iter_mut().rev() {
            if top.is_some() {
                break;
            }
            *top = Some(cx.y);
        }
    }

    pub fn add_margin(&mut self, margin: f32) {
        let pending = self.cx.margin;
        self.cx.margin = if margin < 0.0 || pending < 0.0 {
            pending + margin
        } else {
            pending.max(margin)
        };
    }

    /// Makes links inside `elem` lead to its address. Returns the link to go back to.
    pub fn enter_link(&mut self, elem: Elem<'a>) -> Option<NodeId> {
        let outer = self.link;
        if self.is_target(elem) {
            self.link = Some(elem.id);
        }
        outer
    }

    /// Alternative text of a picture that cannot be shown.
    pub fn alt(&self, elem: Elem<'a>) -> Option<&'a str> {
        if !matches!(elem.name, "img" | "input") {
            return None;
        }
        self.doc.element(elem.id)?.attr("alt")
    }

    /// Lays out what is inside a box that has no special layout of its own.
    pub fn children(&mut self, elem: Elem<'a>) {
        let own = self.alt(elem).map(|alt| (alt, elem.style));
        if let Some((text, style)) = own.or(elem.text) {
            self.enter_text(elem, text);
            return self.text(text, style);
        }
        let outer = self.first_letter;
        if elem.kind == Kind::Element
            && elem.style.display != Display::Inline
            && let Some(style) = self.styles.first_letter(elem.id)
        {
            self.first_letter = Some((elem.id, style));
        }
        for kid in self.boxes(elem) {
            self.child(kid);
        }
        if outer.is_none() {
            self.first_letter = None;
        }
    }

    fn child(&mut self, elem: Elem<'a>) {
        let style = elem.style;
        if style.is_absolute() {
            self.absolute(elem);
        } else if style.float != Float::None {
            self.float(elem);
        } else if elem.is_text() || style.display.is_inline() {
            self.inline(elem);
        } else {
            self.end_line();
            self.block(elem);
        }
    }

    fn attribute(&self, id: NodeId, name: &str) -> Option<i32> {
        self.doc.element(id)?.attr(name)?.trim().parse().ok()
    }

    pub fn block(&mut self, elem: Elem<'a>) {
        let margin = margins(elem.style, self.cx.width);
        self.add_margin(margin.top);
        self.clear(elem.style.clear);
        let link = self.enter_link(elem);
        let list = matches!(elem.name, "ul" | "ol" | "menu");
        if list {
            let start = self.attribute(elem.id, "start").unwrap_or(1);
            self.counters.push(start);
        }
        if self.is_root(elem) {
            self.block_root(elem);
        } else {
            self.block_flow(elem);
        }
        if list {
            self.counters.pop();
        }
        self.link = link;
        self.add_margin(margin.bottom);
    }

    pub fn is_deep(&self) -> bool {
        self.nesting >= MAX_NESTING
    }

    /// Whether a box keeps floats and margins of its content inside.
    fn is_root(&self, elem: Elem<'a>) -> bool {
        if self.picture(elem).is_some() || elem.name == "button" {
            return true;
        }
        let plain = matches!(elem.style.display, Display::Block | Display::ListItem)
            && elem.overflow() <= Overflow::Clip;
        !plain && !self.is_deep()
    }

    /// Distance from the left edge of the containing block to a box of the given width.
    pub fn block_x(&self, style: &Style, width: f32) -> f32 {
        let margin = margins(style, self.cx.width);
        let rest = (self.cx.width - width - across(margin)).max(0.0);
        let block = self.cx.block;
        // Without `auto`, the margin at the end gives way.
        let end = if block.rtl { rest } else { 0.0 };
        margin.left
            + match (style.margin.left, style.margin.right) {
                (Size::Auto, Size::Auto) => rest / 2.0,
                (Size::Auto, _) => rest,
                (_, Size::Auto) => 0.0,
                _ if !block.align_blocks => end,
                _ => rest * align(block),
            }
    }

    /// Lays out a block that is independent of the text around it.
    fn block_root(&mut self, elem: Elem<'a>) {
        self.commit();
        let (x, width) = if self.has_floats() {
            self.beside_floats(elem)
        } else {
            let base = self.cx.width;
            let free = base - across(margins(elem.style, base));
            let width = self.used_width(elem, free, false);
            (self.cx.left + self.block_x(elem.style, width), width)
        };
        let placed = self.boxed(elem, x, self.cx.y, width, None);
        let top = placed.rect.y;
        self.cx.y = top + placed.rect.height;
        if let Some(baseline) = placed.baseline {
            self.cx.baseline.get_or_insert(top + baseline);
        }
        self.cx.last_baseline = placed.last_baseline.map(|line| top + line);
    }

    /// Lays out a block whose margins, floats and lines mix with those of its parent.
    fn block_flow(&mut self, elem: Elem<'a>) {
        self.laid += 1;
        let style = elem.style;
        let base = self.cx.width;
        let sides = sides(style, base);
        let free = base - across(margins(style, base));
        let width = self.used_width(elem, free, false);
        let from = self.mark();
        self.reserve_box(elem);
        let owner = self.owner.take();
        let area = self.reserve_area(elem);

        self.cx.tops.push(None);
        if sides.top > 0.0 {
            self.commit();
            self.cx.y += sides.top;
        }
        let fills = self.reserve(style);
        let x = self.cx.left + self.block_x(style, width);
        let height = self.css_height(style, style.height, along(sides));

        let outer = (self.cx.left, self.cx.width, self.cx.height, self.cx.block);
        self.cx.left = x + sides.left;
        self.cx.width = (width - across(sides)).max(0.0);
        self.cx.height = height;
        self.cx.block = elem.line_style();
        self.cx.indent = indent(self.cx.block, self.cx.width);
        let markers = self.cx.markers.len();
        if style.display == Display::ListItem {
            self.add_marker(elem);
        }
        self.children(elem);
        self.end_line();
        self.draw_markers_from(markers);
        (self.cx.left, self.cx.width, self.cx.height, self.cx.block) = outer;
        self.cx.indent = 0.0;

        self.limit_height(style, sides, height);
        if sides.bottom > 0.0 {
            self.commit();
            self.cx.y += sides.bottom;
        }
        let top = self.cx.tops.pop().flatten();
        let y = top.unwrap_or(self.cx.y + self.cx.margin);
        let rect = Rect {
            x,
            y,
            width,
            height: top.map_or(0.0, |top| self.cx.y - top),
        };
        self.fill_boxes(fills, style, rect);
        self.set_area(area, rect);
        self.set_box(elem, from, rect);
        self.owner = owner;
        self.finish_box(elem, from, fills, rect);
    }

    /// Applies `height`, `min-height` and `max-height` to the block that is about to end.
    fn limit_height(&mut self, style: &Style, sides: Edges<f32>, height: Option<f32>) {
        let min = self.css_height(style, style.min_height, along(sides));
        let max = self.css_height(style, style.max_height, along(sides));
        if height.is_none() && min.is_none_or(|min| min <= 0.0) && max.is_none() {
            return;
        }
        if self.cx.tops.last() == Some(&None) {
            // Nothing inside yet, so the box starts here.
            self.commit();
        }
        let top = self.cx.tops.last().copied().flatten().unwrap_or(self.cx.y) + sides.top;
        let natural = self.cx.y - top;
        let mut wanted = height.unwrap_or(natural);
        if let Some(max) = max {
            wanted = wanted.min(max);
        }
        wanted = wanted.max(min.unwrap_or(0.0));
        if height.is_some() || wanted != natural {
            // The margin of the last child stays inside a box with its own height.
            self.cx.y = top + wanted;
            self.cx.margin = 0.0;
        }
    }

    /// Content height for a value of `height` and similar, or `None` if it is automatic.
    pub fn css_height(&self, style: &Style, size: Size, sides: f32) -> Option<f32> {
        let height = match (size, self.cx.height) {
            (Size::Px(px), _) => px,
            (size, Some(base)) => size.resolve(base)?,
            _ => return None,
        };
        Some(if style.border_box {
            (height - sides).max(0.0)
        } else {
            height.max(0.0)
        })
    }

    /// Lays out a box on its own, with its border box at the given place and width.
    /// `height` is set when the container decides the height of the border box.
    pub fn boxed(
        &mut self,
        elem: Elem<'a>,
        x: f32,
        y: f32,
        width: f32,
        height: Option<f32>,
    ) -> Placed<'a> {
        self.laid += 1;
        let table = matches!(elem.style.display, Display::Table | Display::InlineTable);
        if table && !self.is_deep() {
            self.nesting += 1;
            let (from, owner) = (self.mark(), self.owner.take());
            self.reserve_box(elem);
            let mut placed = self.table(elem, x, y, width, height);
            self.owner = owner;
            self.nesting -= 1;
            // The offset of the table does not apply to what was noted before it.
            let (dx, dy) = self.offset(elem.style);
            let rect = Rect {
                x: placed.rect.x + dx,
                y: placed.rect.y + dy,
                ..placed.rect
            };
            self.set_box(elem, from, rect);
            self.hold_box(elem, from);
            placed.from = from;
            return placed;
        }
        let style = elem.style;
        let from = self.mark();
        self.reserve_box(elem);
        let fills = self.reserve(style);
        if let Some(picture) = self.picture(elem) {
            let size = self.picture_size(elem, picture, Some(self.cx.width), Some(width));
            let rect = Rect {
                x,
                y,
                width,
                height: height.unwrap_or(size.1),
            };
            self.put_picture(elem, rect);
            self.fill_boxes(fills, style, rect);
            self.set_box(elem, from, rect);
            self.finish_box(elem, from, fills, rect);
            let sides = sides(style, self.cx.width);
            let baseline = self.control_baseline(elem, sides.top, rect.height - along(sides));
            return Placed {
                elem,
                rect,
                from,
                to: self.mark(),
                fills,
                baseline,
                last_baseline: baseline,
            };
        }
        let area = self.reserve_area(elem);
        let sides = sides(style, self.cx.width);
        let min = self.css_height(style, style.min_height, along(sides));
        let max = self.css_height(style, style.max_height, along(sides));
        let own = self.css_height(style, style.height, along(sides));
        let cell = style.display == Display::TableCell;
        let forced = height.map(|height| (height - along(sides)).max(0.0));
        let limit = |mut height: f32| {
            if let Some(max) = max {
                height = height.min(max);
            }
            height.max(min.unwrap_or(0.0))
        };
        // The height of a table cell is only a minimum.
        let definite = forced.or(own.filter(|_| !cell).map(limit));

        let top = y + sides.top;
        let mut inner = Context::new(
            x + sides.left,
            top,
            (width - across(sides)).max(0.0),
            definite,
            elem.line_style(),
        );
        inner.min_height = min.unwrap_or(0.0);
        inner.lines = Some(style.rare().line_clamp).filter(|lines| *lines > 0);
        let outer = std::mem::replace(&mut self.cx, inner);
        let owner = self.owner.take();
        self.content(elem);
        self.end_line();
        self.draw_markers_from(0);
        self.commit();
        let inner = std::mem::replace(&mut self.cx, outer);
        self.owner = owner;

        let natural = inner.y.max(inner.floats.bottom()) - top;
        let content = match (definite, own) {
            (Some(height), _) => height,
            (None, Some(own)) => limit(natural.max(own)),
            (None, None) => limit(natural),
        };
        let rect = Rect {
            x,
            y,
            width,
            height: content + along(sides),
        };
        let down = if self.is_centered(elem) {
            (content - natural).max(0.0) / 2.0
        } else {
            0.0
        };
        if down > 0.0 {
            self.lower(elem, from, self.mark(), fills, down);
        }
        self.set_area(area, rect);
        self.set_box(elem, from, rect);
        self.fill_boxes(fills, style, rect);
        self.content_end = Some(top + natural + down + sides.bottom - style.border.bottom);
        self.finish_box(elem, from, fills, rect);
        Placed {
            elem,
            rect,
            from,
            to: self.mark(),
            fills,
            baseline: inner.baseline.map(|line| line - y + down),
            last_baseline: inner.last_baseline.map(|line| line - y + down),
        }
    }

    fn content(&mut self, elem: Elem<'a>) {
        let link = self.enter_link(elem);
        if elem.style.display == Display::ListItem {
            self.add_marker(elem);
        }
        self.nesting += 1;
        match elem.style.display {
            _ if self.is_deep() => self.children(elem),
            Display::Flex | Display::InlineFlex => self.flex(elem),
            Display::Grid | Display::InlineGrid => self.grid(elem),
            _ => self.children(elem),
        }
        self.nesting -= 1;
        self.link = link;
    }

    /// Prepares the bullet or number of a list item.
    fn add_marker(&mut self, elem: Elem<'a>) {
        let number = match self.counters.last_mut() {
            Some(next) => {
                let given = self
                    .doc
                    .element(elem.id)
                    .and_then(|e| e.attr("value")?.trim().parse::<i32>().ok());
                let number = given.unwrap_or(*next);
                *next = number.saturating_add(1);
                number
            }
            None => 1,
        };
        let rtl = elem.style.rtl;
        let text = elem.style.list_style.number(number);
        // The dot stands on the side of the text.
        let text = match elem.style.list_style {
            ListStyle::None => return,
            ListStyle::Disc | ListStyle::Circle | ListStyle::Square => text,
            _ if rtl => format!(".{text}"),
            _ => format!("{text}."),
        };
        self.cx.markers.push(Marker {
            text,
            style: elem.style,
            x: self.cx.left + if rtl { self.cx.width } else { 0.0 },
        });
    }
}
