use crate::face::Source;
use crate::web::WebFonts;
use crate::{Bitmap, Font, Fonts, Pixels, unpack};
use fang_css::{Color, Family, FontFace, FontSource, Lang};
use std::sync::Arc;

const FONT: Font = Font::new(Family::System, 16.0);

fn draw(fonts: &Fonts, font: Font, text: &str) -> Vec<(i32, i32, usize, Vec<u8>)> {
    let mut found = Vec::new();
    let add = |left: i32, top: i32, bitmap: &Bitmap| {
        let (Pixels::Mask(data) | Pixels::Color(data)) = &bitmap.pixels;
        found.push((left, top, bitmap.width, data.clone()));
    };
    fonts.draw(font, text, (0.0, 50.0), Color::BLACK, 0.0..1000.0, add);
    found
}

#[test]
fn places_parts_of_a_text() {
    let fonts = Fonts::new();
    let font = Font::new(Family::Sans, 16.0);
    let width = |text| fonts.width(font, text);
    let close = |a: f32, b: f32| (a - b).abs() < 0.01;
    let place = fonts.place(font, "one two", 4..7);
    assert!(close(place.start, width("one ")) && close(place.end, width("one two")));
    let rtl = Font { rtl: true, ..font };
    let text = "אחת שתיים";
    let first = fonts.place(rtl, text, 0..6);
    let second = fonts.place(rtl, text, 7..text.len());
    assert!(close(first.end, width(text)) && close(second.start, 0.0));
    assert!(second.end < first.start);
    // Half of a letter with its accent.
    let whole = fonts.place(font, "e\u{301}x", 0..1);
    assert!(close(whole.end, width("e\u{301}")));
    assert_eq!(fonts.place(font, "", 0..0), 0.0..0.0);
}

#[test]
fn measures_text() {
    let fonts = Fonts::new();
    let width = fonts.width(FONT, "Hello");
    assert!((20.0..60.0).contains(&width), "{width}");
    let double = fonts.width(Font { size: 32.0, ..FONT }, "Hello");
    assert!((double - 2.0 * width).abs() < 0.01);
    assert_eq!(fonts.width(FONT, "\u{ad}\u{200b}"), 0.0);
    let two = fonts.width(FONT, "Hello Hello");
    assert!((two - 2.0 * width - fonts.advance(FONT, ' ')).abs() < 0.01);
    let spaced = Font {
        letter_spacing: 64,
        word_spacing: 128,
        ..FONT
    };
    assert!((fonts.width(spaced, "Hello Hello") - two - 13.0).abs() < 0.1);
    // Times is 18 pixels high in all browsers.
    let times = fonts.metrics(Font::new(Family::Serif, 16.0));
    assert_eq!(
        (times.ascent, times.descent, times.height),
        (14.0, 3.0, 18.0)
    );
}

#[test]
fn cuts_text_between_letters() {
    let fonts = Fonts::new();
    for (text, ends) in [
        ("ab c", vec![1, 2, 3, 4]),
        ("e\u{301}a", vec![3, 4]),
        ("سلام", vec![2, 6, 8]),
        ("👍🏽x", vec![8, 9]),
    ] {
        let font = Font::new(Family::Sans, 16.0);
        let clusters = fonts.clusters(font, text);
        assert_eq!(
            clusters.iter().map(|c| c.0).collect::<Vec<_>>(),
            ends,
            "{text}"
        );
        let sum: f32 = clusters.iter().map(|c| c.1).sum();
        assert!((sum - fonts.width(font, text)).abs() < 0.01, "{text}");
    }
    let (end, width) = fonts.fit(FONT, "Hello", fonts.width(FONT, "Hel") + 1.0);
    assert_eq!(end, 3);
    assert!(width > 10.0);
    assert_eq!(fonts.fit(FONT, "Hello", 1000.0).0, 5);
}

#[test]
fn draws_turkish_letters() {
    let fonts = Fonts::new();
    for char in "ğĞıİşŞçÇöÖüÜ".chars() {
        let glyphs = draw(&fonts, FONT, &char.to_string());
        assert!(
            glyphs[0].3.iter().any(|c| *c > 128) && glyphs[0].1 < 50,
            "{char}"
        );
    }
    assert!(draw(&fonts, FONT, "  ").is_empty());
}

