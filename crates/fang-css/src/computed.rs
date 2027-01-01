//! Writes computed values as text, for scripts.

use crate::decor::{Filter, Shadow, Step};
use crate::font::Family;
use crate::style::{
    Align, Case, Clear, Display, Edges, Float, ItemAlign, Justify, LineHeight, ListStyle, Overflow,
    OverflowWrap, Position, Style, VerticalAlign, WhiteSpace, WordBreak,
};
use crate::value::{Color, Size};

fn number(value: f32) -> String {
    // Not more digits than other browsers show, and never "-0".
    let value = (f64::from(value) * 1e4).round() / 1e4;
    format!("{}", value + 0.0)
}

fn px(value: f32) -> String {
    format!("{}px", number(value))
}

fn color(color: Color) -> String {
    let Color { r, g, b, a } = color;
    match a {
        255 => format!("rgb({r}, {g}, {b})"),
        _ => {
            let a = (f32::from(a) / 255.0 * 1000.0).round() / 1000.0;
            format!("rgba({r}, {g}, {b}, {a})")
        }
    }
}

fn size(size: Size, auto: &str) -> String {
    match size {
        Size::Auto => auto.into(),
        Size::Px(value) => px(value),
        Size::Percent(part) => format!("{}%", number(part * 100.0)),
        Size::Calc(value, part) => {
            format!("calc({}% + {})", number(part * 100.0), px(value))
        }
        Size::MinContent => "min-content".into(),
        Size::MaxContent => "max-content".into(),
        Size::FitContent => "fit-content".into(),
    }
}

/// All four sides, or fewer if some are the same.
fn sides(edges: [String; 4]) -> String {
    let [top, right, bottom, left] = &edges;
    let count = match (left == right, top == bottom, top == right) {
        (true, true, true) => 1,
        (true, true, _) => 2,
        (true, ..) => 3,
        _ => 4,
    };
    edges[..count].join(" ")
}

fn each<T: Copy>(edges: &Edges<T>, write: impl Fn(T) -> String) -> [String; 4] {
    [edges.top, edges.right, edges.bottom, edges.left].map(write)
}

fn side<T: Copy>(edges: &Edges<T>, name: &str) -> Option<T> {
    Some(match name {
        "top" => edges.top,
        "right" => edges.right,
        "bottom" => edges.bottom,
        "left" => edges.left,
        _ => return None,
    })
}

fn display(display: Display) -> &'static str {
    match display {
        Display::None => "none",
        Display::Contents => "contents",
        Display::Block => "block",
        Display::FlowRoot => "flow-root",
        Display::ListItem => "list-item",
        Display::Inline => "inline",
        Display::InlineBlock => "inline-block",
        Display::Flex => "flex",
        Display::InlineFlex => "inline-flex",
        Display::Grid => "grid",
        Display::InlineGrid => "inline-grid",
        Display::Table => "table",
        Display::InlineTable => "inline-table",
        Display::TableRow => "table-row",
        Display::TableBody => "table-row-group",
        Display::TableHeader => "table-header-group",
        Display::TableFooter => "table-footer-group",
        Display::TableCell => "table-cell",
        Display::TableCaption => "table-caption",
        Display::TableColumn => "table-column",
        Display::TableColumnGroup => "table-column-group",
    }
}

fn justify(value: Justify) -> &'static str {
    match value {
        Justify::Normal => "normal",
        Justify::Start => "flex-start",
        Justify::Center => "center",
        Justify::End => "flex-end",
        Justify::Between => "space-between",
        Justify::Around => "space-around",
        Justify::Evenly => "space-evenly",
    }
}

fn item_align(value: ItemAlign) -> &'static str {
    match value {
        ItemAlign::Stretch => "normal",
        ItemAlign::Start => "flex-start",
        ItemAlign::Center => "center",
        ItemAlign::End => "flex-end",
        ItemAlign::Baseline => "baseline",
    }
}

fn seconds(value: f32) -> String {
    format!("{}s", number(value))
}

fn list<T>(items: &[T], empty: &str, write: impl Fn(&T) -> String) -> String {
    if items.is_empty() {
        return empty.into();
    }
    items.iter().map(write).collect::<Vec<_>>().join(", ")
}

