use super::*;
use fang_css::{Edges, Family, LineKind, Shadow, Size, Stylesheet, Viewport};
use fang_layout::{Effect, Group, Item, Matrix, Paint, Rounded, Shape, Tile};

fn page(items: Vec<Item>) -> Page {
    Page {
        height: 100.0,
        background: Color::WHITE,
        items,
        links: Vec::new(),
        boxes: Vec::new(),
        panes: Default::default(),
    }
}

fn render(page: &Page, scroll: f32) -> Vec<u32> {
    let mut pixels = vec![0; 40 * 20];
    let mut canvas = Canvas {
        pixels: &mut pixels,
        width: 40,
        height: 20,
    };
    paint(page, &Fonts::new(), &NoPictures, scroll, 1.0, &mut canvas);
    pixels
}

fn fill(x: f32, y: f32, width: f32, height: f32, color: Color) -> Item {
    Item::Fill {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        color,
    }
}

#[test]
fn fills_blends_and_scrolls() {
    let red = Color::rgb(0xff0000);
    let found = render(&page(vec![fill(1.0, 12.0, 2.0, 1.0, red)]), 10.0);
    assert_eq!(&found[80..84], [0xffffff, 0xff0000, 0xff0000, 0xffffff]);
    assert_eq!(found.iter().filter(|pixel| **pixel != 0xffffff).count(), 2);
    let half = Color {
        a: 128,
        ..Color::BLACK
    };
    assert_eq!(
        render(&page(vec![fill(0.0, 0.0, 1.0, 1.0, half)]), 0.0)[0],
        0x7f7f7f
    );
}

#[test]
fn draws_smooth_shapes() {
    let mut pixels = vec![0; 400];
    let mut canvas = Canvas {
        pixels: &mut pixels,
        width: 20,
        height: 20,
    };
    let square = Rect {
        x: 2.0,
        y: 2.0,
        width: 10.0,
        height: 10.0,
    };
    canvas.rounded(square, 4.0, Color::WHITE);
    canvas.line((-5.0, 15.0), (50.0, 15.0), 1.0, Color::WHITE);
    canvas.ring((10.0, 10.0), 50.0, 1.0, Some((0.0, 1.0)), Color::WHITE);
    assert_eq!((pixels[2 * 20 + 2], pixels[7 * 20 + 7]), (0, 0xffffff));
    assert_eq!((pixels[7 * 20 + 2], pixels[7 * 20 + 1]), (0xffffff, 0));
}

#[test]
fn draws_only_inside() {
    let mut pixels = vec![0; 100];
    let mut canvas = Canvas {
        pixels: &mut pixels,
        width: 10,
        height: 10,
    };
    let clip = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let all = clip(-100.0, -100.0, 200.0, 200.0);
    canvas.inside(clip(2.0, -3.0, 3.0, 5.0), |canvas, corner| {
        assert_eq!((canvas.width, canvas.height, corner), (3, 2, (2.0, 0.0)));
        canvas.fill(all, Color::WHITE);
    });
    for area in [clip(20.0, 0.0, 5.0, 5.0), clip(f32::NAN, 0.0, -5.0, 5.0)] {
        canvas.inside(area, |_, _| panic!("nothing to draw"));
    }
    assert_eq!(pixels.iter().filter(|pixel| **pixel != 0).count(), 6);
    assert_eq!((pixels[2], pixels[14], pixels[15]), (0xffffff, 0xffffff, 0));
}

#[test]
fn fades_from_what_was_there() {
    let mut pixels = [0xff_8040, 0, 0x10_2030, 0xffffff];
    let mut canvas = Canvas {
        pixels: &mut pixels,
        width: 1,
        height: 4,
    };
    let old = [0xffffff, 0x10_2030, 0];
    canvas.fade_from(&old, 1, 0.0);
    assert_eq!(canvas.pixels, [0xff_8040, 0xffffff, 0x10_2030, 0]);
    canvas.fade_from(&[0xffffff; 3], 1, 1.0);
    assert_eq!(canvas.pixels, [0xff_8040, 0xffffff, 0x10_2030, 0]);
    canvas.fade_from(&[0, 0, 0xff_0080], 1, 0.5);
    assert_eq!(canvas.pixels, [0xff_8040, 0x7f_7f7f, 0x08_1018, 0x7f_0040]);
}

