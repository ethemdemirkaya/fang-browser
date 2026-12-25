//! Font families, languages, and fonts that a page brings along.

use crate::cascade::unescape;
use crate::parser::{find, split};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

/// Different `font-family` lists that are remembered. They are never forgotten, so pages
/// must not be able to add any number of them.
const MAX_LISTS: usize = 4096;
const MAX_LIST_LENGTH: usize = 512;
/// Fonts that one style sheet can define.
const MAX_FACES: usize = 1024;

/// What `font-family` asks for. Lists of names are stored once, to keep this small.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Sans,
    Serif,
    Mono,
    /// The font of the user interface of Windows.
    System,
    List(u16),
}

#[derive(Default)]
struct Lists {
    names: Vec<Arc<str>>,
    index: HashMap<Arc<str>, u16>,
}

static LISTS: LazyLock<RwLock<Lists>> = LazyLock::new(RwLock::default);

impl Family {
    /// Reads a value of `font-family`.
    pub fn parse(value: &str) -> Option<Self> {
        let mut list = String::new();
        for name in split(value, b',') {
            let quoted = name.trim().starts_with(['"', '\'']);
            let name = normal(name);
            if name.is_empty() || list.len() + name.len() >= MAX_LIST_LENGTH {
                continue;
            }
            if !list.is_empty() {
                list.push(',');
            }
            let generic = generic(&name).filter(|_| !quoted);
            list.push_str(generic.map_or(name.as_str(), Self::name));
        }
        match list.as_str() {
            "" => None,
            "sans-serif" => Some(Self::Sans),
            "serif" => Some(Self::Serif),
            "monospace" => Some(Self::Mono),
            "system-ui" => Some(Self::System),
            _ => Some(Self::store(list)),
        }
    }

    fn store(list: String) -> Self {
        let lists = LISTS.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = lists.index.get(list.as_str()) {
            return Self::List(*found);
        }
        drop(lists);
        let mut lists = LISTS.write().unwrap_or_else(PoisonError::into_inner);
        let next = lists.names.len();
        if next >= MAX_LISTS {
            return Self::Sans;
        }
        let list: Arc<str> = list.into();
        let id = *lists.index.entry(list.clone()).or_insert(next as u16);
        if usize::from(id) == next {
            lists.names.push(list);
        }
        Self::List(id)
    }

    fn name<'a>(self) -> &'a str {
        match self {
            Self::Serif => "serif",
            Self::Mono => "monospace",
            Self::System => "system-ui",
            Self::Sans | Self::List(_) => "sans-serif",
        }
    }

    /// The names in lower case, separated by commas. Generic ones look like in CSS.
    pub fn names(self) -> Arc<str> {
        if let Self::List(id) = self {
            let lists = LISTS.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(list) = lists.names.get(usize::from(id)) {
                return list.clone();
            }
        }
        self.name().into()
    }
}

fn generic(name: &str) -> Option<Family> {
    Some(match name {
        "sans-serif" | "ui-sans-serif" | "ui-rounded" => Family::Sans,
        "serif" | "ui-serif" => Family::Serif,
        "monospace" | "ui-monospace" => Family::Mono,
        "system-ui" => Family::System,
        _ => return None,
    })
}

/// A font name without quotes, in lower case, with single spaces.
fn normal(name: &str) -> String {
    let name = name.trim().trim_matches(['"', '\'']);
    let words: Vec<_> = name.split_whitespace().collect();
    // Commas separate the names in a list.
    words.join(" ").to_lowercase().replace(',', "")
}

/// Languages with letters of their own shape in common fonts, or with special capital letters.
/// Others look the same without a language, and then more elements can share a style.
const SPECIAL: &str = "ar as az ba be bg bn ca ckb crh cs el fa ga gl gn he hi ja kk km kn ko ks ku lt \
    lv mk ml mn mo mr mt ne nl or pa pl ps ro sa sd sk sr sv ta te th tr tt ug uk ur vi yi zh";

/// Language of a text, as far as it matters for fonts and capital letters. Up to three
/// letters with five bits each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Lang(u16);

impl Lang {
    pub const NONE: Self = Self(0);
    pub const JAPANESE: Self = Self::new(b"ja");
    pub const KOREAN: Self = Self::new(b"ko");
    pub const CHINESE: Self = Self::new(b"zh");
    /// Chinese with traditional characters. This code exists only here.
    pub const TRADITIONAL: Self = Self::new(b"zht");

