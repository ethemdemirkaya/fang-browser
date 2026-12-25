use super::*;
use fang_css::{Color, LineKind, Stylesheet};

const VIEW: Viewport = Viewport {
    width: 400.0,
    height: 300.0,
};

fn page(html: &str, css: &str) -> Page {
    let doc = fang_html::parse(html);
    let css = format!("body{{margin:0}} {css}");
    let styles = fang_css::compute(&doc, &[Stylesheet::parse(&css, VIEW)], VIEW);
    layout(&doc, &styles, &Fonts::new(), VIEW)
}

fn texts(page: &Page) -> Vec<(&str, f32, f32)> {
    page.items
        .iter()
        .filter_map(|item| match item {
            Item::Text {
                text, x, baseline, ..
            } => Some((&**text, *x, *baseline)),
            _ => None,
        })
        .collect()
}

fn fills(page: &Page) -> Vec<Rect> {
    page.items
        .iter()
        .filter_map(|item| match item {
            Item::Fill { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn collapses_spaces_and_wraps() {
    let found = page("<p>  a \n b<b> c</b>  </p>", "");
    assert_eq!(
        texts(&found).iter().map(|t| t.0).collect::<Vec<_>>(),
        ["a b", " c"]
    );
    let long = page(&"word ".repeat(100), "");
    let lines = texts(&long);
    assert!(lines.len() > 5);
    assert!(lines.iter().all(|line| !line.0.starts_with(' ')));
    let unbroken = page(&"x".repeat(500), "");
    assert!(texts(&unbroken).len() > 5);
}

#[test]
fn notes_how_full_lines_end() {
    let ends = |html: &str| -> Vec<End> {
        let found = page(html, "p{width:60px}");
        let ends = found.items.iter().filter_map(|item| match item {
            Item::Text { end, .. } => Some(*end),
            _ => None,
        });
        ends.collect()
    };
    let (line, space, nothing) = (End::Line, End::Space, End::Nothing);
    assert_eq!(ends("<p>aaaaaaa bbbbbbb"), [space, line]);
    assert_eq!(ends("<p>aaaaaaa <b>bbbbbbb</b>"), [space, line]);
    assert_eq!(ends("<p>aaaaaaa<br>bbbbbbb"), [line, line]);
    assert_eq!(ends("<p>aaaaaaa-bbbbbbb"), [nothing, line]);
    assert_eq!(ends("<p>aaa&shy;aaaa&shy;bbbbbbb"), [nothing, line]);
    assert_eq!(
        ends("<p style='overflow-wrap:anywhere'>aa aaaaaaaaaaaaaa"),
        [space, nothing, line]
    );
    assert_eq!(ends("<p>aa<p>bb"), [line, line]);
}

#[test]
fn collapses_margins() {
    let css = "div{background:red} p{margin:20px 0; line-height:10px}";
    let found = page("<div><p>a</p><p>b</p></div>", css);
    // The outer margins leave the box; the inner ones overlap.
    assert_eq!(
        fills(&found),
        [Rect {
            x: 0.0,
            y: 20.0,
            width: 400.0,
            height: 40.0
        }]
    );
    assert_eq!(found.height, 80.0);
}

#[test]
fn centers_blocks_and_text() {
    let css = "div{width:100px; margin:0 auto; padding:5px; border:1px solid; background:red}";
    let found = page("<div>a</div>", css);
    assert_eq!((fills(&found)[0].x, fills(&found)[0].width), (144.0, 112.0));
    assert_eq!(fills(&found).len(), 5);
    assert_eq!(texts(&found)[0].1, 150.0);
    let x = texts(&page("<center>a</center>", ""))[0].1;
    assert!((190.0..200.0).contains(&x));
}

#[test]
fn numbers_lists() {
    let found = page("<ol><li>a<ul><li>b</ul><li>c</ol>", "");
    let all: Vec<_> = texts(&found).iter().map(|t| t.0).collect();
    assert_eq!(all, ["1.", "a", "◦", "b", "2.", "c"]);
}

#[test]
fn finds_links_and_keeps_preformatted_lines() {
    let found = page("<a href=/x>go <b>on</b></a> no", "");
    assert_eq!(found.links.len(), 2);
    assert_eq!(found.links[0].1, found.links[1].1);
    assert!(found.links[0].0.contains(1.0, 5.0));
    let found = page("<pre>a  b\n  c\n</pre>", "");
    assert_eq!(texts(&found)[1].0, "  c");
}

#[test]
fn survives_deep_and_empty_pages() {
    page("", "");
    page(&"<div><b>".repeat(3000), "div{padding:1px; width:0}");
    page("<div>word", "div{width:0}");
    page("<br><br>x", "");
}

/// Position of the first text item that is equal to `text`.
fn find(page: &Page, text: &str) -> (f32, f32) {
    let all = texts(page);
    let found = all.iter().find(|item| item.0 == text);
    let found = found.unwrap_or_else(|| panic!("{text} is not in {all:?}"));
    (found.1, found.2)
}

const PLAIN: &str = "table{border-spacing:0} td{padding:0; font-size:8px; line-height:10px}";

#[test]
fn aligns_cells_in_columns() {
    let html = "<table><tr><td>a<td>b<tr><td>long word<td>c</table>";
    let found = page(html, PLAIN);
    assert_eq!(find(&found, "a").0, 0.0);
    assert_eq!(find(&found, "b").0, find(&found, "c").0);
    assert!(find(&found, "b").0 > 25.0);
    assert_eq!(find(&found, "a").1, find(&found, "b").1);
    assert_eq!(found.height, 20.0);
}

#[test]
fn sizes_columns() {
    let row = |cells: &str| {
        let css = format!("{PLAIN} td{{background:red}}");
        let html = format!("<table width=200>{cells}</table>");
        let widths = fills(&page(&html, &css));
        widths.iter().map(|rect| rect.width).collect::<Vec<_>>()
    };
    assert_eq!(row("<td width=50>a<td>b"), [50.0, 150.0]);
    assert_eq!(row("<td width=25%>a<td>b"), [50.0, 150.0]);
    assert_eq!(row("<td width=30>a<td width=10>b"), [150.0, 50.0]);
    assert_eq!(row("<col width=80><td>a<td>b"), [80.0, 120.0]);
    // Text wraps before the table gets wider than asked.
    let words = row(&format!("<td>{}<td>b", "word ".repeat(50)));
    assert!((words[0] + words[1] - 200.0).abs() < 0.1, "{words:?}");
    assert!(words[1] > 3.0);
    // Padding counts as part of the cell, but not of its CSS width.
    assert_eq!(row("<td style='width:50px;padding:0 5px'>a<td>b")[0], 60.0);
}

#[test]
fn spans_columns_and_rows() {
    let css = format!("{PLAIN} td{{background:red; vertical-align:top}}");
    let html = "<table><tr><td rowspan=2 width=20>a<td colspan=2>b\
                <tr><td width=30>c<td width=40>d</table>";
    let found = page(html, &css);
    let expected = [
        (0.0, 0.0, 20.0, 20.0),
        (20.0, 0.0, 70.0, 10.0),
        (20.0, 10.0, 30.0, 10.0),
        (50.0, 10.0, 40.0, 10.0),
    ];
    let cells: Vec<_> = fills(&found)
        .iter()
        .map(|rect| (rect.x, rect.y, rect.width, rect.height))
        .collect();
    assert_eq!(cells, expected);
}

#[test]
fn aligns_cell_content() {
    let row = |attributes: &str| {
        let html = format!("<table><tr height=50 {attributes}><td>a<td>b</table>");
        find(&page(&html, PLAIN), "a").1
    };
    let top = row("valign=top");
    assert_eq!(row("valign=bottom"), top + 40.0);
    assert_eq!(row(""), top + 20.0);
    // Baselines of different font sizes meet.
    let css = format!("{PLAIN} tr{{vertical-align:baseline}} i{{font-size:40px}}");
    let found = page("<table><tr><td>a<td><i>b</i></table>", &css);
    assert_eq!(find(&found, "a").1, find(&found, "b").1);
}

#[test]
fn draws_table_parts_in_order() {
    let css = format!(
        "{PLAIN} table{{background:#000001}} tbody{{background:#000002}} \
         tr{{background:#000003}} td{{background:#000004}}"
    );
    let found = page("<table><tr><td>a<td>b</table>", &css);
    let order: Vec<_> = found
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fill { color, .. } => Some(color.b),
            _ => None,
        })
        .collect();
    assert_eq!(order, [1, 2, 3, 4, 4]);
}

#[test]
fn collapses_borders_and_spaces_cells() {
    let left = |css: &str| {
        let css = format!("td{{border:1px solid; padding:0; width:10px}} {css}");
        let found = fills(&page("<table><td><td></table>", &css));
        found.iter().map(|rect| rect.x).fold(0.0, f32::max)
    };
    // The right border of the last cell.
    assert_eq!(left("table{border-spacing:4px}"), 4.0 + 12.0 + 4.0 + 11.0);
    assert_eq!(left("table{border-collapse:collapse}"), 12.0 - 1.0 + 11.0);
}

#[test]
fn places_captions_and_nested_tables() {
    let html = "<table><caption>top</caption><tr><td>a<table><td>b<td>c</table>d<td>e</table>f";
    let found = page(html, PLAIN);
    let y = |text| find(&found, text).1;
    assert!(y("top") < y("a") && y("a") < y("b") && y("b") < y("d") && y("d") < y("f"));
    assert_eq!(y("b"), y("c"));
    assert!(
        find(&found, "e").0 > find(&found, "c").0,
        "{:?}",
        texts(&found)
    );
    let html = "<table><caption align=bottom>under</caption><tr><td>a</table>";
    let found = page(html, PLAIN);
    assert!(find(&found, "under").1 > find(&found, "a").1);
}

#[test]
fn centers_old_tables() {
    let found = page("<center><table width=50%><td>a</table></center>", PLAIN);
    assert_eq!(find(&found, "a").0, 100.0);
    let found = page("<table align=center width=100><td>a</table>", PLAIN);
    assert_eq!(find(&found, "a").0, 150.0);
}

#[test]
fn survives_hostile_tables() {
    for html in [
        "<table><td colspan=999999999 rowspan=999999999>a<td colspan=-1>b<td colspan=x>c",
        "<table><tr><td rowspan=0>a<tr><tr><td>b",
        "<table width=99999999999999999999999999999999999999999999><td width=1e9%>a",
        "<table><tr></table><table></table><table><caption></table><table><col span=99999999>",
        "<table cellspacing=1e30 cellpadding=1e30><td>a",
        "<table><td width=0%><td width=100%>x<td width=100%>y<td>z",
        "<div style='display:table-cell'>a</div><div style='display:table-row'>b</div>",
    ] {
        assert!(page(html, "").height.is_finite(), "{html}");
    }
    let row = format!("<tr>{}", "<td colspan=1000>a<td>b".repeat(3));
    page(&format!("<table>{}", row.repeat(2000)), "");
    page(&"<table><td>a".repeat(500), "");
    page(&"<table><td><b>".repeat(500), "td{width:50%; padding:1em}");
}

#[test]
fn applies_heights() {
    let heights = |css: &str, html: &str| {
        let css = format!("div{{background:red}} p{{margin:20px 0; line-height:10px}} {css}");
        let found = page(html, &css);
        (fills(&found)[0].height, found.height)
    };
    assert_eq!(heights("div{height:50px}", "<div><p>a</div>"), (50.0, 70.0));
    assert_eq!(heights("div{height:50px}", "<div></div>"), (50.0, 50.0));
    assert_eq!(heights("div{min-height:50px}", "<div>").0, 50.0);
    assert_eq!(heights("div{max-height:5px}", "<div><p>a").0, 5.0);
    let css = "div{height:50px; padding:10px; border:1px solid}";
    assert_eq!(heights(css, "<div>").0, 72.0);
    let css = format!("{css} div{{box-sizing:border-box}}");
    assert_eq!(heights(&css, "<div>").0, 50.0);
    // Percentages need a parent with a known height.
    assert_eq!(
        heights("div{height:50%}", "<div>a").0,
        heights("", "<div>a").0
    );
    let css = "html,body{height:100%} div{height:50%}";
    assert_eq!(heights(css, "<div>").0, 150.0);
}

#[test]
fn places_inline_blocks() {
    let css = "i{display:inline-block; width:50px; height:20px; background:red} \
               body{font-size:10px; line-height:10px}";
    let found = page("<p>a <i></i><i></i> b", css);
    let boxes = fills(&found);
    assert_eq!(boxes[1].x, boxes[0].x + 50.0);
    // An empty box stands on the baseline of the text.
    assert_eq!(boxes[0].y + 20.0, find(&found, "a ").1);
    let found = page(&"<i>x</i>".repeat(10), css);
    assert_eq!(fills(&found)[8].x, 0.0);
    assert!(fills(&found)[8].y >= 20.0);
    // Shrinks to its content.
    let css = "i{display:inline-block; padding:5px; background:red}";
    let width = fills(&page("<i>abc</i>", css))[0].width;
    assert!((20.0..60.0).contains(&width), "{width}");
}

#[test]
fn keeps_words_together_across_elements() {
    let found = page("<p style='width:60px'>aaa bbb<b>ccc</b>", "");
    let (b, c) = (find(&found, "bbb"), find(&found, "ccc"));
    assert_eq!((b.0, b.1), (0.0, c.1));
    let found = page("<p style='width:30px'>one-two", "");
    assert_eq!(find(&found, "two").0, 0.0);
    let found = page("<p style='width:30px;white-space:nowrap'>one two one", "");
    assert_eq!(texts(&found).len(), 1);
    // A very narrow box does not turn into one letter per line.
    let found = page("<p style='width:5px'>word", "");
    assert_eq!(texts(&found).len(), 1);
}

#[test]
fn draws_behind_inline_elements() {
    let css = "code{background:red; padding:0 5px; margin:0 3px}";
    let found = page("a<code>b</code>c", css);
    let area = fills(&found)[0];
    assert_eq!(area.x, find(&found, "a").0 + page_width("a") + 3.0);
    assert_eq!(find(&found, "b").0, area.x + 5.0);
    assert_eq!(find(&found, "c").0, area.x + area.width + 3.0);
    // Two lines, two areas.
    let html = "<p style='width:60px'><code>word word word</code>";
    assert!(fills(&page(html, css)).len() >= 2);
}

fn page_width(text: &str) -> f32 {
    let style = fang_css::Style::initial();
    Fonts::new().width(crate::flow::font(&style), text)
}

#[test]
fn hides_overflow() {
    let css = "div{overflow:hidden; height:36px; width:50px; line-height:20px} \
               b{display:block; height:100px; width:100px; background:red}";
    let found = page("<div>one<br>two<br>three</div><p>next", css);
    assert_eq!(texts(&found).iter().filter(|text| text.2 < 40.0).count(), 2);
    let seen = |html: &str| seen(&page(html, css));
    assert_eq!(seen("<div><b></b></div>"), [(0.0, 0.0, 50.0, 36.0)]);
    // Also what is positioned inside, but not what belongs to a box outside.
    let html = "<div POS><b style='position:absolute; top:30px'></b></div>";
    let inside = html.replace("POS", "style='position:relative'");
    assert_eq!(seen(&inside), [(0.0, 30.0, 50.0, 6.0)]);
    assert_eq!(seen(html), [(0.0, 30.0, 100.0, 100.0)]);
    // In one direction only.
    let html = "<div style='overflow:visible; overflow-x:clip'><b></b></div>";
    assert_eq!(seen(html), [(0.0, 0.0, 50.0, 100.0)]);
}

/// The visible parts of all filled areas.
fn seen(page: &Page) -> Vec<(f32, f32, f32, f32)> {
    let mut out = Vec::new();
    for (at, item) in page.items.iter().enumerate() {
        if let Item::Fill { rect, .. } = item {
            let rect = rect.intersect(&page.clip_of(at));
            if rect.width > 0.0 && rect.height > 0.0 {
                out.push((rect.x, rect.y, rect.width, rect.height));
            }
        }
    }
    out
}

#[test]
fn scrolls_boxes() {
    let css = "div{overflow:auto; width:100px; height:50px; padding-bottom:10px}
               b{display:block; height:100px; background:red} a{display:block}
               i{position:absolute; top:80px; width:5px; height:5px; background:red}";
    let mut found = page(
        "<p style='margin:0; height:20px'></p><div><b></b><a href=x>link</a></div>end",
        css,
    );
    // The box keeps its size and gets a scroll bar.
    assert_eq!(
        seen(&found),
        [(0.0, 20.0, 100.0, 60.0), (92.0, 20.0, 8.0, 28.125)]
    );
    assert!(find(&found, "end").1 < 100.0 && found.height < 101.0);
    assert!(found.areas().next().is_none());
    assert_eq!(found.can_scroll(50.0, 30.0), (false, true));
    assert_eq!(found.can_scroll(50.0, 90.0), (false, false));
    assert_eq!(found.wheel(50.0, 30.0, -10.0), None);
    let (node, to) = found.wheel(50.0, 30.0, 1000.0).unwrap();
    found.scroll_box(node, to);
    assert_eq!(found.can_scroll(50.0, 30.0), (true, false));
    // The space below the content is part of it.
    let (area, link) = found.areas().next().unwrap();
    assert_eq!(area.y + area.height, 70.0);
    assert_eq!(found.uncover(link, area), None);
    found.scroll_box(node, (0.0, 0.0));
    let link_area = found.links[0].0;
    let (_, to) = found.uncover(link, link_area).unwrap();
    assert_eq!(to.1, link_area.y + link_area.height - 80.0);
    // The bar can be pulled.
    let (_, down, held) = found.bar_at(95.0, 25.0).unwrap();
    assert_eq!((down, held), (true, 5.0));
    let to = found.pull_bar(node, true, 1000.0).unwrap();
    found.scroll_box(node, to);
    assert_eq!(found.can_scroll(50.0, 30.0), (true, false));
    assert!(found.bar_at(95.0, 25.0).is_none() && found.bar_at(95.0, 75.0).is_some());

    // Positioned boxes scroll only if they belong to the box.
    let html = |own: &str| format!("<div style='{own}'><b></b><i></i></div>");
    for (own, y) in [("", 80.0), ("position:relative", 60.0)] {
        let mut found = page(&html(own), css);
        let (node, _) = found.wheel(5.0, 5.0, 1.0).unwrap();
        found.scroll_box(node, (0.0, 20.0));
        let mark = seen(&found).into_iter().find(|area| area.2 == 5.0);
        assert_eq!(
            mark.map(|area| area.1),
            (y < 60.0 || own.is_empty()).then_some(y)
        );
    }
}

#[test]
fn scrolls_to_the_side_and_in_boxes_inside() {
    let css = "div{overflow:hidden auto; height:50px} p{margin:0; width:100px; overflow-x:auto}
               b{display:block; width:300px; height:200px; background:red}";
    let mut found = page("<div><p><b></b></p></div>", css);
    let (outer, _) = found.wheel(5.0, 5.0, 10.0).unwrap();
    found.scroll_box(outer, (50.0, 170.0));
    // The inner box has a bar at its lower edge, and only that one moves to the side.
    let (inner, down, _) = found.bar_at(5.0, 45.0).unwrap();
    assert!(!down && inner != outer);
    let to = found.pull_bar(inner, false, 1000.0).unwrap();
    assert_eq!(to, (200.0, 0.0));
    found.scroll_box(inner, to);
    let red = fills(&found)[0];
    assert_eq!((red.x, red.y), (-200.0, -150.0));
}

#[test]
fn hides_the_bars_of_hidden_boxes() {
    for css in ["visibility:hidden", "opacity:0"] {
        let css = format!("div{{overflow:auto; height:50px; {css}}} p{{height:900px}}");
        let found = page("<div><p></p></div>", &css);
        assert_eq!(fills(&found), []);
        assert!(found.wheel(5.0, 5.0, 10.0).is_none());
    }
}

#[test]
fn scrolls_boxes_in_groups() {
    let css = "main{transform:scale(2); transform-origin:0 0; opacity:.5; width:100px}
               div{overflow:auto; height:50px; border-radius:9px} a{display:block; height:80px;
               background:red} a+a{background:blue}";
    let html = "<main><div><a href=x></a><a href=y></a></div></main>";
    let mut found = page(html, css);
    // Links are where the person sees them, and the box is twice as large there.
    let areas = |found: &Page| -> Vec<Rect> { found.areas().map(|(area, _)| area).collect() };
    assert_eq!(areas(&found), [area(0.0, 0.0, 200.0, 100.0)]);
    assert!(found.can_scroll(150.0, 90.0).1 && !found.can_scroll(150.0, 110.0).1);
    let (node, _) = found.wheel(150.0, 90.0, 10.0).unwrap();
    found.scroll_box(node, (0.0, 60.0));
    assert_eq!(
        areas(&found),
        [area(0.0, 0.0, 200.0, 40.0), area(0.0, 40.0, 200.0, 60.0)]
    );
    let bounds = found.items.iter().filter_map(|item| match item {
        Item::Open(group) => Some(group.bounds),
        _ => None,
    });
    let bounds: Vec<_> = bounds.collect();
    assert_eq!(bounds, [area(0.0, 0.0, 100.0, 50.0); 2]);
    // Nobody can scroll what is in an invisible group.
    let css = css.replace("opacity:.5", "opacity:0");
    assert!(page(html, &css).wheel(5.0, 5.0, 10.0).is_none());
}

#[test]
fn moves_fixed_boxes_with_turned_ones() {
    let css = "main{transform:rotate(9deg); height:900px} b{position:fixed; top:0; left:0; \
               width:9px; height:9px; background:red}";
    let mut found = page("<main><b></b></main>", css);
    assert!(!found.moves_with_view());
    let old = fills(&found);
    found.follow(200.0, 400.0, 300.0);
    assert_eq!(fills(&found), old);
}

#[test]
fn keeps_fixed_boxes_in_the_window() {
    let css = "header{position:fixed; top:0; width:100%; height:20px; background:red}
               main{height:2000px}";
    let mut found = page("<header><label>x</label></header><main></main>", css);
    assert_eq!(found.height, 2000.0);
    for scroll in [500.0, 0.0, 33.0] {
        found.follow(scroll, 400.0, 300.0);
        assert_eq!(seen(&found), [(0.0, scroll, 400.0, 20.0)]);
        assert_eq!(found.areas().next().unwrap().0.y, scroll);
    }
    // They do not make the page longer.
    let found = page("<header style='top:290px'></header>x", css);
    assert!(found.height < 30.0);
}

#[test]
fn holds_sticky_boxes() {
    let css =
        "div{height:200px} b{position:sticky; top:10px; display:block; height:20px; background:red}
               i{display:block; height:50px}";
    let mut found = page("<div><i></i><b></b></div><main style='height:2000px'>", css);
    let mut at = |scroll| {
        found.follow(scroll, 400.0, 300.0);
        fills(&found)[0].y
    };
    assert_eq!([at(0.0), at(40.0), at(100.0)], [50.0, 50.0, 110.0]);
    // Not further than the box around it.
    assert_eq!([at(180.0), at(1000.0), at(0.0)], [180.0, 180.0, 50.0]);

    let html =
        "<div style='overflow:auto; height:100px'><i></i><b></b><i style='height:500px'></i>";
    let mut found = page(html, css);
    let (node, _) = found.wheel(5.0, 5.0, 10.0).unwrap();
    found.scroll_box(node, (0.0, 300.0));
    found.follow(0.0, 400.0, 300.0);
    assert_eq!(fills(&found)[0].y, 10.0);
    // At the lower edge.
    let html = "<main style='height:900px'></main><b style='top:auto; bottom:0'></b>";
    let mut found = page(html, css);
    found.follow(100.0, 400.0, 300.0);
    assert_eq!(fills(&found)[0].y, 380.0);
}

#[test]
fn shows_generated_text() {
    let css = "p::before{content:'>> '} p::after{content:'!'; color:red}";
    let found = page("<p>a", css);
    let all: String = texts(&found).iter().map(|item| item.0).collect();
    assert_eq!(all, ">> a!");
}

#[test]
fn aligns_vertically_in_lines() {
    let found = page(
        "a<sup>b</sup><sub>c</sub><b style='vertical-align:5px'>d</b>",
        "",
    );
    let y = |text| find(&found, text).1;
    assert!(y("b") < y("a") && y("c") > y("a"));
    assert_eq!(y("d"), y("a") - 5.0);
}

#[test]
fn marks_lists_by_style() {
    let markers = |html: &str| {
        let found = page(html, "ul{list-style:none}");
        let all = texts(&found);
        all.iter()
            .map(|text| text.0.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(markers("<ul><li>a"), ["a"]);
    assert_eq!(
        markers("<ol start=27 type=a><li>x<li value=3>y"),
        ["aa.", "x", "c.", "y"]
    );
    assert_eq!(markers("<ol type=I start=1994><li>x"), ["MCMXCIV.", "x"]);
    assert_eq!(markers("<ol start=2147483647><li><li>").len(), 2);
}

struct Fixed(f32, f32);

impl crate::Images for Fixed {
    fn size(&self, _: fang_dom::NodeId) -> Option<(f32, f32)> {
        Some((self.0, self.1))
    }
}

/// The areas of all pictures. Every picture is 200 by 100 pixels, or unknown.
fn pictures(html: &str, css: &str, known: bool) -> Vec<Rect> {
    let doc = fang_html::parse(html);
    let css = format!("body{{margin:0}} {css}");
    let styles = fang_css::compute(&doc, &[Stylesheet::parse(&css, VIEW)], VIEW);
    let images: &dyn crate::Images = if known {
        &Fixed(200.0, 100.0)
    } else {
        &crate::NoImages
    };
    let page = crate::layout_with_images(&doc, &styles, &Fonts::new(), VIEW, images);
    page.items
        .iter()
        .filter_map(|item| match item {
            Item::Image { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect()
}

#[test]
fn sizes_pictures() {
    let size = |attributes: &str, css: &str, known| {
        let found = pictures(&format!("<img {attributes}>"), css, known);
        found.first().map(|rect| (rect.width, rect.height))
    };
    assert_eq!(size("", "", true), Some((200.0, 100.0)));
    assert_eq!(size("width=50", "", true), Some((50.0, 25.0)));
    assert_eq!(size("height=50", "", true), Some((100.0, 50.0)));
    assert_eq!(size("width=30 height=40", "", true), Some((30.0, 40.0)));
    assert_eq!(size("", "img{width:50%}", true), Some((200.0, 100.0)));
    assert_eq!(size("", "img{max-height:10px}", true), Some((20.0, 10.0)));
    let css = "body{width:100px} img{max-width:100%; height:auto}";
    assert_eq!(size("", css, true), Some((100.0, 50.0)));
    // The attributes reserve the space until the picture arrives.
    assert_eq!(
        size("width=400 height=100", css, false),
        Some((100.0, 25.0))
    );
    assert_eq!(size("", "", false), None);
    let css = "img{padding:5px; border:1px solid}";
    let found = pictures("<img>", css, true)[0];
    assert_eq!((found.x, found.width), (6.0, 200.0));
}

#[test]
fn places_pictures() {
    let found = pictures("<img><img><img>", "body{line-height:0}", true);
    assert_eq!((found[1].x, found[1].y), (200.0, 0.0));
    assert_eq!((found[2].x, found[2].y), (0.0, 100.0));
    let css = "img{display:block; margin:0 auto}";
    assert_eq!(pictures("<img>", css, true)[0].x, 100.0);
    // A table cell gets as wide as its picture, unless the picture may shrink.
    let html = "<table style='width:100px'><td><img></table>";
    assert_eq!(pictures(html, "", true)[0].width, 200.0);
    let found = pictures(html, "img{max-width:100%}", true)[0].width;
    assert!(found < 100.0, "{found}");
    let hidden = pictures(
        "<img>",
        "body{overflow:hidden} img{visibility:hidden}",
        true,
    );
    assert_eq!(hidden, []);
    for css in [
        "img{width:0;height:0}",
        "img{aspect-ratio:1/0; width:1e30px}",
    ] {
        pictures("<img width=0 height=0><img width=9e99>", css, false);
    }
}

#[test]
fn shows_text_for_missing_pictures() {
    let found = page("<a href=/x><img alt='a cat'></a>", "");
    assert_eq!(texts(&found)[0].0, "a cat");
    let found = page("<a href=/x><img width=10 height=10 alt=x></a>", "");
    assert_eq!(texts(&found), []);
    assert_eq!(found.links.len(), 1);
}

/// Every control is 40 times 10 pixels large and has a line of text in the middle.
struct Controls;

impl Images for Controls {
    fn size(&self, _: NodeId) -> Option<(f32, f32)> {
        None
    }

    fn control(&self, _: NodeId, _: &Style, _: &Fonts) -> Option<Control> {
        Some(Control {
            width: 40.0,
            height: 10.0,
            is_line: true,
        })
    }
}

/// The places of controls, and the page with the names of its clickable areas.
fn controls(html: &str, css: &str) -> (Vec<Rect>, Page, Vec<(String, Rect)>) {
    let doc = fang_html::parse(html);
    let css = format!(
        "body{{margin:0; font-size:8px; line-height:10px}} \
         input,button{{margin:0; border:0; padding:0; box-sizing:content-box; \
         font:8px/10px serif}} {css}"
    );
    let styles = fang_css::compute(&doc, &[Stylesheet::parse(&css, VIEW)], VIEW);
    let page = layout_with_images(&doc, &styles, &Fonts::new(), VIEW, &Controls);
    let rects = page.items.iter().filter_map(|item| match item {
        Item::Image { rect, .. } => Some(*rect),
        _ => None,
    });
    let areas = page.links.iter().map(|(area, node)| {
        let name = doc.element(*node).map_or("", |element| &*element.name);
        (name.to_owned(), *area)
    });
    let (rects, areas) = (rects.collect(), areas.collect());
    (rects, page, areas)
}

#[test]
fn places_controls() {
    let size = |css: &str| {
        let found = controls("<input>", css).0[0];
        (found.x, found.y, found.width, found.height)
    };
    assert_eq!(size(""), (0.0, 0.0, 40.0, 10.0));
    assert_eq!(size("input{padding:1px 2px}"), (2.0, 1.0, 40.0, 10.0));
    let css = "input{padding:0 5px; width:100%; height:30px; box-sizing:border-box}";
    assert_eq!(size(css), (5.0, 0.0, 390.0, 30.0));
    // Blocks do not get wider on their own, but items of a flex box do.
    assert_eq!(size("input{display:block}"), (0.0, 0.0, 40.0, 10.0));
    let css = "body{display:flex; flex-direction:column} input{padding:5px}";
    assert_eq!(size(css), (5.0, 5.0, 390.0, 10.0));
    let css = "body{display:flex; height:50px} input{flex:1}";
    assert_eq!(size(css), (0.0, 0.0, 400.0, 50.0));
    let css = "body{display:grid; grid-template-rows:50px} input{padding:5px}";
    assert_eq!(size(css), (5.0, 5.0, 390.0, 40.0));
}

#[test]
fn lines_text_up_with_controls() {
    let (found, page, _) = controls("a<input>", "input{height:30px}");
    // The text of the control is in its middle, and so is the text beside it.
    assert_eq!(found[0].y, 0.0);
    let (_, plain, _) = controls("a", "");
    assert_eq!(texts(&page)[0].2, texts(&plain)[0].2 + 10.0);
    // Boxes in the same row of a flex box that become higher later.
    let html = "<button>a</button><p>";
    let css = "body{display:flex} p{margin:0; height:40px; width:5px}";
    let (_, page, areas) = controls(html, css);
    let (_, plain, _) = controls("<button>a</button>", "");
    assert_eq!(texts(&page)[0].2, texts(&plain)[0].2 + (40.0 - 10.0) / 2.0);
    assert_eq!((areas[0].0.as_str(), areas[0].1.height), ("button", 40.0));
}

#[test]
fn keeps_buttons_small() {
    let (_, page, areas) = controls("<button>a</button>", "button{display:block; height:30px}");
    let (_, plain, _) = controls("a", "");
    assert!(areas[0].1.width < 10.0 && areas[0].1.height == 30.0);
    assert_eq!(texts(&page)[0].2, texts(&plain)[0].2 + 10.0);
    let css = "button{width:100px; padding:10px}";
    let (_, _, areas) = controls("<button>a</button>", css);
    assert_eq!((areas[0].1.width, areas[0].1.height), (120.0, 30.0));
}

#[test]
fn knows_what_can_be_clicked() {
    let html = "<label>a <input></label><a>b</a><input style='visibility:hidden'>\
                <a href=/ style='display:block; height:20px'><b>c</b></a>";
    let (_, _, areas) = controls(html, "");
    let names: Vec<_> = areas.iter().map(|area| area.0.as_str()).collect();
    assert_eq!(names, ["input", "label", "a", "a"]);
    assert_eq!((areas[2].1.width, areas[2].1.height), (400.0, 20.0));
}

#[test]
fn hides_the_text_of_closed_details() {
    let html =
        "<details><summary>a</summary>b<p>c</details><details open><summary></summary>d</details>";
    let found = page(html, "");
    let all: Vec<_> = texts(&found).iter().map(|t| t.0).collect();
    assert_eq!(all, ["▸ ", "a", "▾", "d"]);
}

const FLOATS: &str = "b{float:left; width:100px; height:30px; background:red} \
    b.r{float:right} p{margin:0; font-size:8px; line-height:10px} .c{clear:both}";

#[test]
fn flows_text_around_floats() {
    let html = format!("<b></b><b class=r></b><p>{}", "word ".repeat(100));
    let found = page(&html, FLOATS);
    assert_eq!((fills(&found)[0].x, fills(&found)[1].x), (0.0, 300.0));
    let lines = texts(&found);
    // Three lines fit beside the floats, the others use the full width.
    assert!(lines[..3].iter().all(|line| line.1 == 100.0));
    assert!(lines[3..].iter().all(|line| line.1 == 0.0));
    assert!(lines[3].0.len() > lines[2].0.len() + 10);
}

#[test]
fn boxes_as_wide_as_their_content_have_room_for_floats() {
    let css = "section{float:left;clear:left;line-height:20px} \
               i{float:right;width:20px;height:20px;background:red}";
    for word in ["DİĞER", "SICAK", "wide", "x", "Merhaba", "1234567"] {
        let found = page(&format!("<section>{word} <i></i></section>"), css);
        assert_eq!(fills(&found)[0].y, 0.0, "{word}");
    }
}

#[test]
fn stacks_and_clears_floats() {
    let found = page(&"<b></b>".repeat(5), FLOATS);
    let places: Vec<_> = fills(&found).iter().map(|rect| (rect.x, rect.y)).collect();
    assert_eq!(places[3..], [(300.0, 0.0), (0.0, 30.0)]);
    assert_eq!(found.height, 60.0);
    let found = page("<b></b><p>x<p class=c>y", FLOATS);
    assert_eq!(find(&found, "x").0, 100.0);
    assert_eq!(find(&found, "y").0, 0.0);
    assert!(find(&found, "y").1 > 30.0);
    let html = "<b></b>x<br clear=all><p>y";
    assert!(find(&page(html, FLOATS), "y").1 > 30.0);
}

#[test]
fn contains_floats_only_in_their_own_context() {
    let height = |css: &str| {
        let css = format!("{FLOATS} div{{border-bottom:1px solid}} {css}");
        fills(&page("<div><b></b></div>", &css))
            .iter()
            .find(|rect| rect.height == 1.0)
            .unwrap()
            .y
    };
    assert_eq!(height(""), 0.0);
    assert_eq!(height("div{overflow:hidden}"), 30.0);
    assert_eq!(height("div{display:flow-root}"), 30.0);
    assert_eq!(
        height("div::after{content:''; display:block; clear:both}"),
        30.0
    );
}

#[test]
fn puts_blocks_beside_floats() {
    let css = format!("{FLOATS} div{{overflow:hidden; background:blue}}");
    let place = |html: &str| {
        let found = fills(&page(html, &css));
        // Floats are painted after the backgrounds of blocks.
        (found[0].x, found[0].y, found[0].width)
    };
    assert_eq!(place("<b></b><div>a</div>"), (100.0, 0.0, 300.0));
    let html = "<b></b><div style='width:350px'>a</div>";
    assert_eq!(place(html), (0.0, 30.0, 350.0));
}

#[test]
fn moves_floats_below_a_full_line() {
    let html = format!("<p>{}<b></b> more", "x".repeat(98));
    let found = page(&html, FLOATS);
    assert_eq!(fills(&found)[0].y, 10.0);
    assert_eq!(find(&found, "more").0, 100.0);
}

#[test]
fn survives_many_floats() {
    page(&"<b>x</b> word ".repeat(3000), FLOATS);
    page(
        &"<b>x".repeat(300),
        "b{float:left; margin:-5px; width:200%}",
    );
    page("<b>x</b>word", "b{float:left; width:1e30px; height:1e30px}");
}

#[test]
fn moves_relative_boxes() {
    let css = "p{margin:0; line-height:20px} .r{position:relative; left:10px; top:5px}";
    let plain = page("<p>a<p>b", css);
    let moved = page("<p class=r>a<p>b", css);
    let (before, after) = (find(&plain, "a"), find(&moved, "a"));
    assert_eq!((after.0, after.1), (before.0 + 10.0, before.1 + 5.0));
    assert_eq!(find(&moved, "b"), find(&plain, "b"));
    let moved = page("a<b class=r>b</b>", css);
    assert_eq!(find(&moved, "b").1, find(&moved, "a").1 + 5.0);
}

#[test]
fn places_absolute_boxes() {
    let place = |css: &str| {
        let css = format!(
            "div{{position:relative; margin:50px; padding:10px; height:100px; \
             border:1px solid}} b{{position:absolute; width:20px; height:20px; \
             background:red; {css}}}"
        );
        let found = page("<div>text<b></b></div>after", &css);
        let area = *fills(&found).last().unwrap();
        assert_eq!(find(&found, "after").0, 0.0);
        (area.x, area.y, area.width, area.height)
    };
    // The padding box of the parent starts at 51 and is 298 by 120 pixels.
    assert_eq!(place("left:0; top:0"), (51.0, 51.0, 20.0, 20.0));
    assert_eq!(place("right:5px; bottom:5px"), (324.0, 146.0, 20.0, 20.0));
    let (x, y, ..) = place("left:50%; top:100%");
    assert_eq!((x, y), (200.0, 171.0));
    assert_eq!(
        place("inset:10px; width:auto; height:auto"),
        (61.0, 61.0, 278.0, 100.0)
    );
    let (x, y, ..) = place("inset:0; margin:auto");
    assert_eq!((x, y), (190.0, 101.0));
    // Without insets it stays where it would have been.
    let (x, y, ..) = place("");
    assert!(x > 70.0 && y == 61.0, "{x} {y}");
    let (x, y, ..) = place("position:fixed; right:0; bottom:0");
    assert_eq!((x, y), (380.0, 280.0));
}

#[test]
fn stacks_positioned_boxes() {
    let css = "b{position:absolute; width:9px; height:9px} \
               .a{background:#000001; z-index:2} .b{background:#000002} \
               .c{background:#000003; z-index:-1} p{background:#000004; margin:0}";
    let found = page("<b class=a></b><b class=b></b><b class=c></b><p>x", css);
    let order: Vec<_> = found
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fill { color, .. } => Some(color.b),
            _ => None,
        })
        .collect();
    assert_eq!(order, [3, 4, 2, 1]);
}

#[test]
fn places_fixed_boxes_inside_of_fixed_ones() {
    let css = "div{position:fixed; top:20px} p{position:fixed; top:50px; left:7px; margin:0; \
               width:30px; height:10px; background:red}";
    let found = page("<div><section><p></p></section></div>", css);
    let rect = fills(&found)[0];
    assert_eq!((rect.x, rect.y), (7.0, 50.0));
    // A low z-index inside does not put it below the outer box.
    let css =
        css.to_owned() + "div{z-index:3; background:lime; height:9px; width:9px} p{z-index:2}";
    let found = page("<div><p></p></div><i>x</i>", &css);
    assert_eq!(fills(&found)[1].width, 30.0);
    page(&"<div style=position:fixed>".repeat(5000), "");
}

#[test]
fn moves_absolute_boxes_with_their_cell() {
    let css = "td{height:100px; vertical-align:bottom} i{position:absolute}";
    let found = page("<table><td>a<i>b</i></table>", css);
    assert_eq!(find(&found, "b").1, find(&found, "a").1);
}

/// Boxes of all `<b>` elements in a 400 pixel wide flex or grid container.
fn boxes(container: &str, html: &str, css: &str) -> Vec<(f32, f32, f32, f32)> {
    let css = format!("div{{{container}}} b{{background:red; font-size:0; {css}}}");
    fills(&page(&format!("<div>{html}</div>"), &css))
        .iter()
        .map(|rect| (rect.x, rect.y, rect.width, rect.height))
        .collect()
}

#[test]
fn grows_and_shrinks_flex_items() {
    let widths = |html: &str, css: &str| -> Vec<f32> {
        let found = boxes("display:flex; height:10px", html, css);
        found.iter().map(|item| item.2).collect()
    };
    let html = "<b></b><b style='flex-grow:3'></b>";
    assert_eq!(widths(html, "flex:1"), [100.0, 300.0]);
    assert_eq!(widths(html, "width:100px; flex-grow:1"), [150.0, 250.0]);
    assert_eq!(widths("<b></b><b></b>", "width:400px"), [200.0, 200.0]);
    let html = "<b></b><b style='flex-shrink:0'></b>";
    assert_eq!(widths(html, "width:300px"), [100.0, 300.0]);
    let html = "<b style='max-width:50px'></b><b></b>";
    assert_eq!(widths(html, "flex:1"), [50.0, 350.0]);
    let html = "<b style='min-width:300px'></b><b></b>";
    assert_eq!(widths(html, "flex:1"), [300.0, 100.0]);
    assert_eq!(widths("<b></b>", "flex:0 0 25%"), [100.0]);
}

#[test]
fn justifies_and_aligns_flex_items() {
    let place = |container: &str, css: &str| {
        let container = format!("display:flex; height:50px; {container}");
        let css = format!("width:100px; height:10px; {css}");
        let found = boxes(&container, "<b></b><b></b>", &css);
        (found[0].0, found[1].0, found[0].1)
    };
    assert_eq!(place("", ""), (0.0, 100.0, 0.0));
    assert_eq!(place("justify-content:center", ""), (100.0, 200.0, 0.0));
    assert_eq!(place("justify-content:flex-end", ""), (200.0, 300.0, 0.0));
    assert_eq!(
        place("justify-content:space-between", ""),
        (0.0, 300.0, 0.0)
    );
    assert_eq!(
        place("justify-content:space-around", ""),
        (50.0, 250.0, 0.0)
    );
    assert_eq!(place("flex-direction:row-reverse", ""), (300.0, 200.0, 0.0));
    assert_eq!(
        place("gap:20px; align-items:center", ""),
        (0.0, 120.0, 20.0)
    );
    assert_eq!(place("align-items:end", ""), (0.0, 100.0, 40.0));
    assert_eq!(place("", "margin-left:auto"), (100.0, 300.0, 0.0));
    assert_eq!(place("", "margin:auto 0"), (0.0, 100.0, 20.0));
}

#[test]
fn stretches_and_wraps_flex_items() {
    let html = "<b style='height:30px'></b><b></b>";
    let found = boxes("display:flex", html, "width:50px");
    assert_eq!(found[1], (50.0, 0.0, 50.0, 30.0));
    let css = "width:150px; height:10px";
    let html = "<b></b><b></b><b></b>";
    let found = boxes("display:flex; flex-wrap:wrap; gap:5px", html, css);
    assert_eq!((found[1].0, found[1].1), (155.0, 0.0));
    assert_eq!((found[2].0, found[2].1), (0.0, 15.0));
    let found = boxes("display:flex; min-height:80px", "<b></b>", "width:9px");
    assert_eq!(found[0].3, 80.0);
}

#[test]
fn lays_out_flex_columns() {
    let html = "<b></b><b></b>";
    let column = "display:flex; flex-direction:column; height:100px";
    let found = boxes(column, html, "height:10px");
    assert_eq!(found[1], (0.0, 10.0, 400.0, 10.0));
    assert_eq!(boxes(column, html, "flex:1")[1], (0.0, 50.0, 400.0, 50.0));
    let centered = format!("{column}; justify-content:center; align-items:center; gap:10px");
    let found = boxes(&centered, html, "height:10px; width:100px");
    assert_eq!(found[0], (150.0, 35.0, 100.0, 10.0));
    let reversed = "display:flex; flex-direction:column-reverse";
    let found = boxes(reversed, html, "height:10px");
    assert_eq!((found[0].1, found[1].1), (10.0, 0.0));
}

#[test]
fn makes_flex_items_from_text() {
    let css = "div{display:flex; justify-content:space-between} i{order:-1}";
    let found = page("<div> one <b>two</b> <i>three</i></div>", css);
    let names: Vec<_> = texts(&found).iter().map(|text| text.0).collect();
    assert_eq!(names, ["three", "one", "two"]);
    assert!(find(&found, "two").0 > 350.0);
}

#[test]
fn places_grid_items() {
    let grid = "display:grid; grid-template-columns:100px 1fr; gap:10px";
    let found = boxes(grid, "<b></b><b></b><b></b>", "height:20px");
    let expected = [
        (0.0, 0.0, 100.0, 20.0),
        (110.0, 0.0, 290.0, 20.0),
        (0.0, 30.0, 100.0, 20.0),
    ];
    assert_eq!(found, expected);
    let html = "<b style='grid-column:1/-1'></b><b style='grid-area:3/2'></b>";
    let found = boxes(grid, html, "height:20px");
    assert_eq!(found[0].2, 400.0);
    assert_eq!((found[1].0, found[1].1), (110.0, 40.0));
    let grid = "display:grid; grid-template:'a a' 10px 'b c' 20px / 50px 1fr";
    let html = "<b style='grid-area:c'></b><b style='grid-area:a'></b>";
    let found = boxes(grid, html, "");
    assert_eq!(found[0], (50.0, 10.0, 350.0, 20.0));
    assert_eq!(found[1], (0.0, 0.0, 400.0, 10.0));
}

#[test]
fn places_grid_items_by_the_names_of_lines() {
    let css = "main{display:grid;grid-template-columns:[a-start]50px[b-start]60px[a-end]70px[c]}\
               div{height:10px;background:red}";
    let x = |place: &str| {
        let html = format!("<main><div style='grid-column:{place}'></div></main>");
        let rect = fills(&page(&html, css))[0];
        (rect.x, rect.width)
    };
    assert_eq!(x("a"), (0.0, 110.0));
    assert_eq!(x("b-start / a-end"), (50.0, 60.0));
    assert_eq!(x("b-start / c"), (50.0, 130.0));
}

#[test]
fn high_items_only_stretch_flexible_grid_rows() {
    let css = "main{display:grid;grid-template:min-content 1fr / 50px 50px}\
               div{background:red;height:10px} aside{grid-row:1/3;height:90px}";
    let found = page("<main><aside></aside><div></div><div></div></main>", css);
    let tops: Vec<_> = fills(&found).iter().map(|rect| rect.y).collect();
    assert_eq!(tops, [0.0, 10.0]);
}

#[test]
fn repeats_and_aligns_grid_tracks() {
    let html = "<b></b><b></b><b></b>";
    let grid = "display:grid; grid-template-columns:repeat(auto-fill, minmax(150px, 1fr))";
    let found = boxes(grid, html, "height:5px");
    assert_eq!((found[1].0, found[2].1), (200.0, 5.0));
    let grid = "display:grid; grid-template-columns:repeat(auto-fit, minmax(50px, 1fr))";
    assert_eq!(boxes(grid, "<b></b><b></b>", "height:5px")[1].0, 200.0);
    let grid = "display:grid; height:100px; place-items:center";
    let found = boxes(grid, "<b></b>", "width:100px; height:10px");
    assert_eq!(found[0], (150.0, 45.0, 100.0, 10.0));
    let grid = "display:grid; grid-auto-flow:column; grid-template-rows:9px 9px";
    let found = boxes(grid, html, "width:10px");
    assert_eq!((found[1].0, found[1].1, found[2].1), (0.0, 9.0, 0.0));
}

#[test]
fn survives_hostile_flex_and_grid() {
    for css in [
        "div{display:grid; grid-template-columns:repeat(99999, 1px); gap:1e30px}",
        "div{display:grid} b{grid-area:99999999/99999999/span 99999999/span 99999999}",
        "div{display:grid; grid-template-columns:repeat(auto-fill, 0)}",
        "div{display:grid; grid-template-columns:0fr 0fr; width:0} b{grid-column:-99}",
        "div{display:flex; width:0} b{flex:1e30 1e30 1e30px}",
        "div{display:flex; flex-wrap:wrap; justify-content:space-around}",
        "div{display:inline-flex; flex-direction:column; height:0} b{flex:0 0 0}",
        "div,b{display:flex} b{min-width:100%; max-width:0}",
        "div,b{display:grid; grid-template:'' / }",
    ] {
        let found = page(&format!("<div>{}</div>", "<b>x</b> y".repeat(30)), css);
        assert!(found.height.is_finite(), "{css}");
        page("<div></div>", css);
    }
    for display in [
        "flex",
        "grid",
        "inline-block",
        "inline-flex",
        "table",
        "table-cell",
    ] {
        let css = format!("div{{display:{display}; position:relative; padding:1px}}");
        page(&format!("{}x", "<div>".repeat(400)), &css);
    }
    let css = "div{display:grid; grid-template-columns:repeat(500, 1px)}";
    page(&format!("<div>{}", "<b></b>".repeat(5000)), css);
}

#[test]
fn breaks_between_unbreakable_links() {
    let css = "table{width:100px} a{white-space:nowrap} li{display:inline} \
               li::after{content:' - '}";
    let html = format!(
        "<table><td><ul>{}</table>",
        "<li><a>one two</a></li>".repeat(20)
    );
    let found = page(&html, css);
    assert!(texts(&found).iter().all(|text| text.1 < 100.0));
}

#[test]
fn keeps_words_that_fit_exactly() {
    for word in ["precipitation", "Constantinople", "international"] {
        let html = format!("<table width=1><td>an <b>{word}</b> or two</table>");
        find(&page(&html, ""), word);
    }
}

#[test]
fn closed_details_show_only_the_summary() {
    let html = "<style>p { display: block }</style><details><summary>a</summary><p>b</p></details>";
    let count = |html: &str| texts(&page(html, "summary{list-style:none}")).len();
    assert_eq!(count(html), 1);
    let html = html.replace("<details>", "<details open>");
    assert_eq!(count(&html), 2);
}

/// All lines as they appear, with one string per line.
fn lines(html: &str, css: &str) -> Vec<String> {
    let page = page(html, css);
    let mut found = texts(&page);
    found.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.1.total_cmp(&b.1)));
    let lines = found.chunk_by(|a, b| a.2 == b.2);
    lines
        .map(|line| line.iter().map(|text| text.0).collect::<Vec<_>>().join("|"))
        .collect()
}

#[test]
fn breaks_words_only_where_allowed() {
    let narrow = |word: &str, css: &str| {
        lines(
            &format!("<p lang=tr>{word}"),
            &format!("p{{width:60px;{css}}}"),
        )
    };
    assert_eq!(narrow("abcdefghijklmno", ""), ["abcdefghijklmno"]);
    assert!(narrow("abcdefghijklmno", "overflow-wrap:break-word").len() > 1);
    // The long word first moves to its own line, unless every letter is a good place.
    let css = "overflow-wrap:anywhere";
    assert_eq!(narrow("a abcdefghijklmno", css)[0], "a");
    assert!(narrow("a abcdefghijklmno", "word-break:break-all")[0].starts_with("a abc"));
    assert_eq!(
        narrow("kitap&shy;lıklarımız", ""),
        ["kitap\u{ad}-", "lıklarımız"]
    );
    assert_eq!(narrow("a&shy;b", ""), ["a\u{ad}b"]);
    assert_eq!(narrow("abcdef<wbr>ghijkl", ""), ["abcdef", "ghijkl"]);
    assert_eq!(
        narrow("漢字仮名漢字仮名", "font-size:20px"),
        ["漢字仮", "名漢字", "仮名"]
    );
    assert_eq!(
        narrow("漢字<b>仮名</b>漢", "font-size:20px"),
        ["漢字|仮", "名|漢"]
    );
    assert_eq!(narrow("漢字仮名漢字仮名", "word-break:keep-all").len(), 1);
    assert_eq!(narrow("漢字仮名漢字仮名", "white-space:nowrap").len(), 1);
}

#[test]
fn shrinks_boxes_to_their_words() {
    let width = |css: &str| {
        let html = "<div><span>abcdefgh kitap&shy;lık</span></div>";
        let css = format!("div{{width:min-content;background:red;{css}}}");
        fills(&page(html, &css))[0].width
    };
    assert!((width("") - page_width("abcdefgh")).abs() < 0.1);
    assert!(width("overflow-wrap:anywhere") < 20.0);
    assert!(width("word-break:break-all") < 20.0);
    assert_eq!(width("overflow-wrap:break-word"), width(""));
}

#[test]
fn applies_text_styles() {
    let css = "p{width:200px;margin:0}";
    let upper = lines("<p lang=tr style='text-transform:uppercase'>iki ılık", css);
    assert_eq!(upper, ["İKİ ILIK"]);
    let found = page(
        "<p style='text-indent:20px'>one<br>two<div style='text-indent:10%'>x",
        css,
    );
    assert_eq!(
        [
            find(&found, "one").0,
            find(&found, "two").0,
            find(&found, "x").0
        ],
        [20.0, 0.0, 40.0]
    );
    let found = page(
        "<p style='letter-spacing:2px;word-spacing:5px'>ab c<b>d",
        css,
    );
    let end = page_width("ab c") + 4.0 * 2.0 + 5.0;
    assert!((find(&found, "d").0 - end).abs() < 0.05);
    let found = page(
        "<p style='text-decoration:underline overline line-through red'>x",
        css,
    );
    let lines = fills(&found);
    assert_eq!(lines.len(), 3);
    let baseline = find(&found, "x").1;
    assert!(lines[0].y > baseline && lines[1].y < lines[2].y && lines[2].y < baseline);
    // Tabs lead to fixed columns.
    let found = page("<pre>a\tb\nabc\td</pre>", "");
    let all = texts(&found);
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].0.find('b'), all[1].0.find('d')), (Some(8), Some(8)));
}