#[test]
fn draws_a_part_of_a_ring() {
    let ring = |part| {
        let mut pixels = vec![0; 21 * 21];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 21,
            height: 21,
        };
        canvas.ring((10.5, 10.5), 8.0, 3.0, part, Color::WHITE);
        // Right, bottom, left, top.
        [(18, 10), (10, 18), (2, 10), (10, 2)].map(|(x, y)| pixels[y * 21 + x] != 0)
    };
    use std::f32::consts::PI;
    assert_eq!(ring(None), [true; 4]);
    // Three quarters, each time starting after another one.
    assert_eq!(ring(Some((PI * 0.25, PI * 1.5))), [false, true, true, true]);
    assert_eq!(ring(Some((PI * 0.75, PI * 1.5))), [true, false, true, true]);
    assert_eq!(ring(Some((PI * 1.25, PI * 1.5))), [true, true, false, true]);
}

#[test]
fn draws_pictures() {
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let draw = |place: Rect, clip: Rect, pixels: &[u8]| {
        let mut out = vec![0xffffff; 16];
        let image = Image {
            width: 2,
            height: 1,
            pixels: pixels.into(),
            complete: true,
        };
        let mut canvas = Canvas {
            pixels: &mut out,
            width: 8,
            height: 2,
        };
        canvas.picture(place, clip, &image);
        out
    };
    // Red, and half transparent black.
    let pixels = [255, 0, 0, 255, 0, 0, 0, 128];
    let place = rect(1.0, 0.0, 2.0, 1.0);
    assert_eq!(
        draw(place, place, &pixels)[..4],
        [0xffffff, 0xff0000, 0x7f7f7f, 0xffffff]
    );
    // Stretched pictures get smooth, and the clip cuts them.
    let place = rect(-2.0, 0.0, 8.0, 5.0);
    let found = draw(
        place,
        rect(0.0, 1.0, 4.0, 1.0),
        &[0, 0, 0, 255, 255, 255, 255, 255],
    );
    assert_eq!(found[..8], [0xffffff; 8]);
    assert!(found[8] < found[9] && found[9] < found[10] && found[10] < found[11]);
    assert_eq!(found[12], 0xffffff);
    let huge = rect(-1e30, -1e30, 3e30, 3e30);
    draw(huge, huge, &pixels);
}

#[test]
fn fills_outlines_with_holes() {
    let mut pixels = vec![0; 400];
    let mut canvas = Canvas {
        pixels: &mut pixels,
        width: 20,
        height: 20,
    };
    let outside: &[_] = &[(-60, -60), (60, -60), (60, 60), (-60, 60)];
    let hole: &[_] = &[(-20, -20), (-20, 20), (20, 20), (20, -20)];
    canvas.outlines(&[outside, hole], (10.0, 10.0), 0.1, Color::WHITE);
    let at = |x: usize, y: usize| pixels[y * 20 + x];
    assert_eq!((at(3, 10), at(4, 10), at(7, 10)), (0, 0xffffff, 0xffffff));
    assert_eq!((at(8, 10), at(11, 10), at(12, 10)), (0, 0, 0xffffff));
    assert_eq!((at(10, 3), at(10, 4), at(15, 15)), (0, 0xffffff, 0xffffff));

    let mut canvas = Canvas {
        pixels: &mut pixels,
        width: 20,
        height: 20,
    };
    canvas.outlines(&[outside], (10.25, 10.0), 0.1, Color::WHITE);
    assert_eq!(pixels[10 * 20 + 16], 0x404040);
}

#[test]
fn clips_everything_outside() {
    let mut pixels = vec![0; 400];
    let mut canvas = Canvas {
        pixels: &mut pixels,
        width: 20,
        height: 20,
    };
    let square: &[_] = &[(-100, -100), (100, -100), (100, 100), (-100, 100)];
    for center in [(-50.0, 5.0), (0.0, 0.0), (20.0, 20.0), (90.0, 90.0)] {
        canvas.outlines(&[square], center, 0.2, Color::WHITE);
    }
    assert_eq!((pixels[0], pixels[399]), (0xffffff, 0xffffff));

    let text = |x, baseline| Item::Text {
        x,
        baseline,
        text: "Wğ".into(),
        font: Font::new(Family::Sans, 30.0),
        color: Color::BLACK,
        end: fang_layout::End::Line,
    };
    let huge = 1e30;
    render(
        &page(vec![
            fill(-huge, -huge, 3.0 * huge, 3.0 * huge, Color::BLACK),
            fill(f32::NAN, 0.0, f32::INFINITY, 5.0, Color::BLACK),
            fill(50.0, 0.0, 5.0, 5.0, Color::BLACK),
            text(-10.0, 5.0),
            text(35.0, 25.0),
        ]),
        0.0,
    );
}

