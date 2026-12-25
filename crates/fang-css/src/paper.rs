//! What `@page` says about the sheets of paper.

use crate::parser::{Declaration, Property, Stylesheet};
use crate::style::Edges;
use crate::value::{Size, Units, Viewport, length};

/// `size` in `@page`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PaperSize {
    /// Width and height in CSS pixels.
    Fixed(f32, f32),
    /// The paper of the person, held like this.
    Portrait,
    Landscape,
}

/// What a page wants for its paper. `None` is for the person to decide.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PaperStyle {
    pub size: Option<PaperSize>,
    pub margin: Edges<Option<Size>>,
}

/// Names of paper with width and height in millimetres.
const PAPERS: [(&str, f32, f32); 11] = [
    ("a3", 297.0, 420.0),
    ("a4", 210.0, 297.0),
    ("a5", 148.0, 210.0),
    ("b4", 250.0, 353.0),
    ("b5", 176.0, 250.0),
    ("jis-b4", 257.0, 364.0),
    ("jis-b5", 182.0, 257.0),
    ("ledger", 279.4, 431.8),
    ("legal", 215.9, 355.6),
    ("letter", 215.9, 279.4),
    ("tabloid", 279.4, 431.8),
];
const PER_MM: f32 = 96.0 / 25.4;
/// Sides of paper in CSS pixels, from the size of a stamp to that of a poster.
const SIDES: std::ops::RangeInclusive<f32> = 48.0..=20_000.0;

fn size(value: &str, units: Units) -> Option<PaperSize> {
    let (mut paper, mut landscape, mut sides) = (None, None, Vec::new());
    for word in value.to_ascii_lowercase().split_ascii_whitespace() {
        match word {
            "portrait" => landscape = Some(false),
            "landscape" => landscape = Some(true),
            _ => match PAPERS.iter().find(|(name, ..)| *name == word) {
                Some((_, width, height)) => paper = Some((width * PER_MM, height * PER_MM)),
                None => sides.push(length(word, units)?.px()?),
            },
        }
    }
    let paper = match sides[..] {
        [] => paper,
        [side] => Some((side, side)),
        [width, height] => Some((width, height)),
        _ => return None,
    };
    let Some((width, height)) = paper else {
        return landscape.map(|landscape| match landscape {
            true => PaperSize::Landscape,
            false => PaperSize::Portrait,
        });
    };
    if !SIDES.contains(&width) || !SIDES.contains(&height) {
        return None;
    }
    let turned = landscape == Some(true) && width < height;
    Some(match turned {
        true => PaperSize::Fixed(height, width),
        false => PaperSize::Fixed(width, height),
    })
}