#[test]
fn ends_long_lines_with_an_ellipsis() {
    let css = "p{width:80px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}";
    let found = lines("<p>one two three four", css);
    assert_eq!(found.len(), 1);
    assert!(
        found[0].starts_with("one") && found[0].ends_with('…'),
        "{found:?}"
    );
    assert_eq!(lines("<p>one", css), ["one"]);
    let found = page("<p dir=rtl>אחת שתיים שלוש ארבע חמש", css);
    let all = texts(&found);
    assert_eq!(all[1].0, "…");
    assert!(all[0].0.starts_with("אחת") && all[0].1 > all[1].1);
    let hidden = lines("<p>one two <img alt='a picture with text'> three", css);
    assert_eq!(hidden.len(), 1);
}

#[test]
fn shows_only_the_first_lines() {
    let css = "p{width:80px;overflow:hidden;display:-webkit-box;margin:0;line-height:10px;\
               -webkit-line-clamp:2;-webkit-box-orient:vertical}";
    let text = "<p>one two three <b>four five six</b> seven eight <img alt=x>";
    let found = lines(text, css);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(!found[0].contains('…') && found[1].ends_with('…'));
    assert!(page(text, css).height < 22.0);
    assert_eq!(lines("<p>one two", css), ["one two"]);
    // It takes all three properties.
    let block = css.replace("-webkit-box;", "block;");
    assert!(lines(text, &block).len() > 2);
}