const RED: Color = Color::rgb(0xff0000);

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn round(rect: Rect, radius: f32) -> Rounded {
    Rounded {
        rect,
        radii: [(radius, radius); 4],
    }
}

fn shape(clip: Rect, paint: Paint) -> Item {
    Item::Shape(Box::new(Shape { clip, paint }))
}

fn mix(opacity: f32, matrix: Option<Matrix>, bounds: Rect, inside: Vec<Item>) -> Vec<Item> {
    let mut items = vec![Item::Open(Box::new(Group {
        count: inside.len(),
        bounds,
        effect: Effect::Mix {
            opacity,
            matrix,
            filters: [].into(),
            masks: Vec::new(),
        },
    }))];
    items.extend(inside);
    items.push(Item::Close);
    items
}

/// The page is white and 40 pixels wide.
fn at(pixels: &[u32], x: usize, y: usize) -> u32 {
    pixels[y * 40 + x]
}

#[test]
fn draws_round_boxes_and_borders() {
    let area = round(rect(2.0, 2.0, 16.0, 16.0), 8.0);
    let fill = shape(area.rect, Paint::Fill { area, color: RED });
    let found = render(&page(vec![fill]), 0.0);
    assert_eq!(at(&found, 2, 2), 0xffffff);
    assert_eq!((at(&found, 10, 3), at(&found, 3, 10)), (0xff0000, 0xff0000));
    // The edge is smooth.
    assert!((0..18).any(|x| !matches!(at(&found, x, 3), 0xffffff | 0xff0000)));

    let border = |lines, radius, width| {
        let area = round(rect(0.0, 0.0, 20.0, 20.0), radius);
        let paint = Paint::Border {
            area,
            widths: Edges::all(width),
            colors: Edges {
                left: Color::rgb(0xff),
                ..Edges::all(RED)
            },
            lines: Edges::all(lines),
        };
        render(&page(vec![shape(area.rect, paint)]), 0.0)
    };
    let found = border(LineKind::Solid, 0.0, 6.0);
    assert_eq!((at(&found, 10, 3), at(&found, 3, 10)), (0xff0000, 0xff));
    assert_eq!(at(&found, 10, 10), 0xffffff);
    // Two colours meet in a slanted line.
    assert_eq!((at(&found, 4, 1), at(&found, 1, 4)), (0xff0000, 0xff));
    let found = border(LineKind::Double, 0.0, 6.0);
    assert_eq!((at(&found, 10, 0), at(&found, 10, 3)), (0xff0000, 0xffffff));
    let found = border(LineKind::Dashed, 0.0, 2.0);
    let gaps = (0..20).filter(|x| at(&found, *x, 1) == 0xffffff);
    assert!((1..10).contains(&gaps.count()));
    assert_eq!(at(&border(LineKind::Solid, 10.0, 6.0), 0, 0), 0xffffff);
}

#[test]
fn draws_shadows_only_outside_or_inside() {
    let area = round(rect(10.0, 6.0, 16.0, 8.0), 0.0);
    let draw = |blur, inset| {
        let shadow = Shadow {
            x: 2.0,
            y: 0.0,
            blur,
            spread: 0.0,
            color: Color::BLACK,
            inset,
        };
        let clip = rect(0.0, 0.0, 40.0, 20.0);
        render(
            &page(vec![shape(clip, Paint::Shadow { area, shadow })]),
            0.0,
        )
    };
    let sharp = draw(0.0, false);
    assert_eq!((at(&sharp, 25, 10), at(&sharp, 27, 10)), (0xffffff, 0));
    assert_eq!(
        (at(&sharp, 28, 10), at(&sharp, 9, 10)),
        (0xffffff, 0xffffff)
    );
    let soft = draw(4.0, false);
    assert!(at(&soft, 26, 10) < at(&soft, 28, 10) && at(&soft, 28, 10) < 0xffffff);
    assert_eq!((at(&soft, 20, 10), at(&soft, 0, 0)), (0xffffff, 0xffffff));
    let inside = draw(0.0, true);
    assert_eq!((at(&inside, 11, 10), at(&inside, 12, 10)), (0, 0xffffff));
    assert_eq!(at(&inside, 9, 10), 0xffffff);
}