/// Everything that the sheets say about paper. They have to be parsed for it.
pub fn paper(sheets: &[Stylesheet], viewport: Viewport) -> PaperStyle {
    let units = Units {
        em: 16.0,
        rem: 16.0,
        viewport,
    };
    let all = || sheets.iter().flat_map(|sheet| &sheet.pages);
    let of = |important| all().filter(move |own| own.important == important);
    let mut out = PaperStyle::default();
    for Declaration {
        property, value, ..
    } in of(false).chain(of(true))
    {
        let Property::Known(name) = property else {
            continue;
        };
        let side = |text: &str| match text {
            "auto" => Some(Size::ZERO),
            _ => length(text, units),
        };
        let value = value.trim();
        match *name {
            "size" if value == "auto" => out.size = None,
            "size" => out.size = size(value, units).or(out.size),
            "margin" => {
                let sides: Option<Vec<_>> = value.split_ascii_whitespace().map(side).collect();
                let (top, right, bottom, left) = match sides.as_deref() {
                    Some([all]) => (*all, *all, *all, *all),
                    Some([y, x]) => (*y, *x, *y, *x),
                    Some([top, x, bottom]) => (*top, *x, *bottom, *x),
                    Some([top, right, bottom, left]) => (*top, *right, *bottom, *left),
                    _ => continue,
                };
                out.margin = Edges {
                    top: Some(top),
                    right: Some(right),
                    bottom: Some(bottom),
                    left: Some(left),
                };
            }
            "margin-top" => out.margin.top = side(value).or(out.margin.top),
            "margin-right" => out.margin.right = side(value).or(out.margin.right),
            "margin-bottom" => out.margin.bottom = side(value).or(out.margin.bottom),
            "margin-left" => out.margin.left = side(value).or(out.margin.left),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Break, Color, Position, compute};

    const VIEW: Viewport = Viewport {
        width: 700.0,
        height: 1000.0,
    };

    fn sheet(css: &str) -> Stylesheet {
        Stylesheet::parse_for_print(css, VIEW, &|_| None)
    }

    fn found(css: &str) -> PaperStyle {
        paper(&[sheet(css)], VIEW)
    }

    #[test]
    fn reads_paper() {
        let inch = |inches: f32| Some(Size::Px(inches * 96.0));
        let own = found("@page { size: letter landscape; margin: 1in 2in } @page{margin-top:0}");
        assert_eq!(
            own.size,
            Some(PaperSize::Fixed(279.4 * PER_MM, 215.9 * PER_MM))
        );
        let margin = own.margin;
        assert_eq!((margin.right, margin.bottom), (inch(2.0), inch(1.0)));
        assert_eq!((margin.top, margin.left), (inch(0.0), inch(2.0)));
        assert_eq!(
            found("@page{size:landscape}").size,
            Some(PaperSize::Landscape)
        );
        assert_eq!(
            found("@page{size:4in 6in}").size,
            Some(PaperSize::Fixed(384.0, 576.0))
        );
        // Nonsense, and rules for single sheets, are left out.
        for css in [
            "@page{size:1px; margin:x}",
            "@page{size:1em 2em 3em}",
            "@page{size:1e30in}",
            "@page :first{size:a4; margin:0}",
            "@media screen{@page{size:a4}}",
            "@page",
            "@page{",
            "@page{size}",
        ] {
            assert_eq!(found(css), PaperStyle::default(), "{css}");
        }
        assert!(Stylesheet::parse("@page{size:a4}", VIEW).pages.is_empty());
    }

    #[test]
    fn knows_the_rules_for_paper() {
        let css = "@media print{p{color:red}} @media screen{p{color:lime}} \
                   @media not print{p{color:lime}} @media print and (max-width:800px){a{color:red}}";
        assert_eq!(sheet(css).rules.len(), 2);
        assert_eq!(Stylesheet::parse(css, VIEW).rules.len(), 2);
    }

    #[test]
    fn changes_styles_for_paper() {
        let doc = fang_html::parse("<body><p>x<b>y</b><i>z</i>");
        let css = "body{background:black; color:white} p{page-break-before:always; \
                   break-inside:avoid; position:fixed} b{print-color-adjust:exact; color:white; \
                   background:red} i{color:#00f}";
        let mut styles = compute(&doc, &[sheet(css)], VIEW);
        let of = |name: &str| doc.find(name).unwrap();
        styles.print(false);
        let before = styles.hide(of("i"));
        assert_eq!(styles.get(of("i")).display, crate::Display::None);
        styles.show(of("i"), before);
        let p = styles.get(of("p"));
        assert_eq!(p.rare().breaks.before, Break::Always);
        assert_eq!(p.rare().breaks.inside, Break::Avoid);
        assert_eq!(p.position, Position::Absolute);
        assert_eq!(p.color, Color::rgb(0x54_5454));
        assert_eq!(styles.canvas().unwrap().background.a, 0);
        let b = styles.get(of("b"));
        assert_eq!(
            (b.color, b.background),
            (Color::WHITE, Color::rgb(0xff_0000))
        );
        assert_eq!(styles.get(of("i")).color, Color::rgb(0xff));
    }
}
