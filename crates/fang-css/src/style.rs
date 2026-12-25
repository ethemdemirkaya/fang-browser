use crate::decor::{self, Decor, LineKind, Shadow, shadows};
use crate::font::{Family, Lang, weight_number};
use crate::grid::{Area, Line, Track, Tracks, areas, track_list};
use crate::parser::split;
use crate::value::{Color, Size, Units, length, number};
use crate::vector::{self, VectorValue};
use std::borrow::Cow;
use std::sync::Arc;

/// How a box takes part in layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    None,
    /// The element itself has no box, only its children do.
    Contents,
    Block,
    /// A block that keeps floats and margins inside.
    FlowRoot,
    ListItem,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    InlineTable,
    TableRow,
    TableBody,
    TableHeader,
    TableFooter,
    TableCell,
    TableCaption,
    TableColumn,
    TableColumnGroup,
}

impl Display {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "none" => Self::None,
            "contents" => Self::Contents,
            "block" => Self::Block,
            "flow-root" => Self::FlowRoot,
            "list-item" => Self::ListItem,
            "inline" => Self::Inline,
            "inline-block" => Self::InlineBlock,
            "flex" | "-webkit-flex" | "-webkit-box" => Self::Flex,
            "inline-flex" | "-webkit-inline-flex" | "-webkit-inline-box" => Self::InlineFlex,
            "grid" => Self::Grid,
            "inline-grid" => Self::InlineGrid,
            "table" => Self::Table,
            "inline-table" => Self::InlineTable,
            "table-row" => Self::TableRow,
            "table-row-group" => Self::TableBody,
            "table-header-group" => Self::TableHeader,
            "table-footer-group" => Self::TableFooter,
            "table-cell" => Self::TableCell,
            "table-caption" => Self::TableCaption,
            "table-column" => Self::TableColumn,
            "table-column-group" => Self::TableColumnGroup,
            _ => return None,
        })
    }

    /// The display of a floating or absolutely positioned box, which is never inline.
    fn blockified(self) -> Self {
        match self {
            Self::Inline | Self::InlineBlock => Self::Block,
            Self::InlineFlex => Self::Flex,
            Self::InlineGrid => Self::Grid,
            Self::InlineTable => Self::Table,
            other => other,
        }
    }

    /// Whether there is a single box that can be moved and mixed as a whole. Lines and rows of
    /// tables only hold others.
    pub fn is_box(self) -> bool {
        !matches!(
            self,
            Self::Inline
                | Self::Contents
                | Self::TableRow
                | Self::TableBody
                | Self::TableHeader
                | Self::TableFooter
        )
    }

    /// Whether a table can hold it as it is. Other things need a cell around them.
    pub fn is_in_table(self) -> bool {
        matches!(
            self,
            Self::None
                | Self::TableRow
                | Self::TableBody
                | Self::TableHeader
                | Self::TableFooter
                | Self::TableCell
                | Self::TableCaption
                | Self::TableColumn
                | Self::TableColumnGroup
        )
    }

    pub fn is_inline(self) -> bool {
        self != self.blockified()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// The side where lines begin.
    Start,
    Left,
    Center,
    Right,
    End,
}

/// How an inline element takes part in the ordering of mixed directions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bidi {
    Normal,
    Embed,
    Override,
    Isolate,
    IsolateOverride,
    /// Isolated, with the direction of its first letter.
    Plaintext,
}

/// `text-transform`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Unchanged,
    Upper,
    Lower,
    Capitalize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordBreak {
    Normal,
    BreakAll,
    KeepAll,
}

/// Whether a word that is too long for a line may be cut anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowWrap {
    Normal,
    BreakWord,
    /// Like `BreakWord`, and the box may also get narrower than its words.
    Anywhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhiteSpace {
    Normal,
    NoWrap,
    Pre,
    PreWrap,
    PreLine,
}

impl WhiteSpace {
    /// Keeps spaces as written.
    pub fn keeps_spaces(self) -> bool {
        matches!(self, Self::Pre | Self::PreWrap)
    }

    pub fn keeps_lines(self) -> bool {
        matches!(self, Self::Pre | Self::PreWrap | Self::PreLine)
    }

    /// Lines may be broken at spaces.
    pub fn wraps(self) -> bool {
        !matches!(self, Self::Pre | Self::NoWrap)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VerticalAlign {
    Baseline,
    Top,
    Middle,
    Bottom,
    /// Raises the baseline by this many pixels.
    Raise(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Float {
    None,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    None,
    Left,
    Right,
    Both,
}

/// Whether a new sheet of paper begins at some place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    Auto,
    Avoid,
    Always,
}

/// `break-before`, `break-after` and `break-inside`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Breaks {
    pub before: Break,
    pub after: Break,
    pub inside: Break,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    Visible,
    Hidden,
    /// `scroll` or `auto`.
    Scroll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListStyle {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

/// How free space is shared between items or lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Normal,
    Start,
    Center,
    End,
    Between,
    Around,
    Evenly,
}

/// Where an item goes inside its line or grid area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemAlign {
    Stretch,
    Start,
    Center,
    End,
    Baseline,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    Times(f32),
    Px(f32),
}

/// Values for the top, right, bottom and left side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}

impl<T: Copy> Edges<T> {
    pub const fn all(value: T) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    pub(crate) fn side(&mut self, name: &str) -> Option<&mut T> {
        match name {
            "top" => Some(&mut self.top),
            "right" => Some(&mut self.right),
            "bottom" => Some(&mut self.bottom),
            "left" => Some(&mut self.left),
            _ => None,
        }
    }
}

/// Final style of one element. Font sizes and most lengths are already in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub display: Display,
    pub color: Color,
    pub background: Color,
    pub font_size: f32,
    pub family: Family,
    /// From 1 to 1000, where 400 is normal and 700 is bold.
    pub weight: u16,
    pub lang: Lang,
    pub italic: bool,
    /// Text runs from right to left.
    pub rtl: bool,
    pub bidi: Bidi,
    pub underline: bool,
    pub overline: bool,
    pub line_through: bool,
    /// Colour of these lines.
    pub line_color: Color,
    /// Overflowing lines end with an ellipsis.
    pub ellipsis: bool,
    pub hidden: bool,
    pub white_space: WhiteSpace,
    pub align: Align,
    /// `<center>` and `align=center` also move child blocks, unlike `text-align`.
    pub align_blocks: bool,
    pub list_style: ListStyle,
    pub line_height: LineHeight,
    /// Of the inline elements around the text. Boxes have [`Decor::opacity`].
    pub opacity: f32,
    /// `width` and `height` include padding and border.
    pub border_box: bool,
    pub width: Size,
    pub height: Size,
    pub min_width: Size,
    pub min_height: Size,
    pub max_width: Size,
    pub max_height: Size,
    pub margin: Edges<Size>,
    pub padding: Edges<Size>,
    pub border: Edges<f32>,
    /// `None` is the text colour.
    pub border_color: Edges<Option<Color>>,
    pub vertical_align: VerticalAlign,
    pub float: Float,
    pub clear: Clear,
    pub position: Position,
    pub overflow: Overflow,
    pub border_collapse: bool,
    /// Horizontal and vertical `border-spacing`.
    pub border_spacing: (f32, f32),
    pub caption_bottom: bool,
    pub table_fixed: bool,
    text: Option<Arc<TextStyle>>,
    rare: Option<Box<Rare>>,
    decor: Option<Box<Decor>>,
}

/// Inherited values that few pages set. Parents and children share them.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub indent: Size,
    pub case: Case,
    pub word_break: WordBreak,
    pub overflow_wrap: OverflowWrap,
    pub shadows: Vec<Shadow>,
    /// Colour of the letters, if it is not the text colour.
    pub fill: Option<Color>,
    /// Look of the lines under, over and through the text.
    pub line_kind: LineKind,
    pub line_width: Option<f32>,
    /// Distance between the text and the line below it.
    pub line_offset: Option<f32>,
    /// How the shapes of a drawing are painted.
    pub vector: Vec<VectorValue>,
    /// Backgrounds are printed even if the person does not want that.
    pub exact: bool,
}