#[test]
fn orders_mixed_directions() {
    let css = "p{width:200px;margin:0}";
    // In English, a Hebrew quote is reversed as a whole, but its number is not.
    assert_eq!(
        lines("<p>say אבג 12 דהו now", css),
        ["say |  דהו|12|אבג | now".replace("|  ", "| ")]
    );
    // In Hebrew, the first word is at the right.
    let found = page("<p dir=rtl>אבג hello דהו", css);
    let (first, middle, last) = (
        find(&found, "אבג "),
        find(&found, "hello"),
        find(&found, " דהו"),
    );
    assert!(first.0 > middle.0 && middle.0 > last.0);
    let end = first.0 + page_width("אבג ");
    assert!((end - 200.0).abs() < 0.1, "{end}");
    // Elements do not cut a word, and isolation keeps the number at its place.
    let isolated = lines("<p>x <bdi>אבג</bdi> 3", css);
    assert_eq!(isolated, ["x |אבג| 3"]);
    assert_eq!(lines("<p>x אבג 3", css), ["x |3|אבג "]);
    let found = page("<p>a<bdo dir=rtl>bcd</bdo>", css);
    let reversed =
        |item: &Item| matches!(item, Item::Text { text, font, .. } if &**text == "bcd" && font.rtl);
    assert!(found.items.iter().any(reversed));
}