    const fn new(letters: &[u8]) -> Self {
        let mut code = 0;
        let mut at = 0;
        while at < letters.len() {
            code = code << 5 | (letters[at] & 31) as u16;
            at += 1;
        }
        Self(code)
    }

    /// Reads a value of the `lang` attribute, such as `tr-TR`.
    pub fn parse(text: &str) -> Self {
        let text = text.trim().to_ascii_lowercase();
        let mut parts = text.split(['-', '_']);
        let first = parts.next().unwrap_or("");
        if !SPECIAL.split(' ').any(|known| known == first) {
            return Self::NONE;
        }
        let lang = Self::new(first.as_bytes());
        if lang == Self::CHINESE && parts.any(|part| matches!(part, "hant" | "tw" | "hk" | "mo")) {
            return Self::TRADITIONAL;
        }
        lang
    }

    /// The language tag, empty if there is none.
    pub fn tag(self) -> String {
        if self == Self::TRADITIONAL {
            return "zh-hant".into();
        }
        [10, 5, 0]
            .into_iter()
            .map(|shift| (self.0 >> shift & 31) as u8)
            .filter(|letter| *letter > 0)
            .map(|letter| char::from(letter + b'a' - 1))
            .collect()
    }

    /// Different for every language.
    pub fn number(self) -> u16 {
        self.0
    }

    /// Turkish and Azerbaijani have an i with a dot and an ı without one.
    pub fn has_dotless_i(self) -> bool {
        self == Self::new(b"tr") || self == Self::new(b"az")
    }
}

/// One `@font-face` rule.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFace {
    /// In lower case.
    pub family: Box<str>,
    /// Lightest and boldest weight that the font can show.
    pub weight: (u16, u16),
    pub italic: bool,
    /// In the order of preference.
    pub sources: Vec<FontSource>,
    /// Characters the font is meant for. Empty means all.
    pub ranges: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FontSource {
    /// An address, relative to the style sheet.
    Url(Box<str>),
    /// Full name of an installed font, in lower case.
    Local(Box<str>),
}

impl FontFace {
    /// Reads the inside of an `@font-face` rule. Returns `None` if it cannot be used.
    pub(crate) fn parse(block: &str) -> Option<Self> {
        let mut face = Self {
            family: "".into(),
            weight: (400, 400),
            italic: false,
            sources: Vec::new(),
            ranges: Vec::new(),
        };
        for text in split(block, b';') {
            let Some((name, value)) = text.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "font-family" => face.family = normal(value).into(),
                "font-weight" => face.weight = weights(value).unwrap_or(face.weight),
                "font-style" => {
                    let value = value.to_ascii_lowercase();
                    face.italic = value.starts_with("italic") || value.starts_with("oblique");
                }
                // The last `src` with something usable wins, older browsers read the others.
                "src" => {
                    let found: Vec<_> = split(value, b',').into_iter().filter_map(source).collect();
                    if !found.is_empty() {
                        face.sources = found;
                    }
                }
                "unicode-range" => face.ranges = value.split(',').filter_map(range).collect(),
                // The page looks fine without this font, so it is not worth a download.
                "font-display" if value.eq_ignore_ascii_case("optional") => return None,
                _ => {}
            }
        }
        (!face.family.is_empty() && !face.sources.is_empty()).then_some(face)
    }

    pub fn covers(&self, char: char) -> bool {
        let code = u32::from(char);
        self.ranges.is_empty()
            || self
                .ranges
                .iter()
                .any(|(from, to)| (*from..=*to).contains(&code))
    }
}

/// Adds the font of a rule, unless there are too many.
pub(crate) fn add_face(faces: &mut Vec<FontFace>, block: &str) {
    if faces.len() < MAX_FACES {
        faces.extend(FontFace::parse(block));
    }
}

fn weights(value: &str) -> Option<(u16, u16)> {
    let mut words = value.split_ascii_whitespace().map(|word| match word {
        "normal" => Some(400),
        "bold" => Some(700),
        _ => weight_number(word),
    });
    let first = words.next()??;
    let last = words.next().flatten().unwrap_or(first);
    Some((first.min(last), first.max(last)))
}

pub(crate) fn weight_number(text: &str) -> Option<u16> {
    let number: f32 = text.parse().ok()?;
    (1.0..=1000.0).contains(&number).then_some(number as u16)
}