#[test]
fn shapes_scripts() {
    let fonts = Fonts::new();
    let width = |text: &str| fonts.width(FONT, text);
    // Joined letters are narrower than single ones.
    assert!(width("ببب") < 3.0 * width("ب") - 1.0);
    // Letters appear from the right.
    let glyphs = draw(&fonts, Font { rtl: true, ..FONT }, "אב גד");
    let single = draw(&fonts, FONT, "ד");
    assert_eq!(glyphs.len(), 4);
    assert_eq!((glyphs[0].2, &glyphs[0].3), (single[0].2, &single[0].3));
    // A mark has no width of its own.
    assert!((width("e\u{301}") - width("é")).abs() < 0.01);
    // A font without the character would show a box.
    assert_ne!(draw(&fonts, FONT, "।"), draw(&fonts, FONT, "\u{10ffff}"));
    // Every script has a real font, which is wider than nothing.
    for text in ["हिन्दी", "ไทย", "漢字", "かな", "한국어", "தமிழ்", "★"]
    {
        assert!(
            !draw(&fonts, FONT, text).is_empty() && width(text) > 5.0,
            "{text}"
        );
    }
}

#[test]
fn draws_emoji_in_color() {
    let fonts = Fonts::new();
    let one = |text: &str| {
        let mut color = Vec::new();
        fonts.draw(
            FONT,
            text,
            (0.0, 20.0),
            Color::BLACK,
            0.0..99.0,
            |_, _, bitmap| {
                color.push(matches!(&bitmap.pixels, Pixels::Color(data)
                if data.chunks(4).any(|pixel| pixel[0].abs_diff(pixel[2]) > 50)));
            },
        );
        color
    };
    // Joined emoji and those with a skin tone are one picture.
    for text in ["😀", "👍🏽", "👩‍💻", "❤\u{fe0f}"] {
        assert_eq!(one(text), [true], "{text}");
    }
    assert_eq!(one("a"), [false]);
}

#[test]
fn imitates_missing_styles() {
    let fonts = Fonts::new();
    let symbol = Font::new(Family::parse("Segoe UI Symbol").unwrap(), 20.0);
    let ink = |font| -> u32 {
        let glyphs = draw(&fonts, font, "l");
        glyphs[0].3.iter().map(|c| u32::from(*c)).sum()
    };
    let bold = Font {
        weight: 700,
        ..symbol
    };
    let italic = Font {
        italic: true,
        ..symbol
    };
    assert!(ink(bold) > ink(symbol) * 5 / 4);
    assert!(draw(&fonts, italic, "l")[0].2 > draw(&fonts, symbol, "l")[0].2);
}

#[test]
fn places_small_letters_between_pixels() {
    use crate::place;
    assert_eq!(place(1.3, 16.0), (1, 1));
    assert_eq!(place(-0.25, 16.0), (-1, 3));
    assert_eq!(place(1.9, 16.0), (2, 0));
    assert_eq!(place(1.3, 40.0), (1, 0));
}

fn arial() -> Vec<u8> {
    let windows = std::env::var("SystemRoot").unwrap();
    std::fs::read(format!("{windows}/Fonts/arial.ttf")).unwrap()
}

fn rule(url: &str, ranges: Vec<(u32, u32)>) -> FontFace {
    FontFace {
        family: "page".into(),
        weight: (400, 400),
        italic: false,
        sources: vec![
            FontSource::Local("no such font".into()),
            FontSource::Url(url.into()),
            FontSource::Url("second".into()),
        ],
        ranges,
    }
}