#[test]
fn mirrors_boxes_for_right_to_left() {
    let found = page(
        "<div dir=rtl><ul><li>אב</ul><table><tr><td>א<td>ב</table></div>",
        "ul{margin:0} td{padding:0} table{border-spacing:0}",
    );
    // The marker is on the right of the text, and the first cell is the right one.
    assert!(find(&found, "•").0 > find(&found, "אב").0);
    assert!((find(&found, "אב").0 + page_width("אב") - 360.0).abs() < 0.1);
    assert!(find(&found, "א").0 > find(&found, "ב").0);
    let css = "body{direction:rtl} b{width:50px;height:10px;background:red} b+b{width:30px}";
    let html = "<b></b><b></b>";
    let place = |container: &str| {
        let html = format!("<div style='{container}'>{html}</div>");
        let areas = fills(&page(&html, css));
        areas
            .iter()
            .map(|area| (area.x, area.width))
            .collect::<Vec<_>>()
    };
    assert_eq!(place("display:flex"), [(350.0, 50.0), (320.0, 30.0)]);
    assert_eq!(
        place("display:flex;flex-direction:row-reverse"),
        [(0.0, 50.0), (50.0, 30.0)]
    );
    assert_eq!(
        place("display:flex;flex-direction:column"),
        [(350.0, 50.0), (370.0, 30.0)]
    );
    let grid = "display:grid;grid-template-columns:100px 100px";
    assert_eq!(place(grid), [(350.0, 50.0), (270.0, 30.0)]);
    // Backgrounds of elements that are split by the direction.
    let css = "i{background:red;padding:0 5px}";
    let found = page("<p>אב <i>גד 12 abc</i> הו", css);
    assert!(!fills(&found).is_empty());
}