/// The steps as one matrix. Percentages refer to the size of the box.
fn transform(style: &Style, (width, height): (f32, f32)) -> String {
    let steps = &style.decor().transform;
    if steps.is_empty() {
        return "none".into();
    }
    let mut all = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for step in steps {
        let [a, b, c, d] = step.matrix().unwrap_or([1.0, 0.0, 0.0, 1.0]);
        let (x, y) = match step {
            Step::Move(x, y) => (
                x.resolve(width).unwrap_or(0.0),
                y.resolve(height).unwrap_or(0.0),
            ),
            _ => (0.0, 0.0),
        };
        let [e, f, g, h, i, j] = all;
        all = [
            e * a + g * b,
            f * a + h * b,
            e * c + g * d,
            f * c + h * d,
            e * x + g * y + i,
            f * x + h * y + j,
        ];
    }
    format!("matrix({})", all.map(number).join(", "))
}

fn shadow(shadow: &Shadow) -> String {
    let sizes = [shadow.x, shadow.y, shadow.blur, shadow.spread].map(px);
    let inset = if shadow.inset { " inset" } else { "" };
    format!("{} {}{inset}", color(shadow.color), sizes.join(" "))
}

fn filter(filter: &Filter) -> String {
    match filter {
        Filter::Blur(radius) => format!("blur({})", px(*radius)),
        Filter::Opacity(value) => format!("opacity({})", number(*value)),
        Filter::Shadow(shadow) => {
            let sizes = [shadow.x, shadow.y, shadow.blur].map(px);
            format!("drop-shadow({} {})", color(shadow.color), sizes.join(" "))
        }
        // The names of the functions behind the numbers are not known any more.
        Filter::Colors(_) => "saturate(1)".into(),
    }
}

fn family(family: Family) -> String {
    family.names().to_string()
}