static PLAIN: TextStyle = TextStyle {
    letter_spacing: 0.0,
    word_spacing: 0.0,
    indent: Size::ZERO,
    case: Case::Unchanged,
    word_break: WordBreak::Normal,
    overflow_wrap: OverflowWrap::Normal,
    shadows: Vec::new(),
    fill: None,
    line_kind: LineKind::Solid,
    line_width: None,
    line_offset: None,
    vector: Vec::new(),
    exact: false,
};

/// Values that few elements set. They are stored apart to keep `Style` small.
#[derive(Clone, Debug, PartialEq)]
pub struct Rare {
    /// `top`, `right`, `bottom` and `left`.
    pub inset: Edges<Size>,
    pub z_index: Option<i32>,
    /// Width divided by height.
    pub aspect_ratio: Option<f32>,
    /// `appearance: none`: a check box or list is not drawn by the browser.
    pub plain: bool,
    /// `outline: none`: the page itself shows what has the focus.
    pub no_outline: bool,
    /// Only this many lines are shown, if it is not 0.
    pub line_clamp: u32,
    /// Main axis is vertical.
    pub flex_column: bool,
    pub flex_reverse: bool,
    pub flex_wrap: bool,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Size,
    pub order: i32,
    pub row_gap: Size,
    pub column_gap: Size,
    pub justify_content: Justify,
    pub align_content: Justify,
    pub justify_items: ItemAlign,
    pub align_items: ItemAlign,
    pub justify_self: Option<ItemAlign>,
    pub align_self: Option<ItemAlign>,
    pub columns: Tracks,
    pub rows: Tracks,
    pub auto_columns: Vec<Track>,
    pub auto_rows: Vec<Track>,
    pub areas: Vec<Area>,
    /// Automatic placement fills columns first.
    pub flow_column: bool,
    /// Start and end line.
    pub row: [Line; 2],
    pub column: [Line; 2],
    pub breaks: Breaks,
}

const NO_TRACKS: Tracks = Tracks {
    list: Vec::new(),
    repeat: Vec::new(),
    repeat_at: 0,
    fit: false,
    names: Vec::new(),
};

static COMMON: Rare = Rare {
    inset: Edges::all(Size::Auto),
    z_index: None,
    aspect_ratio: None,
    plain: false,
    no_outline: false,
    line_clamp: 0,
    flex_column: false,
    flex_reverse: false,
    flex_wrap: false,
    flex_grow: 0.0,
    flex_shrink: 1.0,
    flex_basis: Size::Auto,
    order: 0,
    row_gap: Size::ZERO,
    column_gap: Size::ZERO,
    justify_content: Justify::Normal,
    align_content: Justify::Normal,
    justify_items: ItemAlign::Stretch,
    align_items: ItemAlign::Stretch,
    justify_self: None,
    align_self: None,
    columns: NO_TRACKS,
    rows: NO_TRACKS,
    auto_columns: Vec::new(),
    auto_rows: Vec::new(),
    areas: Vec::new(),
    flow_column: false,
    row: [Line::Auto, Line::Auto],
    column: [Line::Auto, Line::Auto],
    breaks: Breaks {
        before: Break::Auto,
        after: Break::Auto,
        inside: Break::Auto,
    },
};

impl Style {
    pub const fn initial() -> Self {
        Self {
            display: Display::Inline,
            color: Color::BLACK,
            background: Color::TRANSPARENT,
            font_size: 16.0,
            family: Family::Serif,
            weight: 400,
            lang: Lang::NONE,
            italic: false,
            rtl: false,
            bidi: Bidi::Normal,
            underline: false,
            overline: false,
            line_through: false,
            line_color: Color::BLACK,
            ellipsis: false,
            hidden: false,
            white_space: WhiteSpace::Normal,
            align: Align::Start,
            align_blocks: false,
            list_style: ListStyle::Disc,
            line_height: LineHeight::Normal,
            opacity: 1.0,
            border_box: false,
            width: Size::Auto,
            height: Size::Auto,
            min_width: Size::Auto,
            min_height: Size::Auto,
            max_width: Size::Auto,
            max_height: Size::Auto,
            margin: Edges::all(Size::ZERO),
            padding: Edges::all(Size::ZERO),
            border: Edges::all(0.0),
            border_color: Edges::all(None),
            vertical_align: VerticalAlign::Baseline,
            float: Float::None,
            clear: Clear::None,
            position: Position::Static,
            overflow: Overflow::Visible,
            border_collapse: false,
            border_spacing: (0.0, 0.0),
            caption_bottom: false,
            table_fixed: false,
            text: None,
            rare: None,
            decor: None,
        }
    }

    /// Flex, grid and positioning values, or their defaults.
    pub fn rare(&self) -> &Rare {
        self.rare.as_deref().unwrap_or(&COMMON)
    }

    /// Pictures, corners, shadows and transforms, or their defaults.
    pub fn decor(&self) -> &Decor {
        self.decor.as_deref().unwrap_or(&decor::PLAIN)
    }

    /// Whether [`Style::decor`] has anything special.
    pub fn is_decorated(&self) -> bool {
        self.decor.is_some()
    }

    /// The same without anything behind the content.
    pub(crate) fn without_background(&self) -> Self {
        let mut style = self.clone();
        style.background = Color::TRANSPARENT;
        if let Some(decor) = &mut style.decor {
            decor.layers = Vec::new();
        }
        style
    }

    /// Spacing, line breaking and similar values.
    pub fn text(&self) -> &TextStyle {
        self.text.as_deref().unwrap_or(&PLAIN)
    }

    /// Makes the box and its text fit for paper: nothing stays in the window or moves with it,
    /// and without `backgrounds` only dark things on white are left.
    pub(crate) fn print(&mut self, backgrounds: bool) {
        match self.position {
            Position::Fixed => self.position = Position::Absolute,
            Position::Sticky => {
                self.position = Position::Relative;
                if let Some(rare) = &mut self.rare {
                    rare.inset = COMMON.inset;
                }
            }
            _ => {}
        }
        if backgrounds || self.text().exact {
            return;
        }
        self.background = Color::TRANSPARENT;
        if let Some(decor) = &mut self.decor {
            decor.layers = Vec::new();
            decor.shadows = Vec::new();
        }
        self.color = self.color.on_white();
        self.line_color = self.line_color.on_white();
        let text = self.text();
        if text.fill.is_some() || !text.shadows.is_empty() {
            let text = self.text_mut();
            text.shadows = Vec::new();
            // A background was seen through these letters.
            text.fill = text.fill.filter(|fill| fill.a > 0).map(Color::on_white);
        }
    }

