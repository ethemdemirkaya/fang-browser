//! Puts the parts of a file together. All of them come from a process that may be hostile.
//! They only become compressed streams, numbers, and texts that are written as numbers. What
//! is inside a stream can only name the fonts and pictures of its sheet.

use fang_sandbox::paper::{Font, Glyphs, MAX_SHEETS, Part, Picture, Pixels, Sheet};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, Write};

/// A page must not be able to fill the disk.
const MAX_SIZE: u64 = 1 << 30;
/// Objects that have the same number in all files.
const ROOT: u32 = 1;
const PAGES: u32 = 2;
const INFO: u32 = 3;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    TooLarge,
    /// The parts do not fit together.
    Broken,
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

type Result<T> = std::result::Result<T, Error>;

/// A file that is written while its parts arrive, so that they are never in memory together.
pub struct File<W> {
    out: W,
    size: u64,
    /// Where each object begins, or 0 as long as it is not there. The first has the number 1.
    places: Vec<u64>,
    sheets: Vec<u32>,
    pictures: HashMap<u32, u32>,
    /// Those that a sheet uses, by the number that the page process gave them.
    fonts: HashMap<u32, u32>,
}

/// A text in its own bytes, so that nothing in it means anything.
fn hex(text: &str, out: &mut String) {
    for unit in text.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
}

/// Links that a PDF file may have, in a form that can stand between brackets.
fn address(link: &str) -> Option<String> {
    let known = ["http://", "https://", "mailto:"];
    let is_known = |start: &&str| {
        let own = link.get(..start.len());
        own.is_some_and(|own| own.eq_ignore_ascii_case(start))
    };
    if !known.iter().any(|start| is_known(&start)) {
        return None;
    }
    let mut out = String::new();
    for byte in link.bytes() {
        match byte {
            b'(' | b')' | b'\\' | b' ' | ..0x20 | 0x7f.. => {
                let _ = write!(out, "%{byte:02X}");
            }
            _ => out.push(byte.into()),
        }
    }
    Some(out)
}

/// From CSS pixels to points.
fn points(pixels: f32) -> f32 {
    (pixels * 0.75).clamp(0.0, 14_400.0)
}