#[test]
fn survives_hostile_text() {
    let marks = "\u{202e}\u{2066}א\u{2069}\u{202c}";
    for html in [
        format!("<p>{}", marks.repeat(2000)),
        format!("<p style='width:9px;overflow-wrap:anywhere'>{}", "א\u{301}b".repeat(2000)),
        format!("<p dir=rtl>{}", "<bdi>א<b dir=ltr>1".repeat(300)),
        "<p dir=rtl style='text-indent:-1e9px;letter-spacing:-1e9px;word-spacing:1e9px'>א b ג".into(),
        "<p dir=rtl style='float:right;width:50px'>א<table style='float:left'><td>b</table>ג ד ה ו ז ח".into(),
        format!("<p style='text-overflow:ellipsis;overflow:hidden'>{}", "x\u{ad}".repeat(9000)),
    ] {
        page(&html, "");
    }
}

fn paints(page: &Page) -> Vec<&Shape> {
    let shapes = page.items.iter().filter_map(|item| match item {
        Item::Shape(shape) => Some(&**shape),
        _ => None,
    });
    shapes.collect()
}

fn area(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

struct OnePicture;

impl Images for OnePicture {
    fn size(&self, _: NodeId) -> Option<(f32, f32)> {
        Some((80.0, 60.0))
    }

    fn background(&self, url: &str) -> Option<(f32, f32)> {
        (url == "a").then_some((80.0, 60.0))
    }
}

fn page_with_pictures(html: &str, css: &str) -> Page {
    let doc = fang_html::parse(html);
    let css = format!("body{{margin:0}} {css}");
    let styles = fang_css::compute(&doc, &[Stylesheet::parse(&css, VIEW)], VIEW);
    layout_with_images(&doc, &styles, &Fonts::new(), VIEW, &OnePicture)
}

#[test]
fn places_pictures_behind_boxes() {
    let tile = |css: &str| {
        let css = format!(
            "p{{margin:0; width:100px; height:100px; padding:10px; \
             border:5px solid; {css}}}"
        );
        let found = page_with_pictures("<p>", &css);
        let shapes = paints(&found);
        let Paint::Picture { area, tile, .. } = &shapes[0].paint else {
            panic!("no picture")
        };
        (area.rect, tile.rect, tile.step)
    };
    // The place refers to the padding box, but the border is covered too.
    let (clip, rect, step) = tile("background:url(a)");
    assert_eq!(
        (clip, rect),
        (area(0.0, 0.0, 130.0, 130.0), area(5.0, 5.0, 80.0, 60.0))
    );
    assert_eq!(step, (80.0, 60.0));
    let (_, rect, step) = tile("background:url(a) right bottom/50% no-repeat");
    assert_eq!((rect, step), (area(65.0, 80.0, 60.0, 45.0), (0.0, 0.0)));
    let (_, rect, _) = tile("background:url(a) center/cover");
    assert_eq!(rect, area(-15.0, 5.0, 160.0, 120.0));
    let (_, rect, _) = tile("background:url(a) center/contain");
    assert_eq!(rect, area(5.0, 20.0, 120.0, 90.0));
    let (clip, rect, _) = tile("background:url(a) content-box");
    assert_eq!((clip.x, rect.x), (15.0, 15.0));
    let (_, rect, step) = tile("background:url(a) round 0 0/50px 50px");
    assert_eq!((rect.width, step), (60.0, (60.0, 60.0)));
    let (_, _, step) = tile("background:url(a) space 0 0/50px 50px");
    assert_eq!(step, (70.0, 70.0));
    let (_, rect, _) = tile("background:linear-gradient(red, blue)");
    assert_eq!(rect, area(5.0, 5.0, 120.0, 120.0));
    // Nothing is known about this one yet, but somebody has to load it.
    assert!(tile("background:url(b)").1.is_empty());
}

#[test]
fn paints_the_background_of_the_body_everywhere() {
    let css = "body{margin:20px; background:linear-gradient(red, blue)}";
    let found = page("<p>x", css);
    let shapes = paints(&found);
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0].clip, area(0.0, 0.0, 400.0, 300.0));
}