    fn text_mut(&mut self) -> &mut TextStyle {
        Arc::make_mut(self.text.get_or_insert_with(|| Arc::new(PLAIN.clone())))
    }

    pub fn is_positioned(&self) -> bool {
        self.position != Position::Static
    }

    /// Taken out of the normal flow by `position`.
    pub fn is_absolute(&self) -> bool {
        matches!(self.position, Position::Absolute | Position::Fixed)
    }

    /// The cell that a table gets for content that is in none.
    pub(crate) fn cell(&self) -> Self {
        Self {
            display: Display::TableCell,
            ..self.child()
        }
    }

    /// Style of a child before any rule applies: inherited values are kept.
    /// Lines through text and opacity are not inherited in CSS but do affect descendants.
    fn child(&self) -> Self {
        Self {
            color: self.color,
            font_size: self.font_size,
            family: self.family,
            weight: self.weight,
            lang: self.lang,
            italic: self.italic,
            rtl: self.rtl,
            underline: self.underline,
            overline: self.overline,
            line_through: self.line_through,
            line_color: self.line_color,
            hidden: self.hidden,
            white_space: self.white_space,
            align: self.align,
            align_blocks: self.align_blocks,
            list_style: self.list_style,
            line_height: self.line_height,
            opacity: self.opacity,
            border_collapse: self.border_collapse,
            border_spacing: self.border_spacing,
            caption_bottom: self.caption_bottom,
            text: self.text.clone(),
            ..Self::initial()
        }
    }
}

/// Text of a `::before` or `::after` box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Content {
    None,
    Value(Box<str>),
}

/// A style while its declarations are being applied.
pub(crate) struct Draft {
    pub style: Style,
    pub content: Content,
    /// Sides with a visible `border-style`. The others get no width in the end.
    lines: Edges<bool>,
    /// The element asked for these lines itself: under, over and through the text.
    own_lines: [bool; 3],
    line_color: Option<Color>,
    /// `display: -webkit-box`, and whether its content runs down.
    /// `clip` and `clip-path` leave nothing of the box.
    clipped: [bool; 2],
    old_box: bool,
    old_column: bool,
    /// Kinds of these lines, and the opacity of the element itself.
    kinds: Edges<LineKind>,
    opacity: f32,
    /// Properties for [`decor::build`], in order.
    decor: Vec<(Box<str>, Box<str>)>,
    vector: Vec<(&'static str, Box<str>)>,
    units: Units,
}

/// What `initial` means for a property. Only for values that differ from "ignore it".
fn initial(name: &str) -> &'static str {
    match name {
        "color" => "black",
        "background" | "background-color" => "transparent",
        "display" => "inline",
        "position" => "static",
        "overflow" | "overflow-x" | "overflow-y" | "visibility" => "visible",
        "font-size" => "medium",
        "font-family" => "serif",
        "text-align" => "start",
        "direction" => "ltr",
        "text-overflow" => "clip",
        "text-indent" => "0",
        "vertical-align" => "baseline",
        "box-sizing" => "content-box",
        "border-collapse" => "separate",
        "list-style" | "list-style-type" => "disc",
        "opacity" => "1",
        "max-width"
        | "max-height"
        | "float"
        | "clear"
        | "border"
        | "border-top"
        | "border-right"
        | "border-bottom"
        | "border-left"
        | "border-style"
        | "text-decoration"
        | "text-decoration-line"
        | "text-shadow"
        | "text-transform"
        | "content" => "none",
        "font-weight" | "font-style" | "line-height" | "white-space" | "justify-content"
        | "align-content" | "letter-spacing" | "word-spacing" | "word-break" | "overflow-wrap"
        | "unicode-bidi" => "normal",
        "align-items" | "justify-items" => "stretch",
        "flex-direction" => "row",
        "flex-wrap" => "nowrap",
        "flex" => "0 1 auto",
        "flex-shrink" => "1",
        "flex-grow" | "order" => "0",
        _ if name.starts_with("margin") || name.starts_with("padding") => "0",
        _ if name.ends_with("gap") => "0",
        _ => "auto",
    }
}

fn is_inherited(name: &str) -> bool {
    name.starts_with("font")
        || name.starts_with("list-style")
        || matches!(
            name,
            "color"
                | "text-align"
                | "line-height"
                | "white-space"
                | "visibility"
                | "border-collapse"
                | "border-spacing"
                | "caption-side"
                | "direction"
                | "letter-spacing"
                | "overflow-wrap"
                | "print-color-adjust"
                | "text-indent"
                | "text-shadow"
                | "text-transform"
                | "text-underline-offset"
                | "-webkit-text-fill-color"
                | "word-break"
                | "word-spacing"
        )
}

/// Whether nothing is left of a box with this `clip` or `clip-path`. Pages hide texts for
/// screen readers like that. Other shapes are not supported.
fn is_empty_clip(value: &str, units: Units) -> bool {
    let Some((name, args)) = value.split_once('(') else {
        return false;
    };
    let args = args.trim_end().trim_end_matches(')');
    if name == "polygon" {
        let mut points = args.split(',').map(str::trim);
        let first = points.next();
        return points.all(|point| Some(point) == first);
    }
    let sizes = args.split([',', ' ']).filter(|word| !word.is_empty());
    let sizes: Vec<_> = sizes.map(|word| length(word, units)).collect();
    match (name, &sizes[..]) {
        ("rect", [Some(top), Some(right), Some(bottom), Some(left)]) => {
            let empty =
                |from: &Size, to: &Size| from.px().zip(to.px()).is_some_and(|(a, b)| a >= b);
            empty(top, bottom) || empty(left, right)
        }
        ("inset", [Some(Size::Percent(part)), ..]) => *part >= 0.5,
        ("circle", [Some(radius), ..]) => *radius == Size::ZERO || *radius == Size::Percent(0.0),
        _ => false,
    }
}

impl Draft {
    pub fn new(parent: &Style, units: Units) -> Self {
        Self {
            style: Style {
                // "medium"; counts only on sides that get a border style.
                border: Edges::all(3.0),
                ..parent.child()
            },
            content: Content::None,
            lines: Edges::all(false),
            own_lines: [false; 3],
            line_color: None,
            clipped: [false; 2],
            old_box: false,
            old_column: false,
            kinds: Edges::all(LineKind::Solid),
            opacity: 1.0,
            decor: Vec::new(),
            vector: Vec::new(),
            units,
        }
    }