fn gradient(css: &str) -> Vec<u32> {
    let view = fang_css::Viewport {
        width: 40.0,
        height: 20.0,
    };
    let doc = fang_html::parse("<p>");
    let css = format!("p{{background:{css}}}");
    let sheet = fang_css::Stylesheet::parse(&css, view);
    let styles = fang_css::compute(&doc, &[sheet], view);
    let layer = &styles.get(doc.find("p").unwrap()).decor().layers[0];
    let area = round(rect(0.0, 0.0, 40.0, 20.0), 0.0);
    let repeated = !matches!(layer.size, fang_css::LayerSize::Sizes(Size::Auto, _));
    let size = if repeated { (4.0, 4.0) } else { (40.0, 20.0) };
    let tile = Tile {
        picture: layer.picture.clone(),
        rect: rect(0.0, 0.0, size.0, size.1),
        step: if repeated { size } else { (0.0, 0.0) },
        fixed: false,
    };
    let paint = Paint::Picture {
        area,
        tile,
        opacity: 1.0,
    };
    render(&page(vec![shape(area.rect, paint)]), 0.0)
}

#[test]
fn draws_gradients() {
    let found = gradient("linear-gradient(to right, #000, #fff)");
    let grey = |x| at(&found, x, 5) & 0xff;
    assert!(grey(0) < 8 && grey(39) > 247 && (120..136).contains(&grey(20)));
    assert_eq!(at(&found, 7, 0), at(&found, 7, 19));
    // A sharp edge, and what is transparent does not get grey.
    let found = gradient("linear-gradient(red 50%, #0000 50%)");
    assert_eq!((at(&found, 0, 8), at(&found, 0, 11)), (0xff0000, 0xffffff));
    let found = gradient("radial-gradient(circle 5px, red 0 100%, blue 100%)");
    assert_eq!((at(&found, 20, 10), at(&found, 28, 10)), (0xff0000, 0xff));
    let found = gradient("conic-gradient(red 25%, blue 0 50%, lime 0)");
    let quarters = [(30, 2), (30, 17), (10, 17), (10, 2)].map(|(x, y)| at(&found, x, y));
    assert_eq!(quarters, [0xff0000, 0xff, 0xff00, 0xff00]);
    let found = gradient("repeating-linear-gradient(90deg, red 0 2px, blue 0 4px)");
    assert_eq!((at(&found, 1, 0), at(&found, 3, 0)), (0xff0000, 0xff));
    assert_eq!((at(&found, 21, 0), at(&found, 23, 0)), (0xff0000, 0xff));
    let found = gradient("linear-gradient(90deg, red 50%, blue 0) 0 0/4px 4px");
    assert_eq!((at(&found, 20, 9), at(&found, 23, 9)), (0xff0000, 0xff));
    for strange in [
        "linear-gradient(red)",
        "linear-gradient(red 9999999px, blue -9999999px)",
        "repeating-linear-gradient(red 5px, blue 5px)",
        "radial-gradient(0 0, red, blue)",
        "repeating-conic-gradient(red 0, blue 0.0001%)",
    ] {
        gradient(strange);
    }
}