#[test]
fn moves_and_turns_boxes() {
    let css = "div{width:100px; height:40px; transform:translate(50%, 10px)} \
               a{position:absolute; right:0; top:0; width:10px; height:10px; background:red}";
    let found = page("<div><a href=x></a></div>", css);
    // Absolute boxes inside refer to it, and clicks follow.
    assert_eq!(fills(&found), [area(140.0, 10.0, 10.0, 10.0)]);
    assert_eq!(found.links[0].0, area(140.0, 10.0, 10.0, 10.0));
    assert!(!found.items.contains(&Item::Close));

    let css = "div{width:100px; height:40px; transform:scale(2); transform-origin:0 0} \
               a{display:block; width:10px; height:10px; background:red}";
    let found = page("<div><a href=x></a></div>", css);
    assert_eq!(fills(&found), [area(0.0, 0.0, 10.0, 10.0)]);
    assert_eq!(found.links[0].0, area(0.0, 0.0, 20.0, 20.0));
    let Item::Open(group) = &found.items[0] else {
        panic!("no group")
    };
    assert_eq!(
        (group.count, group.outside()),
        (1, area(0.0, 0.0, 20.0, 20.0))
    );
}

#[test]
fn cuts_what_is_moved_into_view() {
    // The second picture of a slider is moved to where it can be seen.
    let css = "div{width:100px; overflow:hidden} ul{margin:0; padding:0; width:200px; \
               transform:translateX(-100px)} li{float:left; list-style:none; width:100px; \
               height:10px; background:red} li+li{background:lime}";
    let found = page("<div><ul><li><li></ul></div>", css);
    assert_eq!(seen(&found), [(0.0, 0.0, 100.0, 10.0)]);
    assert_eq!(fills(&found).len(), 1);
    // Absolute boxes are cut by the box that they refer to.
    let css = "div{position:relative; width:50px; height:50px; overflow:hidden} \
               p{position:absolute; left:20px; top:0; width:100px; height:10px; \
               margin:0; background:red}";
    let found = page("<div><p></div>", css);
    assert_eq!(seen(&found), [(20.0, 0.0, 30.0, 10.0)]);
}