    pub fn finish(mut self, parent: &Style) -> Style {
        for side in ["top", "right", "bottom", "left"] {
            if !self.lines.side(side).is_some_and(|line| *line) {
                set(self.style.border.side(side), Some(0.0));
            }
        }
        self.finish_old_box();
        let style = &mut self.style;
        if style.is_absolute() {
            style.float = Float::None;
        }
        let is_item = matches!(
            parent.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        );
        if style.is_absolute() || style.float != Float::None || is_item {
            style.display = style.display.blockified();
        }
        if style.display.is_inline() && style.display != Display::Inline
            || style.is_absolute()
            || style.float != Float::None
        {
            // Lines do not continue into these boxes.
            [style.underline, style.overline, style.line_through] = self.own_lines;
        }
        if self.own_lines.contains(&true) {
            style.line_color = self.line_color.unwrap_or(style.color);
        }
        let mut opacity = self.opacity;
        if self.clipped[0] && style.is_absolute() || self.clipped[1] {
            opacity = 0.0;
        }
        if !style.display.is_box() {
            style.opacity *= std::mem::replace(&mut opacity, 1.0);
        }
        style.decor = decor::build(&self.decor, self.kinds, opacity, style, parent, self.units);
        style.color_letters();
        let inherited = &parent.text().vector;
        if !self.vector.is_empty() || inherited.iter().any(|value| value.own) {
            style.text_mut().vector = vector::build(inherited, self.vector);
        }
        if style.text.as_deref() == Some(&PLAIN) {
            style.text = None;
        }
        if style.align_blocks && style.display == Display::Table {
            // <center> moves the table, not the text in its cells.
            (style.align, style.align_blocks) = (Align::Start, false);
        }
        self.style
    }

    /// `-webkit-box` is still used everywhere to show only the first lines of a text.
    fn finish_old_box(&mut self) {
        let clamp = self.style.rare().line_clamp > 0;
        let column = self.old_box && self.old_column;
        if column && clamp {
            self.style.display = match self.style.display {
                Display::InlineFlex => Display::InlineBlock,
                _ => Display::FlowRoot,
            };
        } else if column {
            self.rare().flex_column = true;
        } else if clamp {
            self.rare().line_clamp = 0;
        }
    }

    fn rare(&mut self) -> &mut Rare {
        self.style
            .rare
            .get_or_insert_with(|| Box::new(COMMON.clone()))
    }

    /// Copies one property from the parent.
    fn inherit(&mut self, name: &str, parent: &Style) {
        let style = &mut self.style;
        match name {
            "display" => style.display = parent.display,
            "color" => style.color = parent.color,
            "background" | "background-color" => style.background = parent.background,
            "font-size" => style.font_size = parent.font_size,
            "font-family" => style.family = parent.family,
            "font-weight" => style.weight = parent.weight,
            "font-style" => style.italic = parent.italic,
            "font" => {
                style.font_size = parent.font_size;
                style.family = parent.family;
                style.weight = parent.weight;
                style.italic = parent.italic;
                style.line_height = parent.line_height;
            }
            "line-height" => style.line_height = parent.line_height,
            "text-align" => {
                style.align = parent.align;
                style.align_blocks = parent.align_blocks;
            }
            "text-decoration" | "text-decoration-line" => {
                self.own_lines = [parent.underline, parent.overline, parent.line_through];
                [style.underline, style.overline, style.line_through] = self.own_lines;
                self.line_color = Some(parent.line_color);
            }
            "direction" => style.rtl = parent.rtl,
            "unicode-bidi" => style.bidi = parent.bidi,
            "text-overflow" => style.ellipsis = parent.ellipsis,
            "letter-spacing" => style.text_mut().letter_spacing = parent.text().letter_spacing,
            "word-spacing" => style.text_mut().word_spacing = parent.text().word_spacing,
            "text-indent" => style.text_mut().indent = parent.text().indent,
            "text-transform" => style.text_mut().case = parent.text().case,
            "text-shadow" => style.text_mut().shadows = parent.text().shadows.clone(),
            "-webkit-text-fill-color" => style.text_mut().fill = parent.text().fill,
            "word-break" => style.text_mut().word_break = parent.text().word_break,
            "overflow-wrap" => style.text_mut().overflow_wrap = parent.text().overflow_wrap,
            "print-color-adjust" => style.text_mut().exact = parent.text().exact,
            "visibility" => style.hidden = parent.hidden,
            "white-space" => style.white_space = parent.white_space,
            "vertical-align" => style.vertical_align = parent.vertical_align,
            "list-style" | "list-style-type" => style.list_style = parent.list_style,
            "box-sizing" => style.border_box = parent.border_box,
            "border-collapse" => style.border_collapse = parent.border_collapse,
            "border-spacing" => style.border_spacing = parent.border_spacing,
            "border-color" => style.border_color = parent.border_color,
            "width" => style.width = parent.width,
            "height" => style.height = parent.height,
            "min-width" => style.min_width = parent.min_width,
            "min-height" => style.min_height = parent.min_height,
            "max-width" => style.max_width = parent.max_width,
            "max-height" => style.max_height = parent.max_height,
            "margin" => style.margin = parent.margin,
            "padding" => style.padding = parent.padding,
            "overflow" => style.overflow = parent.overflow,
            "position" => style.position = parent.position,
            _ => {}
        }
    }

    pub fn apply(&mut self, name: &str, value: &str, parent: &Style, units: Units) {
        let units = Units {
            em: self.style.font_size,
            ..units
        };
        let name = &*physical(name, self.style.rtl);
        if name == "content" {
            // Strings keep their case.
            self.content = Content::Value(value.into());
            return;
        }
        if decor::is_decor(name) {
            // Addresses keep their case. The colour of a background is read below.
            self.decor.push((name.into(), value.into()));
            if name != "background" {
                return;
            }
        }
        if let Some(name) = vector::name(name) {
            self.vector.push((name, value.into()));
            return;
        }
        let lower = value.to_ascii_lowercase();
        let value = lower.as_str();
        match value {
            "inherit" => return self.inherit(name, parent),
            "unset" if is_inherited(name) => return self.inherit(name, parent),
            "initial" | "unset" => return self.apply(name, initial(name), parent, units),
            // Going back to the browser's own rule is not supported.
            "revert" | "revert-layer" => return,
            _ => {}
        }
        if !self.text_property(name, value, parent, units)
            && !self.box_property(name, value, units)
            && !self.border_property(name, value, units)
            && !self.flex_property(name, value, units)
        {
            self.grid_property(name, value, units);
        }
    }

