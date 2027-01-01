//! Whole files. With `FANG_PDFS=<folder>` they are kept, to be looked at in other programs.

use crate::{Drawing, File, Source};
use fang_css::{Stylesheet, Viewport};
use fang_dom::{Document, NodeId};
use fang_image::{Image, ImageCache, Limits};
use fang_layout::Images;
use fang_sandbox::paper::{Glyphs, Part, Pixels};
use fang_text::Fonts;
use std::cell::RefCell;
use std::sync::Arc;

const SIZE: (f32, f32) = (400.0, 300.0);

/// Takes pictures from the test files of the crate that reads them.
struct Files<'a> {
    doc: &'a Document,
    cache: RefCell<ImageCache>,
}

impl Files<'_> {
    fn load(&self, name: &str) -> Option<Arc<[u8]>> {
        let mut cache = self.cache.borrow_mut();
        if cache.info(name).is_none() {
            let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../fang-image/tests/data/");
            let bytes = std::fs::read(format!("{folder}{name}")).ok()?;
            cache.insert(name, bytes).ok()?;
        }
        cache.bytes(name)
    }

    fn attr(&self, node: NodeId, name: &'static str) -> Option<String> {
        Some(self.doc.element(node)?.attr(name)?.to_string())
    }
}

impl Images for Files<'_> {
    fn size(&self, node: NodeId) -> Option<(f32, f32)> {
        self.background(&self.attr(node, "src")?)
    }

    fn background(&self, url: &str) -> Option<(f32, f32)> {
        self.load(url)?;
        let info = self.cache.borrow().info(url)?;
        Some((info.width as f32, info.height as f32))
    }
}

impl fang_paint::Pictures for Files<'_> {
    fn get(&self, node: NodeId, size: (u32, u32)) -> Option<Arc<Image>> {
        self.background(&self.attr(node, "src")?, size)
    }

    fn background(&self, url: &str, size: (u32, u32)) -> Option<Arc<Image>> {
        self.load(url)?;
        self.cache.borrow_mut().get(url, size)?.ok()
    }
}

impl Source for Files<'_> {
    fn file(&self, node: NodeId) -> Option<(String, Arc<[u8]>)> {
        self.file_behind(&self.attr(node, "src")?)
    }

    fn file_behind(&self, address: &str) -> Option<(String, Arc<[u8]>)> {
        Some((address.into(), self.load(address)?))
    }

    fn link(&self, node: NodeId) -> Option<String> {
        self.attr(node, "href")
    }
}

fn print(name: &str, html: &str, css: &str) -> (Vec<Part>, Vec<u8>) {
    let doc = fang_html::parse(html);
    let view = Viewport {
        width: SIZE.0,
        height: SIZE.1,
    };
    let sheet = Stylesheet::parse_for_print(css, view, &|_| None);
    let mut styles = fang_css::compute(&doc, &[sheet], view);
    let files = Files {
        doc: &doc,
        cache: RefCell::new(ImageCache::new(32 << 20, Limits::default())),
    };
    let fonts = Fonts::new();
    let sheets = fang_layout::sheets(&doc, &mut styles, &fonts, SIZE, &files, true);
    let mut drawing = Drawing::new();
    let mut parts = Vec::new();
    let paper = (SIZE.0 + 80.0, SIZE.1 + 80.0);
    for number in 0..sheets.len() {
        let page = sheets.sheet(number, (40.0, 40.0));
        drawing.sheet(&page, paper, &fonts, &files, &mut |part| parts.push(part));
    }
    parts.extend(std::iter::from_fn(|| drawing.font()));
    let mut file = File::new(Vec::new(), "Ağaç – Test", "D:20260101120000+03'00'").unwrap();
    for part in &parts {
        file.add(part.clone()).unwrap();
    }
    let bytes = file.finish().unwrap();
    if let Some(folder) = std::env::var_os("FANG_PDFS") {
        let path = std::path::Path::new(&folder).join(format!("{name}.pdf"));
        std::fs::write(path, &bytes).unwrap();
    }
    (parts, bytes)
}