#[test]
fn loads_page_fonts_when_needed() {
    let web = Arc::new(WebFonts::new(vec![
        rule("latin", vec![(0, 0xff)]),
        rule("greek", vec![(0x370, 0x3ff)]),
    ]));
    let fonts = Fonts::new().with(&web);
    let font = Font::new(Family::parse("Page, Consolas").unwrap(), 16.0);
    assert!(web.wanted().is_empty());
    let before = fonts.width(font, "iiii");
    assert_eq!(web.wanted(), ["latin".into()]);
    assert!(web.wanted().is_empty());
    // The first address fails, the second works.
    web.add("latin", None);
    fonts.width(font, "iiii");
    assert_eq!(web.wanted(), ["second".into()]);
    web.add("second", unpack(arial()));
    assert!(fonts.width(font, "iiii") < before / 2.0);
    // Consolas has this letter, but the page prefers its own font.
    fonts.width(font, "α");
    assert_eq!(web.wanted(), ["greek".into()]);
    web.add("greek", Some(b"no font".to_vec()));
    fonts.width(font, "α β");
    web.add("second", None);
    fonts.width(font, "αβγ");
    assert!(web.wanted().is_empty());
    web.add("unknown", None);
    // More rules arrive, and what is there or on its way stays.
    let more = web.rules().iter().cloned().chain([rule("x", Vec::new())]);
    let more = Arc::new(web.update(more.collect()));
    assert!(fonts.with(&more).width(font, "iiii") < before / 2.0);
    fonts.with(&more).width(font, "ж");
    assert_eq!(more.wanted(), ["x".into()]);
    let next = Arc::new(more.update(more.rules().to_vec()));
    next.add("x", unpack(arial()));
    fonts.with(&next).width(font, "ж");
    assert!(next.wanted().is_empty());
    // Installed fonts can be used by their full name.
    let local = FontFace {
        sources: vec![FontSource::Local("arial".into())],
        ..rule("", Vec::new())
    };
    let web = Arc::new(WebFonts::new(vec![local]));
    assert!(fonts.with(&web).width(font, "iiii") < before / 2.0);
}

/// Pseudo random numbers, the same in every run.
fn random(state: &mut u32) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state as usize
}

fn use_font(data: Vec<u8>) {
    let Some(data) = unpack(data) else {
        return;
    };
    let web = Arc::new(WebFonts::new(vec![FontFace {
        sources: vec![FontSource::Url("x".into())],
        ..rule("x", Vec::new())
    }]));
    let fonts = Fonts::new().with(&web);
    let font = Font {
        weight: 700,
        italic: true,
        lang: Lang::parse("tr"),
        ..Font::new(Family::parse("page").unwrap(), 20.0)
    };
    fonts.width(font, "a");
    web.wanted();
    web.add("x", Some(data));
    for text in ["Affine fi Te\u{301}st", "سلام", "हिन्दी", "😀👩‍💻"] {
        let width = fonts.width(font, text);
        assert!(width.is_finite() && width >= 0.0);
        fonts.clusters(font, text);
        draw(&fonts, font, text);
    }
    let metrics = fonts.metrics(font);
    assert!((0.0..200.0).contains(&metrics.height));
}

/// Damages single bytes, most of them in the tables that are read first.
fn damage(data: &mut [u8], state: &mut u32) {
    for _ in 0..1 + random(state) % 8 {
        let end = match random(state) % 3 {
            0 => data.len(),
            1 => data.len().min(512),
            _ => data.len().min(20_000),
        };
        data[random(state) % end] = random(state) as u8;
    }
}

#[test]
fn survives_hostile_fonts() {
    let good = arial();
    let rounds = std::env::var("FANG_FUZZ").map_or(60, |rounds| rounds.parse().unwrap());
    let mut state = std::env::var("FANG_SEED").map_or(1, |seed| seed.parse().unwrap());
    let windows = std::env::var("SystemRoot").unwrap();
    let emoji = std::fs::read(format!("{windows}/Fonts/seguiemj.ttf")).unwrap_or(good.clone());
    for round in 0..rounds {
        let mut data = if round % 4 == 0 {
            emoji.clone()
        } else {
            good.clone()
        };
        damage(&mut data, &mut state);
        if round % 8 == 1 {
            data.truncate(random(&mut state) % data.len());
        }
        use_font(data);
    }
    for junk in [
        &b""[..],
        b"wOFF",
        b"wOF2",
        b"\0\x01\0\0",
        b"ttcf\0\x01\0\0\xff\xff\xff\xff",
    ] {
        use_font(junk.to_vec());
    }
}