    fn text_property(&mut self, name: &str, value: &str, parent: &Style, units: Units) -> bool {
        let style = &mut self.style;
        match name {
            "color" => style.color = Color::parse(value).unwrap_or(style.color),
            "background-color" => {
                style.background = match value {
                    "currentcolor" => style.color,
                    _ => Color::parse(value).unwrap_or(style.background),
                }
            }
            "background" => {
                let last = split(value, b',').pop().unwrap_or("");
                let color = words(last).into_iter().find_map(|word| match word {
                    "currentcolor" => Some(style.color),
                    _ => Color::parse(word),
                });
                style.background = color.unwrap_or(Color::TRANSPARENT);
            }
            "opacity" => {
                let part = match value.strip_suffix('%') {
                    Some(percent) => number(percent).map(|n| n / 100.0),
                    None => number(value),
                };
                if let Some(part) = part {
                    self.opacity = part.clamp(0.0, 1.0);
                }
            }
            "visibility" => style.hidden = matches!(value, "hidden" | "collapse"),
            "font-size" => {
                if let Some(size) = font_size(value, parent.font_size, units) {
                    style.font_size = size;
                }
            }
            "font-family" => style.family = Family::parse(value).unwrap_or(style.family),
            "font-weight" => {
                style.weight = font_weight(value, parent.weight).unwrap_or(style.weight);
            }
            "font-style" => {
                style.italic = value.starts_with("italic") || value.starts_with("oblique")
            }
            "font" => style.font(value, parent, units),
            "line-height" => style.set_line_height(value, units),
            "text-align" => {
                style.align = match value {
                    "center" | "-webkit-center" => Align::Center,
                    "right" | "-webkit-right" => Align::Right,
                    "left" | "-webkit-left" => Align::Left,
                    "start" | "justify" => Align::Start,
                    "end" => Align::End,
                    _ => return true,
                };
                style.align_blocks = value.starts_with('-');
            }
            "text-decoration" | "text-decoration-line" => {
                let words = words(value);
                let lines = ["underline", "overline", "line-through"];
                self.own_lines = lines.map(|line| words.contains(&line));
                style.underline = parent.underline || self.own_lines[0];
                style.overline = parent.overline || self.own_lines[1];
                style.line_through = parent.line_through || self.own_lines[2];
                let text = style.text_mut();
                text.line_kind = words
                    .iter()
                    .find_map(|word| line_kind(word))
                    .unwrap_or(LineKind::Solid);
                text.line_width = words.iter().find_map(|word| line_width(word, units));
                self.line_color = words.into_iter().find_map(Color::parse);
            }
            "text-decoration-style" => {
                style.text_mut().line_kind = line_kind(value).unwrap_or(LineKind::Solid);
            }
            "text-decoration-thickness" => style.text_mut().line_width = line_width(value, units),
            "text-underline-offset" => {
                let offset = length(value, units).and_then(|size| size.resolve(units.em));
                style.text_mut().line_offset = offset;
            }
            "text-shadow" => {
                // The colour may still change, but then the shadow usually has its own.
                if let Some(found) = shadows(value, units, style.color) {
                    style.text_mut().shadows = found;
                }
            }
            "-webkit-text-fill-color" => {
                style.text_mut().fill = Color::parse(value);
            }
            "text-decoration-color" => self.line_color = Color::parse(value),
            "lang" => style.lang = Lang::parse(value),
            "direction" => style.rtl = value == "rtl",
            "unicode-bidi" => {
                style.bidi = match value {
                    "embed" => Bidi::Embed,
                    "bidi-override" => Bidi::Override,
                    "isolate" | "-webkit-isolate" => Bidi::Isolate,
                    "isolate-override" => Bidi::IsolateOverride,
                    "plaintext" => Bidi::Plaintext,
                    _ => Bidi::Normal,
                }
            }
            "text-overflow" => style.ellipsis = value.contains("ellipsis"),
            "letter-spacing" => {
                if let Some(px) = spacing(value, units) {
                    style.text_mut().letter_spacing = px;
                }
            }
            "word-spacing" => {
                if let Some(px) = spacing(value, units) {
                    style.text_mut().word_spacing = px;
                }
            }
            "text-indent" => {
                // Words such as "hanging" are not supported.
                if let Some(size) = length(value, units) {
                    style.text_mut().indent = size;
                }
            }
            "text-transform" => {
                style.text_mut().case = match value {
                    "uppercase" => Case::Upper,
                    "lowercase" => Case::Lower,
                    "capitalize" => Case::Capitalize,
                    _ => Case::Unchanged,
                }
            }
            "print-color-adjust" => {
                let exact = value == "exact";
                if exact != style.text().exact {
                    style.text_mut().exact = exact;
                }
            }
            "word-break" => {
                let text = style.text_mut();
                text.word_break = match value {
                    "break-all" => WordBreak::BreakAll,
                    "keep-all" => WordBreak::KeepAll,
                    _ => WordBreak::Normal,
                };
                // An old name for `overflow-wrap`.
                if value == "break-word" {
                    text.overflow_wrap = OverflowWrap::Anywhere;
                }
            }
            "overflow-wrap" => {
                style.text_mut().overflow_wrap = match value {
                    "anywhere" => OverflowWrap::Anywhere,
                    "break-word" => OverflowWrap::BreakWord,
                    _ => OverflowWrap::Normal,
                }
            }
            "white-space" => {
                style.white_space = match value {
                    "normal" => WhiteSpace::Normal,
                    "nowrap" => WhiteSpace::NoWrap,
                    "pre" => WhiteSpace::Pre,
                    "pre-wrap" | "break-spaces" => WhiteSpace::PreWrap,
                    "pre-line" => WhiteSpace::PreLine,
                    _ => style.white_space,
                }
            }
            "list-style" | "list-style-type" => {
                let found = words(value).into_iter().find_map(|word| {
                    Some(match word {
                        "none" => ListStyle::None,
                        "disc" => ListStyle::Disc,
                        "circle" => ListStyle::Circle,
                        "square" => ListStyle::Square,
                        "decimal" | "decimal-leading-zero" => ListStyle::Decimal,
                        "lower-alpha" | "lower-latin" => ListStyle::LowerAlpha,
                        "upper-alpha" | "upper-latin" => ListStyle::UpperAlpha,
                        "lower-roman" => ListStyle::LowerRoman,
                        "upper-roman" => ListStyle::UpperRoman,
                        _ => return None,
                    })
                });
                style.list_style = found.unwrap_or(style.list_style);
            }
            "vertical-align" => {
                style.vertical_align = match value {
                    "baseline" => VerticalAlign::Baseline,
                    "top" | "text-top" => VerticalAlign::Top,
                    "middle" => VerticalAlign::Middle,
                    "bottom" | "text-bottom" => VerticalAlign::Bottom,
                    "sub" => VerticalAlign::Raise(-0.2 * parent.font_size),
                    "super" => VerticalAlign::Raise(0.33 * parent.font_size),
                    _ => match length(value, units) {
                        Some(Size::Px(px)) => VerticalAlign::Raise(px),
                        Some(Size::Percent(part)) => {
                            VerticalAlign::Raise(part * 1.2 * style.font_size)
                        }
                        _ => style.vertical_align,
                    },
                }
            }
            "border-collapse" => style.border_collapse = value == "collapse",
            "border-spacing" => {
                let sizes: Vec<f32> = words(value)
                    .into_iter()
                    .filter_map(|word| length(word, units)?.px())
                    .map(|px| px.max(0.0))
                    .collect();
                match sizes[..] {
                    [both] => style.border_spacing = (both, both),
                    [x, y] => style.border_spacing = (x, y),
                    _ => {}
                }
            }
            "caption-side" => style.caption_bottom = value == "bottom",
            "table-layout" => style.table_fixed = value == "fixed",
            _ => return false,
        }
        true
    }