#[test]
fn mixes_groups_as_a_whole() {
    let two = vec![
        fill(0.0, 0.0, 10.0, 10.0, RED),
        fill(5.0, 0.0, 10.0, 10.0, Color::BLACK),
    ];
    let bounds = rect(0.0, 0.0, 15.0, 10.0);
    let found = render(&page(mix(0.5, None, bounds, two.clone())), 0.0);
    assert_eq!((at(&found, 2, 2), at(&found, 7, 2)), (0xff7f7f, 0x7f7f7f));
    assert_eq!(at(&found, 20, 2), 0xffffff);
    // Twice as large, and turned by a quarter.
    let double = Matrix([2.0, 0.0, 0.0, 2.0, 1.0, 0.0]);
    let found = render(&page(mix(1.0, Some(double), bounds, two.clone())), 0.0);
    assert_eq!((at(&found, 0, 0), at(&found, 10, 19)), (0xffffff, 0xff0000));
    assert_eq!((at(&found, 11, 0), at(&found, 31, 0)), (0, 0xffffff));
    let turned = Matrix([0.0, 1.0, -1.0, 0.0, 20.0, 0.0]);
    let found = render(&page(mix(1.0, Some(turned), bounds, two)), 0.0);
    assert_eq!((at(&found, 15, 2), at(&found, 15, 12)), (0xff0000, 0));
    assert_eq!((at(&found, 5, 5), at(&found, 25, 5)), (0xffffff, 0xffffff));
}

#[test]
fn hostile_groups_do_not_need_much() {
    let huge = rect(-1e9, -1e9, 3e9, 3e9);
    let mut items = vec![fill(0.0, 0.0, 9.0, 9.0, RED)];
    for _ in 0..300 {
        items = mix(
            0.9,
            Some(Matrix([0.9, 0.1, 0.0, 1.0, 0.0, 0.0])),
            huge,
            items,
        );
    }
    render(&page(items), 0.0);
    let zero = Matrix([0.0; 6]);
    let strange = Matrix([f32::NAN, 1.0, 1.0, 1e30, 0.0, 0.0]);
    for matrix in [zero, strange] {
        let inside = vec![fill(0.0, 0.0, 9.0, 9.0, RED)];
        render(&page(mix(1.0, Some(matrix), huge, inside)), 0.0);
    }
    let area = round(huge, 1e9);
    let shadow = Shadow {
        x: 1e7,
        y: -1e7,
        blur: 300.0,
        spread: 1e7,
        color: RED,
        inset: false,
    };
    let paints = [
        Paint::Shadow { area, shadow },
        Paint::Fill { area, color: RED },
        Paint::Border {
            area,
            widths: Edges::all(1e7),
            colors: Edges::all(RED),
            lines: Edges::all(LineKind::Dotted),
        },
        Paint::Line {
            rect: huge,
            color: RED,
            kind: LineKind::Wavy,
        },
    ];
    for paint in paints {
        render(&page(vec![shape(huge, paint)]), 0.0);
    }
}

/// A picture with a different colour in every pixel.
struct Colorful;

impl Pictures for Colorful {
    fn get(&self, _: NodeId, _: (u32, u32)) -> Option<Arc<Image>> {
        None
    }

    fn background(&self, _: &str, _: (u32, u32)) -> Option<Arc<Image>> {
        let pixels = (0..12 * 9).flat_map(|at: u32| [at as u8 * 2, 200 - at as u8, 90, 255]);
        Some(Arc::new(Image {
            width: 12,
            height: 9,
            pixels: pixels.collect(),
            complete: true,
        }))
    }
}

impl fang_layout::Images for Colorful {
    fn size(&self, _: NodeId) -> Option<(f32, f32)> {
        None
    }

    fn background(&self, _: &str) -> Option<(f32, f32)> {
        Some((12.0, 9.0))
    }
}