fn unpack(bytes: &[u8]) -> String {
    let mut out = Vec::new();
    let mut packed = flate2::read::ZlibDecoder::new(bytes);
    std::io::Read::read_to_end(&mut packed, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

fn contents(parts: &[Part]) -> Vec<String> {
    let sheets = parts.iter().filter_map(|part| match part {
        Part::Sheet(sheet) => Some(unpack(&sheet.content)),
        _ => None,
    });
    sheets.collect()
}

#[test]
fn writes_text_that_can_be_read() {
    let text = "Iğdır'da ışıl ışıl şu çiçekler ÖĞÜŞİÇ. Office fi ffl.";
    let html = format!(
        "<h1>Başlık</h1><p>{text}</p><p><b>Kalın</b> <i>eğik</i> \
         <a href='https://a.test/ğ'>Bağlantı</a></p>\
         <p>Привет, мир! Ελληνικά שלום עולם مرحبا بالعالم 日本語 한국어 😀👍🏽 e\u{301}</p>\
         <p style='letter-spacing:3px;color:rgba(200,0,0,.5)'>Aralıklı metin</p>\
         <p style='break-before:page'>İkinci sayfa</p>"
    );
    let (parts, _) = print("text", &html, "");
    assert_eq!(contents(&parts).len(), 2);
    let fonts = parts.iter().filter_map(|part| match part {
        Part::Font(font) => Some(font),
        _ => None,
    });
    let fonts: Vec<_> = fonts.collect();
    let known: String = fonts.iter().flat_map(|font| &font.letters).map(|two| &*two.1).collect();
    for letter in text.chars().chain("שלוםمرحبا日本語한국어😀".chars()) {
        assert!(known.contains(letter), "{letter}");
    }
    // Only the letters that are used.
    for font in &fonts {
        if let Glyphs::File(data, _) = &font.glyphs {
            assert!(data.len() < 150_000, "{} {}", font.name, data.len());
        }
    }
    let links = parts.iter().filter_map(|part| match part {
        Part::Sheet(sheet) => Some(sheet.links.len()),
        _ => None,
    });
    assert_eq!(links.collect::<Vec<_>>(), [1, 0]);
    // The emoji is a picture.
    assert!(parts.iter().any(|part| matches!(part, Part::Picture(_))));
}

#[test]
fn draws_boxes_and_pictures() {
    let html = "<div class=a>Round</div><div class=b>Frame</div><div class=c>Dashed</div>\
        <div class=d>Shadow</div><div class=e>Turned</div><div class=f>Blurred</div>\
        <div class=g>Tiles</div><img src=photo.jpg width=80><img src=photo.jpg width=40>\
        <img src=alpha.png width=60>";
    let css = "div{display:inline-block;width:90px;height:50px;margin:6px;font-size:14px}\
        .a{background:#def;border:2px solid #06c;border-radius:12px}\
        .b{border:4px solid;border-color:red green blue orange}\
        .c{border:3px dashed purple;border-radius:8px}\
        .d{box-shadow:2px 4px 8px #0008;background:linear-gradient(90deg,gold,tomato)}\
        .e{transform:rotate(20deg);background:#efe;opacity:.5}\
        .f{filter:blur(1px)}\
        .g{background:url(alpha.png) 0 0/20px 20px}";
    let (parts, _) = print("boxes", html, css);
    let content = contents(&parts).concat();
    assert!(content.contains("f*") && content.contains(" gs"));
    let photos = parts.iter().filter(|part| {
        matches!(part, Part::Picture(own) if own.pixels == Pixels::ColorPhoto)
    });
    // One file, although it is there twice.
    assert_eq!(photos.count(), 1);
    // The blurred text is in a picture, and there once more without being seen.
    assert!(content.contains("3 Tr"));
}

#[test]
fn hostile_sizes_do_not_hurt() {
    let html = "<div class=a></div><div class=b>x</div><div class=c>y</div>\
        <div class=d></div>";
    let css = ".a{width:1e30px;height:1e9px;box-shadow:0 0 1e9px red}\
        .b{font-size:1e9px;letter-spacing:1e30px}\
        .c{transform:scale(1e20) rotate(1deg);filter:blur(1e9px)}\
        .d{height:1000px;background:url(alpha.png) 0 0/.01px .01px}";
    let (parts, _) = print("hostile", html, css);
    assert!(!contents(&parts).concat().contains("NaN"));
}