    fn box_property(&mut self, name: &str, value: &str, units: Units) -> bool {
        let style = &mut self.style;
        let positive = |text: &str| match size(text, units)? {
            Size::Px(px) if px < 0.0 => None,
            Size::Percent(part) if part < 0.0 => None,
            size => Some(size),
        };
        let limit = |old: Size| match value {
            "none" => Size::Auto,
            _ => positive(value).unwrap_or(old),
        };
        let (start, end) = if style.rtl {
            ("right", "left")
        } else {
            ("left", "right")
        };
        let value = match value {
            "inline-start" => start,
            "inline-end" => end,
            _ => value,
        };
        match name {
            "display" => {
                style.display = Display::parse(value).unwrap_or(style.display);
                self.old_box = matches!(value, "-webkit-box" | "-webkit-inline-box");
            }
            "clip" => self.clipped[0] = is_empty_clip(value, units),
            "clip-path" => self.clipped[1] = is_empty_clip(value, units),
            "-webkit-box-orient" => {
                self.old_column = matches!(value, "vertical" | "block-axis");
            }
            "-webkit-line-clamp" => {
                let lines = value.parse().unwrap_or(0);
                if lines > 0 || self.style.rare.is_some() {
                    self.rare().line_clamp = lines;
                }
            }
            "box-sizing" => style.border_box = value == "border-box",
            "width" => style.width = limit(style.width),
            "height" => style.height = limit(style.height),
            "min-width" => style.min_width = limit(style.min_width),
            "min-height" => style.min_height = limit(style.min_height),
            "max-width" => style.max_width = limit(style.max_width),
            "max-height" => style.max_height = limit(style.max_height),
            "margin" => box_sides(&mut style.margin, value, |word| size(word, units)),
            "padding" => box_sides(&mut style.padding, value, |word| length(word, units)),
            "margin-block" | "margin-inline" => {
                axis(&mut style.margin, name, style.rtl, value, |word| {
                    size(word, units)
                });
            }
            "padding-block" | "padding-inline" => {
                axis(&mut style.padding, name, style.rtl, value, |word| {
                    length(word, units)
                });
            }
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
                set(style.margin.side(&name[7..]), size(value, units));
            }
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
                set(style.padding.side(&name[8..]), length(value, units));
            }
            "float" => {
                style.float = match value {
                    "left" => Float::Left,
                    "right" => Float::Right,
                    "none" => Float::None,
                    _ => style.float,
                }
            }
            "clear" => {
                style.clear = match value {
                    "left" => Clear::Left,
                    "right" => Clear::Right,
                    "both" => Clear::Both,
                    "none" => Clear::None,
                    _ => style.clear,
                }
            }
            "position" => {
                style.position = match value {
                    "static" => Position::Static,
                    "relative" => Position::Relative,
                    "absolute" => Position::Absolute,
                    "fixed" => Position::Fixed,
                    "sticky" | "-webkit-sticky" => Position::Sticky,
                    _ => style.position,
                }
            }
            "overflow" | "overflow-x" | "overflow-y" => {
                let kind = words(value).into_iter().map(|word| match word {
                    "auto" | "scroll" | "overlay" => Overflow::Scroll,
                    "hidden" | "clip" => Overflow::Hidden,
                    _ => Overflow::Visible,
                });
                // Both axes share one value, and scrolling must never hide content.
                let old = (name != "overflow").then_some(style.overflow);
                let all = kind.chain(old);
                style.overflow = all.max_by_key(|kind| *kind as u8).unwrap_or(style.overflow);
            }
            "top" | "right" | "bottom" | "left" => {
                if let Some(size) = size(value, units) {
                    set(self.rare().inset.side(name), Some(size));
                }
            }
            "inset" => box_sides(&mut self.rare().inset, value, |word| size(word, units)),
            "inset-block" | "inset-inline" => {
                let rtl = style.rtl;
                axis(&mut self.rare().inset, name, rtl, value, |word| {
                    size(word, units)
                });
            }
            "appearance" => self.rare().plain = value == "none",
            "outline" | "outline-style" | "outline-width" => {
                let off = words(value)
                    .iter()
                    .any(|word| matches!(*word, "none" | "0" | "0px"));
                if off || self.style.rare.is_some() {
                    self.rare().no_outline = off;
                }
            }
            "break-after" | "break-before" | "break-inside" => {
                let value = match value {
                    "auto" => Break::Auto,
                    "avoid" | "avoid-page" => Break::Avoid,
                    "always" | "all" | "page" | "left" | "right" | "recto" | "verso" => {
                        Break::Always
                    }
                    // For columns, which are not divided.
                    _ => return true,
                };
                if value == Break::Auto && self.style.rare.is_none() {
                    return true;
                }
                let breaks = &mut self.rare().breaks;
                *match name {
                    "break-after" => &mut breaks.after,
                    "break-before" => &mut breaks.before,
                    _ => &mut breaks.inside,
                } = value;
            }
            "z-index" => self.rare().z_index = number(value).map(|n| n as i32),
            "aspect-ratio" => {
                let text = value.trim_start_matches("auto").trim();
                let (width, height) = text.split_once('/').unwrap_or((text, "1"));
                self.rare().aspect_ratio = number(width)
                    .zip(number(height))
                    .map(|(width, height)| width / height)
                    .filter(|ratio| ratio.is_finite() && *ratio > 0.0);
            }
            _ => return false,
        }
        true
    }

    fn border_property(&mut self, name: &str, value: &str, units: Units) -> bool {
        let style = &mut self.style;
        let visible = |word: &str| match word {
            "none" | "hidden" => Some(false),
            _ => LineKind::parse(word).map(|_| true),
        };
        let color = |word: &str| match word {
            "currentcolor" => Some(None),
            _ => Color::parse(word).map(Some),
        };
        match name {
            "border" => {
                let (line, width, color) = border_line(value, units);
                self.lines = Edges::all(line.is_some());
                self.kinds = Edges::all(line.unwrap_or(LineKind::Solid));
                style.border = Edges::all(width);
                style.border_color = Edges::all(color);
            }
            "border-width" => box_sides(&mut style.border, value, |word| border(word, units)),
            "border-style" => {
                box_sides(&mut self.lines, value, visible);
                box_sides(&mut self.kinds, value, |word| {
                    Some(LineKind::parse(word).unwrap_or(LineKind::Solid))
                });
            }
            "border-color" => box_sides(&mut style.border_color, value, color),
            _ => {
                let mut parts = name.split('-').skip(1);
                let (side, kind) = (parts.next().unwrap_or(""), parts.next());
                if !name.starts_with("border-") || self.lines.side(side).is_none() {
                    return false;
                }
                match kind {
                    Some("width") => set(style.border.side(side), border(value, units)),
                    Some("style") => {
                        set(self.lines.side(side), visible(value));
                        set(self.kinds.side(side), LineKind::parse(value));
                    }
                    Some("color") => set(style.border_color.side(side), color(value)),
                    _ => {
                        let (line, width, color) = border_line(value, units);
                        set(self.lines.side(side), Some(line.is_some()));
                        set(self.kinds.side(side), line);
                        set(style.border.side(side), Some(width));
                        set(style.border_color.side(side), Some(color));
                    }
                }
            }
        }
        true
    }

    fn flex_property(&mut self, name: &str, value: &str, units: Units) -> bool {
        // Names are checked first, because `rare()` allocates.
        if !matches!(name, "flex" | "order" | "gap" | "row-gap" | "column-gap")
            && !name.starts_with("flex-")
            && !name.starts_with("justify-")
            && !name.starts_with("align-")
            && !name.starts_with("place-")
        {
            return false;
        }
        let rare = self.rare();
        let factor = |text: &str| number(text).map(|n| n.clamp(0.0, 1e6));
        match name {
            "order" => rare.order = number(value).map_or(0, |n| n as i32),
            "gap" => {
                let sizes: Vec<_> = words(value)
                    .into_iter()
                    .filter_map(|word| gap(word, units))
                    .collect();
                if let [row, ..] = sizes[..] {
                    rare.row_gap = row;
                    rare.column_gap = *sizes.get(1).unwrap_or(&row);
                }
            }
            "row-gap" => rare.row_gap = gap(value, units).unwrap_or(rare.row_gap),
            "column-gap" => rare.column_gap = gap(value, units).unwrap_or(rare.column_gap),
            "flex-direction" | "flex-wrap" | "flex-flow" => {
                if name != "flex-wrap" {
                    rare.flex_column = value.contains("column");
                    rare.flex_reverse =
                        value.contains("row-reverse") || value.contains("column-reverse");
                }
                if name != "flex-direction" {
                    rare.flex_wrap = value.contains("wrap") && !value.contains("nowrap");
                }
            }
            "flex-grow" => rare.flex_grow = factor(value).unwrap_or(rare.flex_grow),
            "flex-shrink" => rare.flex_shrink = factor(value).unwrap_or(rare.flex_shrink),
            "flex-basis" => rare.flex_basis = basis(value, units).unwrap_or(rare.flex_basis),
            "flex" => {
                let (mut numbers, mut size) = (Vec::new(), None);
                for word in words(value) {
                    match factor(word) {
                        Some(number) if numbers.len() < 2 => numbers.push(number),
                        _ => size = basis(word, units),
                    }
                }
                let (grow, shrink) = match value {
                    "none" => (0.0, 0.0),
                    "auto" => (1.0, 1.0),
                    _ => (
                        numbers.first().copied().unwrap_or(1.0),
                        numbers.get(1).copied().unwrap_or(1.0),
                    ),
                };
                (rare.flex_grow, rare.flex_shrink) = (grow, shrink);
                rare.flex_basis = match value {
                    "none" | "auto" => Size::Auto,
                    _ => size.unwrap_or(Size::ZERO),
                };
            }
            "justify-content" => rare.justify_content = justify(value),
            "align-content" => rare.align_content = justify(value),
            "justify-items" => {
                rare.justify_items = item_align(value).unwrap_or(ItemAlign::Stretch);
            }
            "align-items" => rare.align_items = item_align(value).unwrap_or(ItemAlign::Stretch),
            "justify-self" => rare.justify_self = item_align(value),
            "align-self" => rare.align_self = item_align(value),
            _ => {
                let mut parts = value.split_ascii_whitespace();
                let first = parts.next().unwrap_or("");
                let second = parts.next().unwrap_or(first);
                match name {
                    "place-content" => {
                        rare.align_content = justify(first);
                        rare.justify_content = justify(second);
                    }
                    "place-items" => {
                        rare.align_items = item_align(first).unwrap_or(ItemAlign::Stretch);
                        rare.justify_items = item_align(second).unwrap_or(ItemAlign::Stretch);
                    }
                    "place-self" => {
                        rare.align_self = item_align(first);
                        rare.justify_self = item_align(second);
                    }
                    _ => return false,
                }
            }
        }
        true
    }

    fn grid_property(&mut self, name: &str, value: &str, units: Units) {
        if !name.starts_with("grid") {
            return;
        }
        let rare = self.rare();
        match name {
            "grid-template-columns" => {
                rare.columns = Tracks::parse(value, units).unwrap_or(NO_TRACKS);
            }
            "grid-template-rows" => rare.rows = Tracks::parse(value, units).unwrap_or(NO_TRACKS),
            "grid-template-areas" => rare.areas = areas(value),
            "grid-auto-columns" => {
                rare.auto_columns = track_list(value, units).unwrap_or_default();
            }
            "grid-auto-rows" => rare.auto_rows = track_list(value, units).unwrap_or_default(),
            "grid-auto-flow" => rare.flow_column = value.contains("column"),
            "grid" | "grid-template" => {
                let end = crate::parser::find(value, b"/");
                let (rows, columns) = (&value[..end], value.get(end + 1..).unwrap_or(""));
                // Rows may contain area strings: "'a b' 40px 'c d' auto / 1fr 1fr".
                rare.areas = areas(rows);
                let mut sizes = String::new();
                for (at, part) in rows.split(['"', '\'']).enumerate() {
                    let between = at % 2 == 0;
                    if between && part.trim().is_empty() && at > 0 && !rare.areas.is_empty() {
                        sizes.push_str(" auto");
                    } else if between {
                        sizes.push(' ');
                        sizes.push_str(part.trim());
                    }
                }
                rare.rows = Tracks::parse(sizes.trim(), units).unwrap_or(NO_TRACKS);
                rare.columns = Tracks::parse(columns.trim(), units).unwrap_or(NO_TRACKS);
            }
            "grid-row" => rare.row = Line::pair(value),
            "grid-column" => rare.column = Line::pair(value),
            "grid-row-start" => rare.row[0] = Line::parse(value),
            "grid-row-end" => rare.row[1] = Line::parse(value),
            "grid-column-start" => rare.column[0] = Line::parse(value),
            "grid-column-end" => rare.column[1] = Line::parse(value),
            "grid-area" => {
                // row start / column start / row end / column end
                let lines: Vec<Line> = value.split('/').take(4).map(Line::parse).collect();
                let line = |at: usize, same: usize| match lines.get(at).or(lines.get(same)) {
                    Some(line) if at < lines.len() || matches!(line, Line::Area(_)) => line.clone(),
                    _ => Line::Auto,
                };
                let column = if lines.len() > 1 { 1 } else { 0 };
                rare.row = [line(0, 0), line(2, 0)];
                rare.column = [line(1, 0), line(3, column)];
            }
            _ => {}
        }
    }
}