#[test]
fn a_strip_gets_the_same_pixels_as_the_whole_picture() {
    let looks = [
        "background:url(a) 3px 2px",
        "background:url(a) 0 0/40.3px 30.1px; border-radius:9px",
        "background:url(a) space; border:3px dotted red",
        "background:url(a) round; border:2px dashed blue; border-radius:50%",
        "background:url(a) center/cover; opacity:.6",
        "background:linear-gradient(#f00,#00f)",
        "background:linear-gradient(33deg,rgb(255 0 0/.5),lime 40%,blue); border-radius:4px 30px",
        "background:repeating-linear-gradient(45deg,#ccc 0 5px,#fff 0 10px)",
        "background:radial-gradient(circle at 30% 20%,red,blue)",
        "background:conic-gradient(red,lime,blue,red)",
        "background:linear-gradient(red 1px,transparent 0) 0 0/7.3px 7.7px",
        "background:linear-gradient(red,blue) 0 0/33.3px 40.7px",
        "box-shadow:2px 3px 7.5px 1px #0008; border-radius:7px; background:#fff",
        "box-shadow:inset 0 0 9px 2px #000; border-radius:7px",
        "box-shadow:0 0 0 2.5px red, 0 9px 20px -4px blue",
        "border:5px double green; border-radius:12px/20px",
        "border:4px ridge #88f",
        "transform:rotate(17deg); background:#9cf",
        "transform:scale(.73); background:#fc9; opacity:.8",
        "transform:skewX(-20deg) translateY(3.3px); background:#cfc",
        "filter:blur(2.4px); background:url(a)",
        "filter:drop-shadow(2px 3px 2px #000) grayscale(1); background:url(a) no-repeat",
        "mask-image:linear-gradient(black,transparent); background:#c06",
        "border-radius:14px; overflow:hidden; background:red",
        "text-shadow:1px 1px 3px red, 2px 3px #00f",
        "text-decoration:underline wavy red",
        "text-decoration:underline dotted; opacity:.37",
    ];
    let boxes: String = looks
        .iter()
        .map(|look| format!("<div style='{look}'>A g<b>x</b></div>"))
        .collect();
    let html = format!(
        "<style></style><body>{boxes}<p style='height:5000px'><div style='{}'>end</div>",
        looks[12]
    );
    let css = "body{margin:3px; font:13px Arial; background:url(a) 5px 3px/17px 13px #eee}\
               div{float:left; width:71.3px; height:47.7px; margin:3.4px} \
               b{background:lime; border-radius:4px} p{clear:both}";
    let window = Viewport {
        width: 330.0,
        height: 600.0,
    };
    let fonts = Fonts::new();
    let page = |html: &str| {
        let doc = fang_html::parse(html);
        let styles = fang_css::compute(&doc, &[Stylesheet::parse(css, window)], window);
        fang_layout::layout_with_images(&doc, &styles, &fonts, window, &Colorful)
    };
    let plain = page(&html);
    assert!(!plain.moves_with_view());

    // The same in boxes that were scrolled, which move with the page.
    let outer = "width:auto; height:470.3px; overflow:auto; border-radius:22px; float:none";
    let inner = "width:290px; height:600px; overflow:auto; opacity:.9";
    let html = format!(
        "<div style='{outer}'><div style='{inner}'>{boxes}{boxes}</div></div>\
         <p style='height:5000px'>"
    );
    let mut scrolled = page(&html);
    let (first, _) = scrolled.wheel(150.0, 100.0, 10.0).unwrap();
    scrolled.scroll_box(first, (0.0, 87.3));
    let count = |page: &Page| page.wheel(310.0, 100.0, 10.0).map(|(node, _)| node);
    let around = count(&scrolled).unwrap();
    assert_ne!(first, around);
    scrolled.scroll_box(around, (0.0, 31.7));
    assert!(!scrolled.moves_with_view());

    // What stays in the window does not move with it.
    for place in ["fixed; left:0", "sticky"] {
        let html = format!("<div style='position:{place}; top:0'>x</div><p style='height:5000px'>");
        assert!(page(&html).moves_with_view(), "{place}");
    }

    same_in_parts(&plain, &fonts);
    same_in_parts(&scrolled, &fonts);
}

/// Paints strips of a page and compares them with the whole picture.
fn same_in_parts(page: &Page, fonts: &Fonts) {
    for (scale, scroll) in [(1.0, 0.0), (1.25, 0.3), (1.1, 77.7), (1.5, 5300.0)] {
        let width = (330.0 * scale) as usize;
        let draw = |row: usize, height: usize| {
            let mut pixels = vec![0; width * height];
            let mut canvas = Canvas {
                pixels: &mut pixels,
                width,
                height,
            };
            let scroll = (first_row(scroll, scale) + row as f32) / scale;
            paint(page, fonts, &Colorful, scroll, scale, &mut canvas);
            pixels
        };
        let whole = draw(0, 600);
        for (height, step) in [(1, 7), (5, 5), (41, 41), (200, 133)] {
            for row in (0..600 - height).step_by(step) {
                let strip = draw(row, height);
                let same = &whole[row * width..(row + height) * width];
                let wrong = strip.iter().zip(same).position(|(a, b)| a != b);
                let place = wrong.map(|at| (at % width, row + at / width));
                assert_eq!(place, None, "scale {scale}, {height} rows from {row}");
            }
        }
    }
}