impl<W: Write> File<W> {
    /// `date` looks like `D:20260131235959+03'00'`.
    pub fn new(out: W, title: &str, date: &str) -> Result<Self> {
        let mut file = Self {
            out,
            size: 0,
            places: vec![0; INFO as usize],
            sheets: Vec::new(),
            pictures: HashMap::new(),
            fonts: HashMap::new(),
        };
        // The second line tells other programs that this is no text.
        file.write(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")?;
        let mut name = String::new();
        hex(title, &mut name);
        file.object(
            INFO,
            &format!("<</Title<FEFF{name}>/Producer(Fang)/CreationDate({date})>>"),
        )?;
        Ok(file)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.size += bytes.len() as u64;
        if self.size > MAX_SIZE {
            return Err(Error::TooLarge);
        }
        Ok(self.out.write_all(bytes)?)
    }

    /// Keeps a number for an object that is written later.
    fn next(&mut self) -> u32 {
        self.places.push(0);
        self.places.len() as u32
    }

    fn begin(&mut self, number: u32) -> Result<()> {
        self.places[number as usize - 1] = self.size;
        self.write(format!("{number} 0 obj\n").as_bytes())
    }

    fn object(&mut self, number: u32, content: &str) -> Result<()> {
        self.begin(number)?;
        self.write(content.as_bytes())?;
        self.write(b"\nendobj\n")
    }

    /// `about` are the entries besides the length.
    fn stream(&mut self, number: u32, about: &str, bytes: &[u8]) -> Result<()> {
        self.begin(number)?;
        self.write(format!("<<{about}/Length {}>>\nstream\n", bytes.len()).as_bytes())?;
        self.write(bytes)?;
        self.write(b"\nendstream\nendobj\n")
    }

    /// Adds a part. After the last one, call [`File::finish`].
    pub fn add(&mut self, part: Part) -> Result<()> {
        match part {
            Part::Picture(picture) => self.picture(&picture),
            Part::Sheet(sheet) => self.sheet(&sheet),
            Part::Font(font) => self.font(&font),
            Part::End => Err(Error::Broken),
        }
    }

    pub fn sheets(&self) -> usize {
        self.sheets.len()
    }

    fn picture(&mut self, picture: &Picture) -> Result<()> {
        let number = self.next();
        if self.pictures.insert(picture.id, number).is_some() {
            return Err(Error::Broken);
        }
        let mut about = format!(
            "/Type/XObject/Subtype/Image/Width {}/Height {}/BitsPerComponent 8",
            picture.width, picture.height
        );
        let base = about.clone();
        about.push_str(match picture.pixels {
            Pixels::Gray => "/ColorSpace/DeviceGray/Filter/FlateDecode",
            Pixels::Color => "/ColorSpace/DeviceRGB/Filter/FlateDecode",
            Pixels::GrayPhoto => "/ColorSpace/DeviceGray/Filter/DCTDecode",
            Pixels::ColorPhoto => "/ColorSpace/DeviceRGB/Filter/DCTDecode",
        });
        if let Some(alpha) = &picture.alpha {
            let mask = self.next();
            let base = format!("{base}/ColorSpace/DeviceGray/Filter/FlateDecode");
            self.stream(mask, &base, alpha)?;
            let _ = write!(about, "/SMask {mask} 0 R");
        }
        self.stream(number, &about, &picture.data)
    }

    fn sheet(&mut self, sheet: &Sheet) -> Result<()> {
        if self.sheets.len() >= MAX_SHEETS as usize {
            return Err(Error::TooLarge);
        }
        let content = self.next();
        self.stream(content, "/Filter/FlateDecode", &sheet.content)?;
        let (width, height) = (points(sheet.width), points(sheet.height));
        let mut page = format!(
            "<</Type/Page/Parent {PAGES} 0 R/MediaBox[0 0 {width:.2} {height:.2}]\
             /Contents {content} 0 R/Group<</S/Transparency/CS/DeviceRGB>>/Resources<</Font<<"
        );
        for id in &sheet.fonts {
            let number = match self.fonts.get(id) {
                Some(number) => *number,
                None => {
                    let number = self.next();
                    self.fonts.insert(*id, number);
                    number
                }
            };
            let _ = write!(page, "/F{id} {number} 0 R");
        }
        page.push_str(">>/XObject<<");
        for id in &sheet.pictures {
            let number = self.pictures.get(id).ok_or(Error::Broken)?;
            let _ = write!(page, "/I{id} {number} 0 R");
        }
        page.push_str(">>/ExtGState<<");
        for alpha in &sheet.alphas {
            let part = f32::from(*alpha) / 255.0;
            let _ = write!(page, "/G{alpha}<</ca {part:.3}/CA {part:.3}>>");
        }
        page.push_str(">>>>/Annots[");
        for (area, link) in &sheet.links {
            if let Some(link) = address(link) {
                let [left, top, right, bottom] = area.map(points);
                let (top, bottom) = (height - top, height - bottom);
                let _ = write!(
                    page,
                    "<</Type/Annot/Subtype/Link/Border[0 0 0]\
                     /Rect[{left:.2} {bottom:.2} {right:.2} {top:.2}]\
                     /A<</S/URI/URI({link})>>>>"
                );
            }
        }
        page.push_str("]>>");
        let number = self.next();
        self.sheets.push(number);
        self.object(number, &page)
    }

    fn font(&mut self, font: &Font) -> Result<()> {
        let number = *self.fonts.get(&font.id).ok_or(Error::Broken)?;
        if self.places[number as usize - 1] != 0 {
            return Err(Error::Broken);
        }
        let texts = self.next();
        let is_file = matches!(font.glyphs, Glyphs::File(..));
        self.stream(texts, "", names(font, is_file).as_bytes())?;
        // Small copies of a font get a name of their own.
        let tag: String = (0..6)
            .scan(font.id, |rest, _| {
                let letter = b'A' + (*rest % 26) as u8;
                *rest /= 26;
                Some(char::from(letter))
            })
            .collect();
        let name = format!("{tag}+{}", font.name);
        let mut widths = String::new();
        for (width, _) in &font.letters {
            let _ = write!(widths, "{width} ");
        }
        match &font.glyphs {
            Glyphs::File(data, size) => {
                let (file, about, inner) = (self.next(), self.next(), self.next());
                self.stream(file, &format!("/Filter/FlateDecode/Length1 {size}"), data)?;
                let (ascent, descent) = (font.ascent, font.descent);
                self.object(
                    about,
                    &format!(
                        "<</Type/FontDescriptor/FontName/{name}/Flags 4\
                         /FontBBox[-1000 -{descent} 3000 {ascent}]/ItalicAngle 0\
                         /Ascent {ascent}/Descent -{descent}/CapHeight {ascent}/StemV 80\
                         /FontFile2 {file} 0 R>>"
                    ),
                )?;
                self.object(
                    inner,
                    &format!(
                        "<</Type/Font/Subtype/CIDFontType2/BaseFont/{name}\
                         /CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>\
                         /FontDescriptor {about} 0 R/DW 0/W[1[{widths}]]\
                         /CIDToGIDMap/Identity>>"
                    ),
                )?;
                self.object(
                    number,
                    &format!(
                        "<</Type/Font/Subtype/Type0/BaseFont/{name}/Encoding/Identity-H\
                         /DescendantFonts[{inner} 0 R]/ToUnicode {texts} 0 R>>"
                    ),
                )
            }
            Glyphs::Drawn(glyphs) => {
                let (mut shapes, mut order) = (String::new(), String::new());
                for (at, glyph) in glyphs.iter().enumerate() {
                    let shape = self.next();
                    self.stream(shape, "/Filter/FlateDecode", glyph)?;
                    let _ = write!(shapes, "/g{at} {shape} 0 R");
                    let _ = write!(order, "/g{at}");
                }
                let last = glyphs.len().saturating_sub(1);
                self.object(
                    number,
                    &format!(
                        "<</Type/Font/Subtype/Type3/Name/{name}/FontBBox[0 0 0 0]\
                         /FontMatrix[.001 0 0 .001 0 0]/CharProcs<<{shapes}>>\
                         /Encoding<</Type/Encoding/Differences[0{order}]>>\
                         /FirstChar 0/LastChar {last}/Widths[{widths}]\
                         /Resources<<>>/ToUnicode {texts} 0 R>>"
                    ),
                )
            }
        }
    }

    /// Writes the end of the file. Fails if something is missing.
    pub fn finish(mut self) -> Result<W> {
        let here = |number: &u32| self.places[*number as usize - 1] != 0;
        if self.sheets.is_empty() || !self.fonts.values().all(here) {
            return Err(Error::Broken);
        }
        self.object(
            ROOT,
            &format!(
                "<</Type/Catalog/Pages {PAGES} 0 R\
                 /ViewerPreferences<</DisplayDocTitle true>>>>"
            ),
        )?;
        let mut pages = format!("<</Type/Pages/Count {}/Kids[", self.sheets.len());
        for sheet in &self.sheets {
            let _ = write!(pages, "{sheet} 0 R ");
        }
        pages.push_str("]>>");
        self.object(PAGES, &pages)?;
        let (table, count) = (self.size, self.places.len() + 1);
        let mut end = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for place in &self.places {
            let _ = writeln!(end, "{place:010} 00000 n ");
        }
        let _ = write!(
            end,
            "trailer\n<</Size {count}/Root {ROOT} 0 R/Info {INFO} 0 R>>\n\
             startxref\n{table}\n%%EOF\n"
        );
        self.write(end.as_bytes())?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// The text of each letter, for programs that copy or search.
fn names(font: &Font, is_file: bool) -> String {
    let mut out = String::from(
        "/CIDInit/ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo<</Registry(Adobe)/Ordering(UCS)/Supplement 0>>def\n\
         /CMapName/Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n",
    );
    out.push_str(if is_file { "<0000><FFFF>" } else { "<00><FF>" });
    out.push_str("\nendcodespacerange\n");
    let letters = font.letters.iter().enumerate();
    let letters = letters.filter(|(_, (_, text))| !text.is_empty());
    let letters: Vec<(usize, &str)> = letters.map(|(at, (_, text))| (at, &**text)).collect();
    // No more are allowed at once.
    for some in letters.chunks(100) {
        let _ = writeln!(out, "{} beginbfchar", some.len());
        for (at, text) in some {
            let _ = match is_file {
                true => write!(out, "<{:04X}><", at + 1),
                false => write!(out, "<{at:02X}><"),
            };
            hex(text, &mut out);
            out.push_str(">\n");
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict/CMap defineresource pop\nend\nend\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> Sheet {
        Sheet {
            width: 100.0,
            height: 200.0,
            content: Vec::new(),
            fonts: Vec::new(),
            pictures: Vec::new(),
            alphas: Vec::new(),
            links: Vec::new(),
        }
    }

    fn file() -> File<Vec<u8>> {
        File::new(Vec::new(), "a) /Evil (b", "D:20260101000000Z").unwrap()
    }

    fn text(file: File<Vec<u8>>) -> String {
        String::from_utf8_lossy(&file.finish().unwrap()).into_owned()
    }

    #[test]
    fn only_harmless_links_get_in() {
        let mut file = file();
        let links = [
            "javascript:alert(1)",
            "file:///c:/windows",
            "https://a.test/(x)>>/A<</S/JavaScript/JS(app.alert(1))>> ı",
            "MAILTO:a@b.test",
            "é",
        ];
        file.add(Part::Sheet(Sheet {
            links: links.map(|link| ([0.0; 4], link.into())).into(),
            ..sheet()
        }))
        .unwrap();
        let text = text(file);
        assert!(!text.contains("Evil") && !text.contains("file:"));
        assert_eq!(text.matches("/Subtype/Link").count(), 2);
        // It stays a part of the address, because its brackets are gone.
        assert!(text.contains("/URI(https://a.test/%28x%29>>/A<</S/JavaScript/JS%28app"));
        assert!(text.contains("%20%C4%B1)"));
    }

    #[test]
    fn parts_have_to_fit_together() {
        assert!(matches!(file().finish(), Err(Error::Broken)));
        assert!(matches!(file().add(Part::End), Err(Error::Broken)));
        let mut missing = file();
        let pictures = vec![7];
        let part = Sheet {
            pictures,
            ..sheet()
        };
        assert!(missing.add(Part::Sheet(part)).is_err());
        let font = |id| {
            Part::Font(Font {
                id,
                name: "A".into(),
                glyphs: Glyphs::Drawn(Vec::new()),
                letters: Vec::new(),
                ascent: 0,
                descent: 0,
            })
        };
        let mut lost = file();
        assert!(lost.add(font(1)).is_err());
        let fonts = vec![1];
        lost.add(Part::Sheet(Sheet { fonts, ..sheet() })).unwrap();
        assert_eq!(lost.sheets(), 1);
        assert!(lost.finish().is_err());

        let mut good = file();
        let fonts = vec![1];
        good.add(Part::Sheet(Sheet { fonts, ..sheet() })).unwrap();
        good.add(font(1)).unwrap();
        assert!(good.add(font(1)).is_err());
        assert!(text(good).ends_with("%%EOF\n"));
    }

    #[test]
    fn tells_when_there_is_no_room() {
        struct Full(usize);
        impl Write for Full {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0 = self.0.checked_sub(bytes.len()).ok_or(io::ErrorKind::StorageFull)?;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut file = File::new(Full(200), "", "").unwrap();
        assert!(matches!(file.add(Part::Sheet(sheet())), Err(Error::Io(_))));
    }
}