impl Style {
    /// Letters that only show the picture behind them get one of its colours instead.
    fn color_letters(&mut self) {
        let is_cut = |layer: &&decor::Layer| layer.clip == decor::Area::Text;
        let layer = self.decor().layers.iter().find(is_cut);
        let color = match layer.map(|layer| &layer.picture) {
            Some(decor::Picture::Gradient(gradient)) => gradient.middle(),
            _ if self.decor().color_clip == decor::Area::Text => self.background,
            _ => return,
        };
        if self.text().fill.is_some_and(|fill| fill.a == 0) {
            self.text_mut().fill = Some(color);
        } else if self.color.a == 0 {
            self.color = color;
        }
    }

    fn set_line_height(&mut self, value: &str, units: Units) {
        if value == "normal" {
            self.line_height = LineHeight::Normal;
        } else if let Some(times) = number(value) {
            self.line_height = LineHeight::Times(times.clamp(0.0, 1000.0));
        } else {
            match length(value, units) {
                Some(Size::Px(px)) => self.line_height = LineHeight::Px(px.max(0.0)),
                Some(Size::Percent(part)) => self.line_height = LineHeight::Px(part * units.em),
                _ => {}
            }
        }
    }

    /// `font: [style] [weight] size[/line-height] family`
    fn font(&mut self, value: &str, parent: &Self, units: Units) {
        let mut rest = value;
        (self.weight, self.italic) = (400, false);
        while let Some((word, tail)) = rest.split_once(char::is_whitespace) {
            let (size, line) = word.split_once('/').unwrap_or((word, "normal"));
            if let Some(size) = font_size(size, parent.font_size, units) {
                self.font_size = size;
                self.set_line_height(line, Units { em: size, ..units });
                self.family = Family::parse(tail).unwrap_or(self.family);
                return;
            }
            match word {
                "italic" | "oblique" => self.italic = true,
                _ => self.weight = font_weight(word, parent.weight).unwrap_or(self.weight),
            }
            rest = tail.trim_start();
        }
    }
}