/// `url(x.woff2) format("woff2")` or `local("Name")`.
fn source(text: &str) -> Option<FontSource> {
    let (kind, rest) = text.trim().split_once('(')?;
    let end = find(rest, b")");
    let inside = rest[..end].trim();
    let after = rest
        .get(end + 1..)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match kind.trim().to_ascii_lowercase().as_str() {
        "local" => Some(FontSource::Local(normal(inside).into())),
        "url" => {
            let format = after.strip_prefix("format(").map(|format| {
                let end = format.find(')').unwrap_or(format.len());
                format[..end].trim().trim_matches(['"', '\''])
            });
            let known = format.is_none_or(|format| {
                let format = format.trim_end_matches("-variations");
                matches!(format, "woff2" | "woff" | "truetype" | "opentype")
            });
            let mut url = String::new();
            unescape(inside.trim_matches(['"', '\'']), &mut url);
            let url = url.trim();
            // Old Internet Explorer needs a source that nobody else understands.
            let usable = known && !url.is_empty() && !url.contains(".eot");
            usable.then(|| FontSource::Url(url.into()))
        }
        _ => None,
    }
}

/// `U+26`, `U+0-7F` or `U+4??`.
fn range(text: &str) -> Option<(u32, u32)> {
    let text = text.trim();
    let text = text
        .strip_prefix("U+")
        .or_else(|| text.strip_prefix("u+"))?;
    let hex = |text: &str| u32::from_str_radix(text, 16).ok();
    let (from, to) = match text.split_once('-') {
        Some((from, to)) => (hex(from)?, hex(to)?),
        None => (hex(&text.replace('?', "0"))?, hex(&text.replace('?', "f"))?),
    };
    (from <= to).then_some((from, to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_each_family_list_once() {
        let first = Family::parse("'Open  Sans', \"Arial\", sans-serif").unwrap();
        assert_eq!(&*first.names(), "open sans,arial,sans-serif");
        assert_eq!(Family::parse("open sans,ARIAL,sans-serif"), Some(first));
        assert_eq!(Family::parse("sans-serif"), Some(Family::Sans));
        assert_eq!(Family::parse("system-ui"), Some(Family::System));
        // In quotes it is the name of a font.
        assert_eq!(Family::parse(" , ''"), None);
        let long = "x,".repeat(100_000);
        assert!(Family::parse(&long).unwrap().names().len() <= MAX_LIST_LENGTH);
    }

    #[test]
    fn reads_languages() {
        assert!(Lang::parse("tr-TR").has_dotless_i());
        assert!(!Lang::parse("en").has_dotless_i());
        assert_eq!(Lang::parse("zh-Hant-HK"), Lang::TRADITIONAL);
        assert_eq!(Lang::parse("zh-CN"), Lang::CHINESE);
        assert_eq!(Lang::parse("ckb").tag(), "ckb");
        assert_eq!(Lang::parse("ja").tag(), "ja");
        assert_eq!(Lang::parse("fr"), Lang::NONE);
        for bad in ["", "x", "türk", "i-klingon", "abcd"] {
            assert_eq!(Lang::parse(bad), Lang::NONE, "{bad}");
        }
    }

    #[test]
    fn reads_font_faces() {
        let face = FontFace::parse(
            "font-family: \"My Font\"; font-weight: 100 900; font-style: italic; \
             src: url(old.eot); src: local('My Font Bold'), \
             url(\"a b.woff2\") format('woff2'), url(c.svg) format('svg'), \
             url(data:font/woff2;base64,AA==) format(woff2-variations), url(d.ttf); \
             unicode-range: U+0-7f, u+4??, U+1F600, nope",
        )
        .unwrap();
        assert_eq!(&*face.family, "my font");
        assert_eq!((face.weight, face.italic), ((100, 900), true));
        let url = |url: &str| FontSource::Url(url.into());
        assert_eq!(
            face.sources,
            [
                FontSource::Local("my font bold".into()),
                url("a b.woff2"),
                url("data:font/woff2;base64,AA=="),
                url("d.ttf")
            ]
        );
        let ranges = [(0, 0x7f), (0x400, 0x4ff), (0x1f600, 0x1f600)];
        assert_eq!(face.ranges, ranges);
        assert!(face.covers('a') && face.covers('я') && !face.covers('ğ'));
        for bad in [
            "",
            "font-family:x",
            "src:url(x)",
            "font-family:x;src:url(",
            "font-family:x;src:url()",
            "font-family:x;src:url(x);font-display:optional",
        ] {
            assert_eq!(FontFace::parse(bad), None, "{bad}");
        }
    }
}
