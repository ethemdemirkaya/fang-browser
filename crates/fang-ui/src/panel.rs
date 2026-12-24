//! Simple parts that menus, dialogs and the browser's own pages are made of. Text is only ever
//! drawn, never interpreted, so titles from the web cannot do anything here.

use crate::draw::{
    ACCENT, DIM, FIELD, ICON, Pen, SELECTION, TEXT, center, draw_field, fit, fit_file, lit,
};
use crate::icons::Icon;
use crate::{TextField, rect};
use fang_css::{Color, Family};
use fang_image::Image;
use fang_layout::Rect;
use fang_paint::{Canvas, Flat};
use fang_text::{Font, Fonts};
use std::borrow::Cow;
use std::ops::Range;
use std::rc::Rc;

/// Background of [`Look::Card`], for pictures that lie on one.
pub const CARD: Color = Color::rgb(0x1f1f23);

const CHOSEN: Color = Color {
    a: 44,
    ..Color::WHITE
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Small,
    Normal,
    /// Name of a group of rows.
    Heading,
    /// Name of a page or dialog.
    Title,
    Number,
    Clock,
}

impl Type {
    fn font(self) -> Font {
        let (size, weight) = match self {
            Self::Small => (12.0, 400),
            Self::Normal => (14.0, 400),
            Self::Heading => (14.0, 700),
            Self::Title => (20.0, 700),
            Self::Number => (26.0, 700),
            Self::Clock => (52.0, 400),
        };
        Font {
            weight,
            ..Font::new(Family::System, size)
        }
    }
}

impl Type {
    fn marked(self, bold: bool) -> Font {
        let font = self.font();
        Font {
            weight: if bold { 700 } else { font.weight },
            ..font
        }
    }
}

pub fn text_width(fonts: &Fonts, kind: Type, text: &str) -> f32 {
    fonts.width(kind.font(), text)
}

/// The width of a [`Look::Marked`] text.
pub fn marked_width(fonts: &Fonts, kind: Type, text: &str, marks: &[Range<usize>]) -> f32 {
    let parts = parts(text, marks).map(|(part, bold)| fonts.width(kind.marked(bold), part));
    parts.sum()
}