fn set<T>(target: Option<&mut T>, value: Option<T>) {
    if let (Some(target), Some(value)) = (target, value) {
        *target = value;
    }
}

fn size(text: &str, units: Units) -> Option<Size> {
    match text {
        "auto" => Some(Size::Auto),
        "min-content" | "-webkit-min-content" => Some(Size::MinContent),
        "max-content" | "-webkit-max-content" => Some(Size::MaxContent),
        "fit-content" | "-moz-fit-content" | "-webkit-fit-content" => Some(Size::FitContent),
        _ => length(text, units),
    }
}

fn font_weight(text: &str, parent: u16) -> Option<u16> {
    Some(match text {
        "normal" => 400,
        "bold" => 700,
        "bolder" => match parent {
            0..350 => 400,
            350..550 => 700,
            _ => parent.max(900),
        },
        "lighter" => match parent {
            0..550 => parent.min(100),
            550..750 => 400,
            _ => 700,
        },
        _ => return weight_number(text),
    })
}

/// A value of `letter-spacing` or `word-spacing`.
fn spacing(text: &str, units: Units) -> Option<f32> {
    match text {
        "normal" => Some(0.0),
        _ => length(text, units)?.px().filter(|px| px.is_finite()),
    }
}

/// Turns a name such as `margin-inline-start` into that of a real side.
fn physical(name: &str, rtl: bool) -> Cow<'_, str> {
    if !name.contains("-inline-") {
        return name.into();
    }
    let (start, end) = if rtl {
        ("-right", "-left")
    } else {
        ("-left", "-right")
    };
    let name = name.replace("-inline-start", start);
    let name = name.replace("-inline-end", end);
    match name.strip_prefix("inset-") {
        Some(side @ ("left" | "right")) => side.to_owned().into(),
        _ => name.into(),
    }
}

fn font_size(text: &str, parent: f32, units: Units) -> Option<f32> {
    Some(
        match text {
            "xx-small" => 9.0,
            "x-small" => 10.0,
            "small" => 13.0,
            "medium" => 16.0,
            "large" => 18.0,
            "x-large" => 24.0,
            "xx-large" => 32.0,
            "xxx-large" => 48.0,
            "smaller" => parent / 1.2,
            "larger" => parent * 1.2,
            _ => match length(
                text,
                Units {
                    em: parent,
                    ..units
                },
            )? {
                Size::Px(px) if px >= 0.0 => px,
                Size::Percent(part) if part >= 0.0 => part * parent,
                Size::Calc(px, part) => (px + part * parent).max(0.0),
                _ => return None,
            },
        }
        .min(1000.0),
    )
}

fn border(text: &str, units: Units) -> Option<f32> {
    match text {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => match length(text, units)? {
            Size::Px(px) => Some(px.max(0.0)),
            _ => None,
        },
    }
}

/// `border: 1px solid red`: the kind of a visible line, the width, and the colour.
fn border_line(text: &str, units: Units) -> (Option<LineKind>, f32, Option<Color>) {
    let words = words(text);
    let width = words.iter().find_map(|word| border(word, units));
    (
        words.iter().find_map(|word| LineKind::parse(word)),
        width.unwrap_or(3.0),
        words.iter().find_map(|word| Color::parse(word)),
    )
}

/// The style of a line through text.
fn line_kind(text: &str) -> Option<LineKind> {
    match text {
        "wavy" => Some(LineKind::Wavy),
        "solid" | "double" | "dotted" | "dashed" => LineKind::parse(text),
        _ => None,
    }
}

fn line_width(text: &str, units: Units) -> Option<f32> {
    let px = length(text, units)?.resolve(units.em)?;
    Some(px.clamp(0.0, 1000.0))
}

fn gap(text: &str, units: Units) -> Option<Size> {
    match text {
        "normal" => Some(Size::ZERO),
        _ => length(text, units).filter(|size| size.px().is_none_or(|px| px >= 0.0)),
    }
}

fn basis(text: &str, units: Units) -> Option<Size> {
    match text {
        "content" => Some(Size::MaxContent),
        _ => size(text, units),
    }
}

fn justify(text: &str) -> Justify {
    match text
        .trim_start_matches("safe ")
        .trim_start_matches("unsafe ")
    {
        "start" | "flex-start" | "left" => Justify::Start,
        "center" => Justify::Center,
        "end" | "flex-end" | "right" => Justify::End,
        "space-between" => Justify::Between,
        "space-around" => Justify::Around,
        "space-evenly" => Justify::Evenly,
        _ => Justify::Normal,
    }
}

/// `None` is `auto`: the container decides.
fn item_align(text: &str) -> Option<ItemAlign> {
    match text
        .trim_start_matches("safe ")
        .trim_start_matches("unsafe ")
    {
        "normal" | "stretch" => Some(ItemAlign::Stretch),
        "start" | "flex-start" | "self-start" | "left" => Some(ItemAlign::Start),
        "center" => Some(ItemAlign::Center),
        "end" | "flex-end" | "self-end" | "right" => Some(ItemAlign::End),
        "baseline" | "first baseline" | "last baseline" => Some(ItemAlign::Baseline),
        _ => None,
    }
}

/// Splits on spaces outside brackets.
pub(crate) fn words(text: &str) -> Vec<&str> {
    let mut depth = 0i32;
    text.split(|c: char| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth <= 0 && c.is_ascii_whitespace()
    })
    .filter(|word| !word.is_empty())
    .collect()
}

fn box_sides<T: Copy>(edges: &mut Edges<T>, text: &str, parse: impl Fn(&str) -> Option<T>) {
    let Some(values) = words(text)
        .into_iter()
        .map(parse)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let (top, right, bottom, left) = match values[..] {
        [a] => (a, a, a, a),
        [a, b] => (a, b, a, b),
        [a, b, c] => (a, b, c, b),
        [a, b, c, d] => (a, b, c, d),
        _ => return,
    };
    *edges = Edges {
        top,
        right,
        bottom,
        left,
    };
}

/// Sets the two sides of a property such as `margin-inline`.
fn axis<T: Copy>(
    edges: &mut Edges<T>,
    name: &str,
    rtl: bool,
    text: &str,
    parse: impl Fn(&str) -> Option<T>,
) {
    let values: Option<Vec<T>> = words(text).into_iter().map(parse).collect();
    let (start, end) = match values.as_deref() {
        Some([both]) => (*both, *both),
        Some([start, end]) => (*start, *end),
        _ => return,
    };
    if name.ends_with("inline") && rtl {
        (edges.left, edges.right) = (end, start);
    } else if name.ends_with("inline") {
        (edges.left, edges.right) = (start, end);
    } else {
        (edges.top, edges.bottom) = (start, end);
    }
}