#[test]
fn groups_what_is_changed_together() {
    let count = |html, css| {
        let found = page(html, css);
        let opened = found
            .items
            .iter()
            .filter(|item| matches!(item, Item::Open(_)));
        let closed = found.items.iter().filter(|item| **item == Item::Close);
        let opened = opened.count();
        assert_eq!(opened, closed.count());
        (opened, found.items.len())
    };
    let html = "<div><p>text<b>bold</b></div>";
    assert_eq!(count(html, "div{opacity:.5}").0, 1);
    assert_eq!(count(html, "div{opacity:0}"), (0, 0));
    assert_eq!(count(html, "b{opacity:.5}").0, 0);
    assert_eq!(count(html, "div{overflow:hidden; border-radius:5px}").0, 1);
    assert_eq!(count(html, "p{visibility:hidden} div{opacity:.5}"), (0, 0));
    let all = "*{opacity:.9; overflow:hidden; border-radius:1px; transform:rotate(1deg); \
               position:relative; z-index:-1}";
    assert!(count(html, all).0 > 4);
    count(&"<table><td><button>x<li>".repeat(60), all);
}

#[test]
fn fits_pictures_into_their_boxes() {
    let place = |css: &str| {
        let css = format!("img{{width:100px; height:100px; {css}}}");
        let found = page_with_pictures("<img src=a>", &css);
        found.items.iter().find_map(|item| match item {
            Item::Image { rect, clip, .. } => Some((*rect, *clip)),
            _ => None,
        })
    };
    let whole = area(0.0, 0.0, 100.0, 100.0);
    assert_eq!(place("").unwrap(), (whole, whole));
    let (rect, clip) = place("object-fit:contain").unwrap();
    assert_eq!((rect, clip), (area(0.0, 12.5, 100.0, 75.0), whole));
    let (rect, _) = place("object-fit:cover; object-position:0 0").unwrap();
    assert_eq!((rect.x, rect.height), (0.0, 100.0));
    assert_eq!(
        place("object-fit:none").unwrap().0,
        area(10.0, 20.0, 80.0, 60.0)
    );
}

#[test]
fn draws_special_lines() {
    let html = "<p>text";
    let kinds = |css: &str| {
        let found = page(html, css);
        let shapes = paints(&found);
        let special = |shape: &&&Shape| matches!(shape.paint, Paint::Border { .. });
        (shapes.iter().filter(special).count(), fills(&found).len())
    };
    assert_eq!(kinds("p{border:1px solid red}"), (0, 4));
    assert_eq!(kinds("p{border:1px dashed red}"), (1, 0));
    assert_eq!(kinds("p{border:1px solid red; border-radius:4px}"), (1, 0));
    // Triangles are made of slanted borders.
    assert_eq!(
        kinds("p{border:9px solid transparent; border-top-color:red}"),
        (1, 0)
    );
    let css = "p{text-decoration:underline wavy; text-shadow:1px 1px 2px red, 0 0 blue}";
    let found = page(html, css);
    let found: Vec<_> = paints(&found).iter().map(|shape| &shape.paint).collect();
    assert!(matches!(
        found[0],
        Paint::Line {
            kind: LineKind::Wavy,
            ..
        }
    ));
    // The last shadow is the lowest.
    assert!(matches!(found[1], Paint::TextShadow { color, .. } if *color == Color::rgb(0xff)));
    assert_eq!(found.len(), 3);
}

struct WithBoxes;

impl Images for WithBoxes {
    fn size(&self, _: NodeId) -> Option<(f32, f32)> {
        None
    }