/// Splits text into the marked parts and what is between them.
fn parts<'a>(text: &'a str, marks: &'a [Range<usize>]) -> impl Iterator<Item = (&'a str, bool)> {
    let mut end = 0;
    let marked = marks.iter().flat_map(move |mark| {
        let before = end..mark.start;
        end = mark.end;
        [(before, false), (mark.clone(), true)]
    });
    let rest = marks.last().map_or(0, |mark| mark.end)..text.len();
    marked
        .chain([(rest, false)])
        // Marks that do not fit the text are only a missing emphasis.
        .filter_map(|(range, bold)| Some((text.get(range)?, bold)))
        .filter(|(part, _)| !part.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Plain,
    /// What most people want.
    Primary,
    /// The chosen one of several.
    Chosen,
}

pub enum Look<'a> {
    /// Background of a popup or dialog. Stops clicks from reaching what is behind it.
    Box,
    /// Plain background, which also stops clicks.
    Ground(Color),
    Line,
    /// Background of rows that belong together.
    Card,
    /// Rounded, and lets something of what is behind it through.
    Shade(Color),
    /// Lights up under the mouse.
    Row,
    /// Nothing to see. Keeps the place of something that comes and goes.
    Blank,
    /// A row that is chosen with the keyboard.
    ChosenRow,
    /// The icon of a site, or a globe.
    Site(Option<&'a Image>),
    /// Text in which some parts stand out, in the order they come.
    Marked {
        text: &'a str,
        marks: &'a [Range<usize>],
        kind: Type,
        dim: bool,
    },
    /// One of several choices below each other.
    Choice {
        label: Cow<'a, str>,
        on: bool,
    },
    Text {
        text: Cow<'a, str>,
        kind: Type,
        dim: bool,
    },
    /// The name of a file. It keeps its ending when there is no room.
    File(Cow<'a, str>),
    /// How much of something is done, from 0 to 1.
    Progress(f32),
    /// Text in a color of its own.
    Colored {
        text: Cow<'a, str>,
        kind: Type,
        color: Color,
    },
    Button {
        label: Cow<'a, str>,
        kind: Button,
    },
    /// A round sign with an icon.
    Sign(Icon, Color),
    /// The shield of the button in the address bar.
    Shield {
        on: bool,
    },
    /// Shows whether something is on, which is 1. As large as its area. On its way it is between 0 and 1.
    Switch(f32),
    /// A chapter in a list of chapters.
    Chapter {
        icon: Icon,
        label: Cow<'a, str>,
        chosen: bool,
    },
    /// A site: its icon, or a letter if it has none, on a square with a name below.
    Tile {
        icon: Option<&'a Image>,
        letter: char,
        color: Color,
        label: Cow<'a, str>,
    },
    /// A picture in its own size at the left upper corner of the area.
    Picture {
        flat: Rc<Flat>,
        chosen: bool,
    },
    /// An icon, turned clockwise by a number of quarters.
    Icon(Icon, u8),
    Check {
        label: Cow<'a, str>,
        on: bool,
    },
    /// A line of a menu.
    Item {
        label: Cow<'a, str>,
        detail: Cow<'a, str>,
    },
    Field {
        field: &'a TextField,
        focused: bool,
        placeholder: &'a str,
    },
}

pub struct Element<'a, A> {
    pub area: Rect,
    pub look: Look<'a>,
    /// What a click does.
    pub action: Option<A>,
}

/// The topmost element at a position that reacts to the mouse or hides what is behind it.
pub fn hit_panel<A>(elements: &[Element<A>], x: f32, y: f32) -> Option<usize> {
    elements.iter().rposition(|element| {
        element.area.contains(x, y)
            && (element.action.is_some() || matches!(element.look, Look::Box | Look::Ground(_)))
    })
}

/// Byte offset in the text of a [`Look::Field`] for a mouse position.
pub fn field_offset(fonts: &Fonts, area: Rect, field: &TextField, x: f32) -> usize {
    crate::draw::text_offset(fonts, field_text(area), field, true, x)
}

fn field_text(area: Rect) -> Rect {
    let y = area.y + (area.height - 32.0) / 2.0;
    rect(area.x + 10.0, y, area.width - 20.0, 32.0)
}

pub fn draw_panel<A>(
    elements: &[Element<A>],
    glow: &[(usize, f32)],
    fonts: &Fonts,
    canvas: &mut Canvas,
    scale: f32,
) {
    let mut pen = Pen {
        canvas,
        fonts,
        scale,
    };
    for (index, element) in elements.iter().enumerate() {
        let glow = glow.iter().find(|(lit, _)| *lit == index);
        draw_element(element, glow.map_or(0.0, |(_, glow)| *glow), &mut pen);
    }
}

fn draw_element<A>(element: &Element<A>, glow: f32, pen: &mut Pen) {
    let area = element.area;
    let (x, middle) = (area.x, area.y + area.height / 2.0);
    let glow = if element.action.is_some() { glow } else { 0.0 };
    let hover = glow > 0.0;
    let label = |pen: &mut Pen, x: f32, text: &str, kind: Type, width: f32, color: Color| {
        let font = kind.font();
        let text = fit(pen.fonts, font, text, width);
        pen.text(x, middle + font.size * 0.35, &text, font, color);
    };
    match &element.look {
        Look::Box => {
            let edge = rect(x - 1.0, area.y - 1.0, area.width + 2.0, area.height + 2.0);
            pen.rounded(edge, 9.0, Color::rgb(0x4a4a4d));
            pen.rounded(area, 8.0, Color::rgb(0x27272a));
        }
        Look::Ground(color) => pen.fill(area, *color),
        Look::Line => pen.fill(area, Color::rgb(0x3c3c3f)),
        Look::Row => {
            if hover {
                pen.rounded(area, 6.0, lit(glow));
            }
        }
        Look::Card => pen.rounded(area, 10.0, CARD),
        Look::Blank => {}
        Look::File(name) => {
            let font = Type::Normal.font();
            let name = fit_file(pen.fonts, font, name, area.width);
            pen.text(x, middle + font.size * 0.35, &name, font, TEXT);
        }
        Look::Progress(part) => {
            pen.rounded(area, area.height / 2.0, Color::rgb(0x4a4a4d));
            let width = area.width * part.clamp(0.0, 1.0);
            let done = rect(x, area.y, width.max(area.height), area.height);
            pen.rounded(done, area.height / 2.0, ACCENT);
        }
        Look::Shade(color) => pen.rounded(area, 10.0, *color),
        Look::Colored { text, kind, color } => label(pen, x, text, *kind, area.width, *color),
        Look::Sign(icon, color) => {
            let size = area.width.min(area.height);
            pen.rounded(area, size / 2.0, *color);
            pen.icon(icon, center(area), size * 0.62, ICON);
        }
        Look::Shield { on } => {
            let size = area.width.min(area.height);
            crate::shields::shield(pen, center(area), size, *on);
        }
        Look::Switch(on) => {
            let large = area.height / 20.0;
            let track = rect(x, middle - 10.0 * large, 36.0 * large, 20.0 * large);
            pen.rounded(track, 10.0 * large, Color::rgb(0x55555a));
            let color = Color {
                a: (255.0 * on).round() as u8,
                ..ACCENT
            };
            pen.rounded(track, 10.0 * large, color);
            let left = x + (3.0 + 16.0 * on) * large;
            let size = 14.0 * large;
            pen.rounded(
                rect(left, middle - size / 2.0, size, size),
                size / 2.0,
                ICON,
            );
        }
        Look::Chapter {
            icon,
            label: text,
            chosen,
        } => {
            if *chosen {
                pen.rounded(area, 8.0, CARD);
                pen.rounded(rect(x, middle - 9.0, 3.0, 18.0), 1.5, ACCENT);
            } else if hover {
                pen.rounded(area, 8.0, lit(glow));
            }
            let color = if *chosen { TEXT } else { DIM };
            pen.icon(icon, (x + 24.0, middle), 16.0, color);
            if area.width > 60.0 {
                label(pen, x + 44.0, text, Type::Normal, area.width - 52.0, color);
            }
        }
        Look::Tile {
            icon,
            letter,
            color,
            label: text,
        } => {
            if hover {
                pen.rounded(area, 10.0, lit(glow));
            }
            let square = rect(x + (area.width - 48.0) / 2.0, area.y + 10.0, 48.0, 48.0);
            if icon.is_some() {
                // Icons are made for bright tabs, so dark ones would vanish on a dark square.
                pen.rounded(square, 14.0, Color::rgb(0xf1f0ee));
                pen.site_icon(*icon, center(square), 32.0, DIM);
            } else {
                pen.rounded(square, 14.0, *color);
                let font = Type::Number.font();
                let letter = letter.to_string();
                let left = x + (area.width - pen.fonts.width(font, &letter)) / 2.0;
                pen.text(left, area.y + 43.0, &letter, font, ICON);
            }
            let font = Type::Small.font();
            let text = fit(pen.fonts, font, text, area.width - 10.0);
            let left = x + (area.width - pen.fonts.width(font, &text)) / 2.0;
            pen.text(left, area.y + 77.0, &text, font, TEXT);
        }
        Look::Picture { flat, chosen } => {
            if *chosen || hover {
                let color = if *chosen {
                    ACCENT
                } else {
                    Color {
                        a: (255.0 * glow).round() as u8,
                        ..DIM
                    }
                };
                let edge = rect(x - 3.0, area.y - 3.0, area.width + 6.0, area.height + 6.0);
                pen.rounded(edge, 5.0, color);
            }
            pen.flat(flat, (x, area.y));
        }
        Look::ChosenRow => pen.rounded(area, 6.0, CHOSEN),
        Look::Site(picture) => {
            let size = area.width.min(area.height);
            pen.site_icon(*picture, center(area), size, DIM);
        }
        Look::Marked {
            text,
            marks,
            kind,
            dim,
        } => {
            let color = if *dim { DIM } else { TEXT };
            let mut left = x;
            for (part, bold) in parts(text, marks) {
                let font = kind.marked(bold);
                let room = x + area.width - left;
                let shown = fit(pen.fonts, font, part, room);
                pen.text(left, middle + font.size * 0.35, &shown, font, color);
                if shown != part {
                    break;
                }
                left += pen.fonts.width(font, part);
            }
        }
        Look::Choice { label: text, on } => {
            let at = (x + 8.0, middle);
            let circle = |size: f32| rect(at.0 - size / 2.0, at.1 - size / 2.0, size, size);
            pen.rounded(circle(16.0), 8.0, if *on { SELECTION } else { DIM });
            if !on {
                pen.rounded(circle(13.0), 6.5, FIELD);
            } else {
                pen.rounded(circle(8.0), 4.0, TEXT);
            }
            if hover {
                pen.rounded(circle(16.0), 8.0, lit(glow));
            }
            label(pen, x + 26.0, text, Type::Normal, area.width - 26.0, TEXT);
        }
        Look::Text { text, kind, dim } => {
            let color = if *dim { DIM } else { TEXT };
            label(pen, x, text, *kind, area.width, color);
        }
        Look::Button { label: text, kind } => {
            let color = match kind {
                Button::Plain => Color::rgb(0x3a3a3e),
                Button::Primary => ACCENT,
                Button::Chosen => SELECTION,
            };
            pen.rounded(area, 8.0, color);
            if hover {
                pen.rounded(area, 8.0, lit(glow));
            }
            let width = text_width(pen.fonts, Type::Small, text).min(area.width - 8.0);
            let left = x + (area.width - width) / 2.0;
            label(pen, left, text, Type::Small, area.width - 8.0, TEXT);
        }
        Look::Icon(icon, turns) => {
            if hover {
                pen.rounded(area, 6.0, lit(glow));
            }
            pen.turned_icon(icon, *turns, center(area), 15.0, ICON);
        }
        Look::Check { label: text, on } => {
            let square = rect(x, middle - 8.0, 16.0, 16.0);
            pen.rounded(square, 4.0, if *on { SELECTION } else { DIM });
            if !on {
                pen.rounded(rect(x + 1.5, middle - 6.5, 13.0, 13.0), 3.0, FIELD);
            }
            if *on {
                let tick = [
                    (x + 4.0, middle),
                    (x + 7.0, middle + 3.5),
                    (x + 12.5, middle - 3.5),
                ];
                pen.lines(&tick, 1.6, TEXT);
            }
            if hover {
                pen.rounded(square, 4.0, lit(glow));
            }
            label(pen, x + 26.0, text, Type::Normal, area.width - 26.0, TEXT);
        }
        Look::Item {
            label: text,
            detail,
        } => {
            if hover {
                let inner = rect(x + 4.0, area.y, area.width - 8.0, area.height);
                pen.rounded(inner, 6.0, lit(glow));
            }
            let width = text_width(pen.fonts, Type::Small, detail);
            let right = x + area.width - 18.0 - width;
            label(pen, x + 18.0, text, Type::Small, right - x - 26.0, TEXT);
            label(pen, right, detail, Type::Small, width + 1.0, DIM);
        }
        Look::Field {
            field,
            focused,
            placeholder,
        } => {
            if *focused {
                let ring = rect(x - 2.0, area.y - 2.0, area.width + 4.0, area.height + 4.0);
                pen.rounded(ring, 10.0, ACCENT);
            }
            pen.rounded(area, 8.0, FIELD);
            let inside = field_text(area);
            if field.text().is_empty() {
                label(pen, inside.x, placeholder, Type::Normal, inside.width, DIM);
            }
            draw_field(pen, inside, field, *focused);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons;

    fn element(look: Look, action: Option<u8>) -> Element<u8> {
        Element {
            area: rect(10.0, 10.0, 100.0, 40.0),
            look,
            action,
        }
    }

    #[test]
    fn finds_the_topmost_element() {
        let text = || Look::Text {
            text: "<b>x</b>".into(),
            kind: Type::Small,
            dim: false,
        };
        let elements = [
            element(Look::Row, Some(1)),
            element(Look::Row, Some(2)),
            element(text(), None),
        ];
        assert_eq!(hit_panel(&elements, 20.0, 20.0), Some(1));
        assert_eq!(hit_panel(&elements, 5.0, 20.0), None);
        let hidden = [element(Look::Row, Some(1)), element(Look::Box, None)];
        assert_eq!(hit_panel(&hidden, 20.0, 20.0), Some(1));
    }

    #[test]
    fn draws_every_look() {
        let fonts = Fonts::new();
        let mut field = TextField::default();
        field.set("ışık ".repeat(20).as_str());
        field.select_all();
        let long = "wide".repeat(100);
        let picture = Image {
            width: 1,
            height: 1,
            pixels: vec![255; 4],
            complete: true,
        };
        let looks = || {
            [
                Look::Box,
                Look::Ground(Color::BLACK),
                Look::Line,
                Look::Row,
                Look::Button {
                    label: "x".repeat(200).into(),
                    kind: Button::Primary,
                },
                Look::Card,
                Look::Switch(1.0),
                Look::Icon(icons::BACK, 1),
                Look::Chapter {
                    icon: icons::LOCK,
                    label: "x".repeat(200).into(),
                    chosen: true,
                },
                Look::Colored {
                    text: "x".repeat(200).into(),
                    kind: Type::Normal,
                    color: Color::WHITE,
                },
                Look::Tile {
                    icon: Some(&picture),
                    letter: 'a',
                    color: Color::WHITE,
                    label: "a".into(),
                },
                Look::ChosenRow,
                Look::File("x".repeat(200).into()),
                Look::Progress(2.0),
                Look::Site(None),
                Look::Site(Some(&picture)),
                Look::Marked {
                    text: &long,
                    marks: &[0..5, 10..300],
                    kind: Type::Normal,
                    dim: false,
                },
                Look::Choice {
                    label: "a".into(),
                    on: true,
                },
                Look::Check {
                    label: "a".into(),
                    on: true,
                },
                Look::Item {
                    label: "a".into(),
                    detail: "Ctrl+A".into(),
                },
                Look::Field {
                    field: &field,
                    focused: true,
                    placeholder: "",
                },
            ]
        };
        for (index, look) in looks().into_iter().enumerate() {
            let mut pixels = vec![0; 130 * 60];
            let mut canvas = Canvas {
                pixels: &mut pixels,
                width: 130,
                height: 60,
            };
            let elements = [element(look, Some(0))];
            draw_panel(&elements, &[(0, 1.0)], &fonts, &mut canvas, 1.0);
            let outside = (0..60).any(|y| pixels[y * 130 + 125] != 0);
            assert!(!outside, "look {index} draws outside its area");
            let changed = pixels.iter().any(|pixel| *pixel != 0);
            assert!(changed || index == 1, "look {index} draws nothing");
        }
    }

    #[test]
    fn splits_marked_text() {
        let split = |marks: &[Range<usize>]| -> Vec<(String, bool)> {
            let parts = parts("ışık ses", marks);
            parts.map(|(part, bold)| (part.to_owned(), bold)).collect()
        };
        let part = |text: &str, bold| (text.to_owned(), bold);
        assert_eq!(split(&[]), [part("ışık ses", false)]);
        assert_eq!(
            split(&[0..2, 8..11]),
            [part("ı", true), part("şık ", false), part("ses", true)]
        );
        // Not at the border of a character.
        assert_eq!(
            split(std::slice::from_ref(&(1..2))),
            [part("şık ses", false)]
        );
        let fonts = Fonts::new();
        let bold = marked_width(&fonts, Type::Small, "abc", std::slice::from_ref(&(0..3)));
        assert!(bold > text_width(&fonts, Type::Small, "abc"));
    }

    #[test]
    fn finds_the_character_under_the_mouse() {
        let fonts = Fonts::new();
        let mut field = TextField::default();
        field.set("ışık");
        let area = rect(0.0, 0.0, 200.0, 32.0);
        assert_eq!(field_offset(&fonts, area, &field, 0.0), 0);
        assert_eq!(
            field_offset(&fonts, area, &field, 190.0),
            field.text().len()
        );
    }
}