/// Packs a font like a web server would.
fn woff(font: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let word = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap());
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let mut head = b"wOFF".to_vec();
    head.extend(&font[..4]);
    head.extend([0; 4]);
    head.extend([font[4], font[5], 0, 0]);
    head.extend([0; 28]);
    let mut body = Vec::new();
    for table in 0..count {
        let at = 12 + table * 16;
        let (offset, length) = (word(at + 8) as usize, word(at + 12));
        let data = &font[offset..][..length as usize];
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(data).unwrap();
        let packed = packed.finish().unwrap();
        let packed = if packed.len() < data.len() {
            &packed
        } else {
            data
        };
        let place = (44 + count * 20 + body.len()) as u32;
        head.extend(&font[at..at + 4]);
        for number in [place, packed.len() as u32, length, word(at + 4)] {
            head.extend(number.to_be_bytes());
        }
        body.extend(packed);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    head.extend(body);
    let length = head.len() as u32;
    head[8..12].copy_from_slice(&length.to_be_bytes());
    head
}

/// The same as woff2, with everything stored as it is.
fn woff2(font: &[u8]) -> Vec<u8> {
    fn variable(number: u32) -> Vec<u8> {
        let part = |at: u32| (number >> (7 * at)) as u8 & 0x7f | if at > 0 { 0x80 } else { 0 };
        let first = (0..5).rev().find(|at| part(*at) & 0x7f != 0).unwrap_or(0);
        (0..=first).rev().map(part).collect()
    }
    let (mut tables, mut data) = (Vec::new(), Vec::new());
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    for entry in font[12..].as_chunks::<16>().0.iter().take(count) {
        let number = |at: usize| u32::from_be_bytes(entry[at..at + 4].try_into().unwrap());
        let tag = &entry[..4];
        // Glyphs are usually rewritten, which has to be declined.
        let plain = if tag == b"glyf" || tag == b"loca" {
            3 << 6
        } else {
            0
        };
        tables.push(plain | 63);
        tables.extend(tag);
        tables.extend(variable(number(12)));
        data.extend(&font[number(8) as usize..][..number(12) as usize]);
    }
    let mut packed = Vec::new();
    for (index, block) in data.chunks(1 << 16).enumerate() {
        // The first block also has a bit for the size of the window.
        let head = ((block.len() as u32 - 1) << 3 | 1 << 19) << u32::from(index == 0);
        packed.extend(&head.to_le_bytes()[..3]);
        packed.extend(block);
    }
    packed.push(3);
    let mut file = b"wOF2".to_vec();
    file.extend(&font[..4]);
    let length = 48 + tables.len() + packed.len();
    file.extend((length.next_multiple_of(4) as u32).to_be_bytes());
    file.extend([font[4], font[5], 0, 0]);
    file.extend((font.len() as u32).to_be_bytes());
    file.extend((packed.len() as u32).to_be_bytes());
    file.resize(48, 0);
    file.extend(tables);
    file.extend(packed);
    file.resize(file.len().next_multiple_of(4), 0);
    file
}

#[test]
fn unpacks_woff2() {
    let good = arial();
    let packed = woff2(&good);
    let font = unpack(packed.clone()).unwrap();
    assert!(Source::new(read_fonts::model::Blob::Shared(Arc::new(font)), 0).is_some());
    let mut state = 5;
    for _ in 0..200 {
        let mut data = packed.clone();
        damage(&mut data[..600], &mut state);
        let _ = unpack(data);
    }
}

#[test]
fn unpacks_woff_within_limits() {
    let good = arial();
    let packed = woff(&good);
    assert!(packed.len() < good.len());
    let font = unpack(packed.clone()).unwrap();
    assert!(Source::new(read_fonts::model::Blob::Shared(Arc::new(font)), 0).is_some());
    // A table that claims to be huge.
    let mut bomb = packed.clone();
    bomb[44 + 12] = 0x7f;
    assert_eq!(unpack(bomb), None);
    let mut state = 7;
    for _ in 0..200 {
        let mut data = packed.clone();
        damage(&mut data[..600], &mut state);
        let _ = unpack(data);
    }
}