    fn wants_boxes(&self) -> bool {
        true
    }
}

#[test]
fn notes_where_elements_are() {
    let html = "<div id=a><p id=b>x<i id=c>yy yy</i></div><div id=f><p id=g><u id=h>z</u></p></div>\
                <table><tr><td id=t>1</table>";
    let css = "body{margin:0;font-size:10px;line-height:20px} p{margin:0;width:20px}\
               #a{padding:5px;position:relative;top:2px}\
               #f{display:flex;height:50px;align-items:center} #g{padding:1px}\
               table{border-spacing:3px} td{padding:0}";
    let doc = fang_html::parse(html);
    let styles = fang_css::compute(&doc, &[Stylesheet::parse(css, VIEW)], VIEW);
    let page = layout_with_images(&doc, &styles, &Fonts::new(), VIEW, &WithBoxes);
    let find = |id: &str| -> Vec<Rect> {
        let own = page
            .boxes
            .iter()
            .filter(|(_, node)| doc.element(*node).is_some_and(|e| e.attr("id") == Some(id)));
        own.map(|(area, _)| *area).collect()
    };
    let area = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    // Two lines, because the text does not fit into 20 pixels.
    assert_eq!(find("a"), [area(0.0, 2.0, 400.0, 50.0)]);
    assert_eq!(find("b"), [area(5.0, 7.0, 20.0, 40.0)]);
    let lines = find("c");
    assert_eq!(lines.len(), 2);
    assert_eq!((lines[0].y, lines[1].y), (7.0, 27.0));
    assert!(lines[0].x > 5.0 && lines[1].x == 5.0);
    assert_eq!(find("g"), [area(0.0, 64.0, 22.0, 22.0)]);
    assert_eq!(find("h")[0].y, 65.0);
    assert_eq!(find("t")[0].y, 103.0);
    assert!(layout(&doc, &styles, &Fonts::new(), VIEW).boxes.is_empty());
}

#[test]
fn things_in_a_table_without_cells_share_one() {
    let texts = |html: &str| {
        let found = page(html, "div,i{display:table} body{margin:0; font:10px Arial}");
        let texts = found.items.iter().filter_map(|item| match item {
            Item::Text { x, baseline, .. } => Some((*x, *baseline)),
            _ => None,
        });
        texts.collect::<Vec<_>>()
    };
    let inside = texts("<div><b>a</b> <u>b</u> c</div>");
    assert_eq!(inside, texts("<p style='margin:0'><b>a</b> <u>b</u> c"));
    // Real cells stay next to it.
    let cells = texts("<div>a<b style='display:table-cell'>b</b></div>");
    assert!(cells[0].0 < cells[1].0 && cells[0].1 == cells[1].1);
}

#[test]
fn tells_when_pixels_cannot_be_moved() {
    let moves = |css: &str| {
        let css = format!("div{{height:50px; background:red; {css}}} p{{height:900px}}");
        page("<div><p></p></div>", &css).moves_with_view()
    };
    assert!(moves("position:fixed"));
    assert!(moves("position:sticky; top:0"));
    assert!(!moves("position:relative"));
    assert!(!moves("overflow:auto"));
}

#[test]
fn styles_the_first_letter() {
    // Floats are painted after the text around them.
    let css = "p{margin:0} p::first-letter{font-size:40px; float:left}";
    let found = page("<p> “Once</p><p><b>x</b>y</p>", css);
    let words: Vec<_> = texts(&found)
        .iter()
        .map(|text| text.0.to_string())
        .collect();
    assert_eq!(words, ["nce", "y", "“O", "x"]);
    // Only the first letter of the block, and not of a box inside it.
    let html = "<p><span style='display:inline-block'>ab</span>cd</p>";
    let found = page(html, css);
    assert_eq!(texts(&found).len(), 2);
    for html in ["<p><br>ab</p>", "<p>عائلة</p>"] {
        assert_eq!(texts(&page(html, css)).len(), 1, "{html}");
    }
}

#[test]
fn lays_out_flex_items_again() {
    // Percentages count from the height that the row gives.
    let html = "<b><i></i></b><b style='height:80px'></b>";
    let css = "b{width:50px} i{display:block; height:50%; background:red}";
    let html = format!("<div style='display:flex'>{html}</div>");
    let red = page(&html, css);
    assert_eq!(fills(&red)[0].height, 40.0);

    // A column takes space from what can scroll.
    let css = "div{display:flex; flex-direction:column; height:100px}
               main{overflow:auto; background:red} p{margin:0; height:500px}
               footer{height:20px; background:blue}";
    let found = page("<div><main><p></p></main><footer></footer></div>", css);
    let boxes: Vec<_> = fills(&found).iter().map(|b| (b.y, b.height)).collect();
    assert!(boxes.contains(&(0.0, 80.0)), "{boxes:?}");
    assert!(boxes.contains(&(80.0, 20.0)), "{boxes:?}");
}

#[test]
fn ends_with_flex_boxes_inside_each_other() {
    // Every level is laid out twice, which must not double the work each time.
    let html = "<div>".repeat(45) + "<i></i>";
    let html = html.repeat(40);
    let css = "div{display:flex; min-height:300px} i{height:50%; background:red}";
    let start = std::time::Instant::now();
    page(&html, css);
    assert!(start.elapsed().as_secs() < 20);
}

#[test]
fn aligns_absolute_boxes_in_flex_and_grid() {
    let css = "b{position:absolute; width:20px; height:10px; background:red}";
    for (display, item) in [
        ("flex; justify-content:center; align-items:center", ""),
        ("grid; justify-items:center; align-items:center", ""),
        ("grid", "justify-self:center; align-self:center"),
    ] {
        let html = format!(
            "<div style='display:{display}; width:100px; height:50px'><b style='{item}'></b></div>"
        );
        let found = page(&html, css);
        let red = fills(&found)[0];
        assert_eq!((red.x, red.y), (40.0, 20.0), "{display}");
    }
}

#[test]
fn completes_tables() {
    // Cells that stand alone get a row and a table around them, in a line too.
    let css = "i{display:table-cell; width:30px; height:10px; background:red}
               u{display:table-row}";
    let at = |html: &str| -> Vec<(f32, f32)> {
        let found = page(html, css);
        fills(&found).iter().map(|b| (b.x, b.y)).collect()
    };
    assert_eq!(at("<div><i></i> <i></i></div>"), [(0.0, 0.0), (30.0, 0.0)]);
    assert_eq!(
        at("<div><u><i></i></u><i></i></div>"),
        [(0.0, 0.0), (0.0, 10.0)]
    );
    assert_eq!(
        at("<div><i></i><p style='margin:0; height:5px'></p><i></i></div>").len(),
        2
    );
}

#[test]
fn survives_absolute_boxes_in_positioned_lines() {
    let html = "x<span style='position:relative'>a<div style='display:inline-block'>
        <div style='position:absolute; background:red; width:5px; height:5px'></div></div></span>";
    assert_eq!(fills(&page(html, "")).len(), 1);
}

#[test]
fn places_absolute_boxes_in_tables() {
    let css = "i{position:absolute; width:5px; height:5px; background:red}";
    let table = "<table style='border-spacing:0'>A<tbody>B<tr>C<td style='padding:0'>x</table>";
    for place in ["A", "B", "C"] {
        // The parser moves other elements out of a table, so these become parts of it.
        let tag = ["<tbody", "<tr", "<td"][(place.as_bytes()[0] - b'A') as usize];
        let html = table.replace(place, &format!("{tag} class=i>"));
        let css = css.replace("i{", ".i{").replace("}", "; padding:0}");
        let html = html.replace(['A', 'B', 'C'], "");
        assert_eq!(
            fills(&page(&html, &css)),
            [area(0.0, 0.0, 5.0, 5.0)],
            "{place}"
        );
    }
}

#[test]
fn moves_the_boxes_of_elements() {
    let html = "<div id=s><a id=l href=x>link</a><p id=p></p></div>\
                <table id=f><tr><td id=c>x</table><p id=h></p>";
    let css = "body,p{margin:0} #s{overflow:auto; height:50px} #l{display:block; height:20px}\
               #p{height:200px} #h{height:900px}\
               #f{position:fixed; top:5px; left:7px; border-spacing:0} td{padding:0}";
    let doc = fang_html::parse(html);
    let styles = fang_css::compute(&doc, &[Stylesheet::parse(css, VIEW)], VIEW);
    let mut page = layout_with_images(&doc, &styles, &Fonts::new(), VIEW, &WithBoxes);
    let id = |name: &str| {
        let named = |id: &NodeId| {
            let element = doc.element(*id);
            element.is_some_and(|element| element.attr("id") == Some(name))
        };
        doc.ids().find(named).unwrap()
    };
    page.scroll_box(id("s"), (0.0, 30.0));
    page.follow(100.0, VIEW.width, VIEW.height);
    let top = |name: &str| {
        let own = id(name);
        page.boxes
            .iter()
            .find(|(_, node)| *node == own)
            .unwrap()
            .0
            .y
    };
    let found = ["s", "l", "p", "f", "c"].map(top);
    assert_eq!(found, [0.0, -30.0, -10.0, 105.0, 105.0]);
    // Nobody can click what is scrolled away.
    let seen: Vec<_> = page.seen_boxes().map(|(_, node)| node).collect();
    assert!(!seen.contains(&id("l")) && seen.contains(&id("s")));
    let paragraph = page.seen_boxes().find(|(_, node)| *node == id("p"));
    assert_eq!(
        paragraph.map(|(area, _)| (area.y, area.height)),
        Some((0.0, 50.0))
    );
}

#[test]
fn places_absolute_boxes_next_to_loose_text_once() {
    let css = "i{position:absolute; width:5px; height:5px; background:red} div{display:table}";
    for html in ["<div>a<i></i></div>", "<div><i></i></div>"] {
        assert_eq!(fills(&page(html, css)).len(), 1, "{html}");
    }
}