/// The value of a property in this style. `area` is the size of the box with padding and border,
/// if there is one. `None` for properties that Fang does not use.
pub fn computed(style: &Style, property: &str, area: Option<(f32, f32)>) -> Option<String> {
    let (rare, text) = (style.rare(), style.text());
    let own = |edges: &Edges<Size>, name: &str| side(edges, name).and_then(Size::px);
    // How much of the box is not content.
    let around = |one: &str, other: &str| {
        if style.border_box {
            return 0.0;
        }
        let one_side = |name| {
            own(&style.padding, name).unwrap_or(0.0) + side(&style.border, name).unwrap_or(0.0)
        };
        one_side(one) + one_side(other)
    };
    let has_size = style.display != Display::Inline;
    let area = area.filter(|_| has_size);
    let known = match property {
        "display" => display(style.display),
        "visibility" => match style.hidden {
            true => "hidden",
            false => "visible",
        },
        "position" => match style.position {
            Position::Static => "static",
            Position::Relative => "relative",
            Position::Absolute => "absolute",
            Position::Fixed => "fixed",
            Position::Sticky => "sticky",
        },
        "float" => match style.float {
            Float::None => "none",
            Float::Left => "left",
            Float::Right => "right",
        },
        "clear" => match style.clear {
            Clear::None => "none",
            Clear::Left => "left",
            Clear::Right => "right",
            Clear::Both => "both",
        },
        "overflow" | "overflow-x" | "overflow-y" => match style.overflow {
            Overflow::Visible => "visible",
            Overflow::Hidden => "hidden",
            Overflow::Scroll => "auto",
        },
        "box-sizing" => match style.border_box {
            true => "border-box",
            false => "content-box",
        },
        "direction" => match style.rtl {
            true => "rtl",
            false => "ltr",
        },
        "font-style" => match style.italic {
            true => "italic",
            false => "normal",
        },
        "text-align" => match style.align {
            Align::Start => "start",
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
            Align::End => "end",
        },
        "white-space" => match style.white_space {
            WhiteSpace::Normal => "normal",
            WhiteSpace::NoWrap => "nowrap",
            WhiteSpace::Pre => "pre",
            WhiteSpace::PreWrap => "pre-wrap",
            WhiteSpace::PreLine => "pre-line",
        },
        "text-overflow" => match style.ellipsis {
            true => "ellipsis",
            false => "clip",
        },
        "text-transform" => match text.case {
            Case::Unchanged => "none",
            Case::Upper => "uppercase",
            Case::Lower => "lowercase",
            Case::Capitalize => "capitalize",
        },
        "word-break" => match text.word_break {
            WordBreak::Normal => "normal",
            WordBreak::BreakAll => "break-all",
            WordBreak::KeepAll => "keep-all",
        },
        "overflow-wrap" | "word-wrap" => match text.overflow_wrap {
            OverflowWrap::Normal => "normal",
            OverflowWrap::BreakWord => "break-word",
            OverflowWrap::Anywhere => "anywhere",
        },
        "list-style-type" => match style.list_style {
            ListStyle::None => "none",
            ListStyle::Disc => "disc",
            ListStyle::Circle => "circle",
            ListStyle::Square => "square",
            ListStyle::Decimal => "decimal",
            ListStyle::LowerAlpha => "lower-alpha",
            ListStyle::UpperAlpha => "upper-alpha",
            ListStyle::LowerRoman => "lower-roman",
            ListStyle::UpperRoman => "upper-roman",
        },
        "border-collapse" => match style.border_collapse {
            true => "collapse",
            false => "separate",
        },
        "table-layout" => match style.table_fixed {
            true => "fixed",
            false => "auto",
        },
        "flex-direction" => match (rare.flex_column, rare.flex_reverse) {
            (false, false) => "row",
            (false, true) => "row-reverse",
            (true, false) => "column",
            (true, true) => "column-reverse",
        },
        "flex-wrap" => match rare.flex_wrap {
            true => "wrap",
            false => "nowrap",
        },
        "justify-content" => justify(rare.justify_content),
        "align-content" => justify(rare.align_content),
        "justify-items" => item_align(rare.justify_items),
        "align-items" => item_align(rare.align_items),
        "justify-self" => rare.justify_self.map_or("auto", item_align),
        "align-self" => rare.align_self.map_or("auto", item_align),
        "background-image" => "none",
        "pointer-events" => "auto",
        _ => "",
    };
    if !known.is_empty() {
        return Some(known.into());
    }
    let motion = style.motion();
    let (transitions, animations) = (
        motion.map_or(&[][..], |motion| &motion.transitions),
        motion.map_or(&[][..], |motion| &motion.animations),
    );
    let inset = |value: Size| size(value, "auto");
    Some(match property {
        "transform" => transform(style, area.unwrap_or_default()),
        "filter" => list(&style.decor().filters, "none", filter),
        "box-shadow" => list(&style.decor().shadows, "none", shadow),
        "transition-property" => list(transitions, "all", |t| t.property.to_string()),
        "transition-duration" => list(transitions, "0s", |t| seconds(t.timing.duration)),
        "transition-delay" => list(transitions, "0s", |t| seconds(t.timing.delay)),
        "animation-name" => list(animations, "none", |a| a.name.to_string()),
        "animation-duration" => list(animations, "0s", |a| seconds(a.timing.duration)),
        "animation-delay" => list(animations, "0s", |a| seconds(a.timing.delay)),
        "color" => color(style.color),
        "background-color" => color(style.background),
        "opacity" => number(style.opacity * style.decor().opacity),
        "font-size" => px(style.font_size),
        "font-family" => family(style.family),
        "font-weight" => style.weight.to_string(),
        "line-height" => match style.line_height {
            LineHeight::Normal => "normal".into(),
            LineHeight::Times(times) => px(times * style.font_size),
            LineHeight::Px(value) => px(value),
        },
        "letter-spacing" if text.letter_spacing == 0.0 => "normal".into(),
        "letter-spacing" => px(text.letter_spacing),
        "word-spacing" => px(text.word_spacing),
        "text-indent" => size(text.indent, "0px"),
        "text-decoration" | "text-decoration-line" => {
            let lines = [
                (style.underline, "underline"),
                (style.overline, "overline"),
                (style.line_through, "line-through"),
            ];
            let lines: Vec<_> = lines.iter().filter(|(on, _)| *on).map(|l| l.1).collect();
            match lines.is_empty() {
                true => "none".into(),
                false => lines.join(" "),
            }
        }
        "vertical-align" => match style.vertical_align {
            VerticalAlign::Baseline => "baseline".into(),
            VerticalAlign::Top => "top".into(),
            VerticalAlign::Middle => "middle".into(),
            VerticalAlign::Bottom => "bottom".into(),
            VerticalAlign::Raise(by) => px(by),
        },
        "width" => match area {
            Some((width, _)) => px((width - around("left", "right")).max(0.0)),
            None => size(style.width, "auto"),
        },
        "height" => match area {
            Some((_, height)) => px((height - around("top", "bottom")).max(0.0)),
            None => size(style.height, "auto"),
        },
        "min-width" => size(style.min_width, "0px"),
        "min-height" => size(style.min_height, "0px"),
        "max-width" => size(style.max_width, "none"),
        "max-height" => size(style.max_height, "none"),
        "margin" => sides(each(&style.margin, |value| size(value, "0px"))),
        "padding" => sides(each(&style.padding, |value| size(value, "0px"))),
        "border-width" => sides(each(&style.border, px)),
        "border-spacing" => format!(
            "{} {}",
            px(style.border_spacing.0),
            px(style.border_spacing.1)
        ),
        "z-index" => rare.z_index.map_or("auto".into(), |z| z.to_string()),
        "order" => rare.order.to_string(),
        "flex-grow" => number(rare.flex_grow),
        "flex-shrink" => number(rare.flex_shrink),
        "flex-basis" => size(rare.flex_basis, "auto"),
        "row-gap" => size(rare.row_gap, "normal"),
        "column-gap" => size(rare.column_gap, "normal"),
        "gap" => format!(
            "{} {}",
            size(rare.row_gap, "normal"),
            size(rare.column_gap, "normal")
        ),
        "aspect-ratio" => rare.aspect_ratio.map_or("auto".into(), number),
        "top" | "right" | "bottom" | "left" => inset(side(&rare.inset, property)?),
        _ => {
            let (kind, name) = property.split_once('-')?;
            match (kind, name.split_once('-')) {
                ("margin", None) => size(side(&style.margin, name)?, "0px"),
                ("padding", None) => size(side(&style.padding, name)?, "0px"),
                ("border", Some((name, "width"))) => px(side(&style.border, name)?),
                ("border", Some((name, "style"))) => match side(&style.border, name)? > 0.0 {
                    true => "solid".into(),
                    false => "none".into(),
                },
                ("border", Some((name, "color"))) => {
                    color(side(&style.border_color, name)?.unwrap_or(style.color))
                }
                _ => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use crate::{Stylesheet, Viewport, compute, computed};

    #[test]
    fn writes_values() {
        let view = Viewport {
            width: 100.0,
            height: 100.0,
        };
        let css = "p{color:red;background:rgba(0,0,0,.5);margin:1px 2px;padding:3px;\
                   border:1px solid;width:50%;font:italic bold 10px/1.5 arial;z-index:3;opacity:.5;\
                   position:absolute;left:10%;text-decoration:underline;transform:translate(50%) translateX(10px) scale(2);\
                   box-shadow:1px 2px 3px #000;transition:color 200ms,left 1s}";
        let doc = fang_html::parse("<p>");
        let styles = compute(&doc, &[Stylesheet::parse(css, view)], view);
        let style = styles.get(doc.find("p").unwrap());
        let area = Some((58.0, 20.0));
        for (name, expected) in [
            ("color", "rgb(255, 0, 0)"),
            ("background-color", "rgba(0, 0, 0, 0.502)"),
            ("margin", "1px 2px"),
            ("margin-left", "2px"),
            ("padding", "3px"),
            ("border-top-width", "1px"),
            ("border-left-color", "rgb(255, 0, 0)"),
            ("width", "50px"),
            ("height", "12px"),
            ("font-size", "10px"),
            ("font-weight", "700"),
            ("font-style", "italic"),
            ("line-height", "15px"),
            ("z-index", "3"),
            ("position", "absolute"),
            ("display", "block"),
            ("left", "10%"),
            ("top", "auto"),
            ("max-width", "none"),
            ("opacity", "0.5"),
            ("text-decoration-line", "underline"),
            ("transform", "matrix(2, 0, 0, 2, 39, 0)"),
            ("box-shadow", "rgb(0, 0, 0) 1px 2px 3px 0px"),
            ("filter", "none"),
            ("transition-duration", "0.2s, 1s"),
            ("transition-property", "color, left"),
            ("animation-name", "none"),
        ] {
            assert_eq!(
                computed(style, name, area).as_deref(),
                Some(expected),
                "{name}"
            );
        }
        assert_eq!(computed(style, "width", None).as_deref(), Some("50%"));
        assert_eq!(computed(style, "nothing-here", None), None);
    }
}
