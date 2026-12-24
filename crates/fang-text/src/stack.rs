//! Picks a font for every character.

use crate::Font;
use crate::face::{Face, unique};
use crate::installed::Installed;
use crate::web::WebFonts;
use fang_css::{Family, Lang};
use harfrust::Script;
use std::rc::Rc;
use std::sync::{Arc, Weak};

enum Entry {
    Face(Rc<Face>),
    /// A font of the page, by the number of its rule. The font is there once it is loaded.
    Web(usize, Option<Rc<Face>>),
}

/// The fonts that a style asks for, in the order of preference.
pub(crate) struct Stack {
    /// Changes when the same text may look different than before.
    pub id: u32,
    family: Family,
    weight: u16,
    italic: bool,
    web: Option<Weak<WebFonts>>,
    stamp: u32,
    names: Arc<str>,
    /// Position of the first name that nobody asked for yet.
    next: usize,
    entries: Vec<Entry>,
    /// Fonts for characters that the others do not have.
    fallback: Vec<(&'static str, Option<Rc<Face>>)>,
    /// Ascent, descent and line gap in em.
    line: Option<(f32, f32, f32)>,
}

impl Stack {
    pub fn new(font: Font, web: Option<&Arc<WebFonts>>) -> Self {
        Self {
            id: unique(),
            family: font.family,
            weight: font.weight,
            italic: font.italic,
            web: web.map(Arc::downgrade),
            stamp: web.map_or(0, |web| web.stamp()),
            names: font.family.names(),
            next: 0,
            entries: Vec::new(),
            fallback: Vec::new(),
            line: None,
        }
    }

    pub fn is(&self, font: Font, web: Option<&Arc<WebFonts>>) -> bool {
        let same_web = match (&self.web, web) {
            (None, None) => true,
            (Some(mine), Some(web)) => std::ptr::eq(mine.as_ptr(), Arc::as_ptr(web)),
            _ => false,
        };
        self.family == font.family
            && self.weight == font.weight
            && self.italic == font.italic
            && same_web
    }

    /// Whether the page that this belongs to is closed.
    pub fn is_dead(&self) -> bool {
        self.web.as_ref().is_some_and(|web| web.strong_count() == 0)
    }

    /// Notices fonts that arrived in the meantime.
    pub fn refresh(&mut self, web: Option<&Arc<WebFonts>>) {
        if let Some(web) = web
            && web.stamp() != self.stamp
        {
            self.stamp = web.stamp();
            self.id = unique();
            self.line = None;
        }
    }

    /// Lets go of the fonts. They are found again when they are needed.
    pub fn release(&mut self) {
        self.next = 0;
        self.entries = Vec::new();
        self.fallback = Vec::new();
    }

    /// Looks up the next name. Returns whether there was one.
    fn extend(&mut self, web: Option<&WebFonts>, installed: &mut Installed) -> bool {
        let names = self.names.clone();
        let Some(rest) = names.get(self.next..).filter(|rest| !rest.is_empty()) else {
            return false;
        };
        let name = rest.split(',').next().unwrap_or(rest);
        self.next += name.len() + 1;
        let rules = web.map(|web| web.family(name, self.weight, self.italic));
        let rules = rules.unwrap_or_default();
        if rules.is_empty() {
            let face = installed.find(name, self.weight, self.italic);
            self.entries.extend(face.map(Entry::Face));
        } else {
            let entry = |rule| Entry::Web(rule, None);
            self.entries.extend(rules.into_iter().map(entry));
        }
        true
    }

    /// The first font in the list for which `has` is true.
    fn listed(
        &mut self,
        base: char,
        web: Option<&WebFonts>,
        installed: &mut Installed,
        has: &impl Fn(&Face) -> bool,
    ) -> Option<Rc<Face>> {
        let mut at = 0;
        loop {
            while at == self.entries.len() {
                if !self.extend(web, installed) {
                    return None;
                }
            }
            let face = match (&mut self.entries[at], web) {
                (Entry::Face(face), _) => Some(&*face),
                (Entry::Web(rule, face), Some(web)) if web.rules()[*rule].covers(base) => {
                    if face.is_none()
                        && let Some(source) = web.font(*rule, installed)
                    {
                        *face = Some(installed.face(&source, self.weight, self.italic));
                    }
                    face.as_ref()
                }
                _ => None,
            };
            if let Some(face) = face
                && has(face)
            {
                return Some(face.clone());
            }
            at += 1;
        }
    }

    fn fallback(&mut self, name: &'static str, installed: &mut Installed) -> Option<Rc<Face>> {
        if let Some((_, face)) = self.fallback.iter().find(|(known, _)| *known == name) {
            return face.clone();
        }
        let face = installed.find(name, self.weight, self.italic);
        self.fallback.push((name, face.clone()));
        face
    }

    /// The best font for a letter with its marks.
    pub fn choose(
        &mut self,
        cluster: &str,
        emoji: bool,
        script: Script,
        lang: Lang,
        web: Option<&WebFonts>,
        installed: &mut Installed,
    ) -> Option<Rc<Face>> {
        let base = cluster.chars().next()?;
        let all = |face: &Face| {
            let mut chars = cluster.chars();
            chars.all(|char| face.glyph(char).is_some() || is_joiner(char))
        };
        let some = |face: &Face| face.glyph(base).is_some();
        if emoji
            && let Some(face) = self.fallback("segoe ui emoji", installed)
            && some(&face)
        {
            return Some(face);
        }
        if let Some(face) = self.listed(base, web, installed, &all) {
            return Some(face);
        }
        let single = cluster.len() == base.len_utf8();
        if !single && let Some(face) = self.listed(base, web, installed, &some) {
            return Some(face);
        }
        fallback_names(base, script, lang)
            .iter()
            .chain(LAST)
            .find_map(|name| self.fallback(name, installed).filter(|face| some(face)))
            // Nobody has it. The first font shows an empty box.
            .or_else(|| self.first())
            .or_else(|| self.fallback("system-ui", installed))
    }

    fn first(&self) -> Option<Rc<Face>> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Face(face) | Entry::Web(_, Some(face)) => Some(face.clone()),
            Entry::Web(_, None) => None,
        })
    }

    /// Ascent, descent and line gap in em, from the first font that is there.
    pub fn line(&mut self, web: Option<&WebFonts>, installed: &mut Installed) -> (f32, f32, f32) {
        if let Some(line) = self.line {
            return line;
        }
        while self.first().is_none() && self.extend(web, installed) {}
        let line = self.first().and_then(|face| face.line());
        *self.line.insert(line.unwrap_or((0.8, 0.2, 0.0)))
    }
}

/// Characters that only tell others how to look, so a font can do without them.
fn is_joiner(char: char) -> bool {
    matches!(char, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{e0100}'..='\u{e01ef}')
}

/// These have many characters of all kinds.
const LAST: &[&str] = &[
    "segoe ui",
    "segoe ui symbol",
    "segoe ui emoji",
    "cambria math",
    "microsoft yahei",
    "malgun gothic",
    "yu gothic",
    "segoe ui historic",
    // Punctuation that several scripts of India share.
    "nirmala ui",
    "ebrima",
    "simsun-extb",
    "simsun-extg",
];

/// Installed fonts for the characters of a script.
fn fallback_names(char: char, script: Script, lang: Lang) -> &'static [&'static str] {
    const JAPANESE: &[&str] = &["yu gothic", "meiryo", "ms gothic"];
    const KOREAN: &[&str] = &["malgun gothic"];
    const CHINESE: &[&str] = &["microsoft yahei", "simsun"];
    const TRADITIONAL: &[&str] = &["microsoft jhenghei", "microsoft yahei"];
    match &script.tag().to_be_bytes() {
        b"Hang" => KOREAN,
        b"Hira" | b"Kana" => JAPANESE,
        b"Bopo" => TRADITIONAL,
        // Also the punctuation between Chinese characters.
        b"Hani" | b"Zyyy" if char >= '\u{2e80}' => match lang {
            Lang::JAPANESE => JAPANESE,
            Lang::KOREAN => KOREAN,
            Lang::TRADITIONAL => TRADITIONAL,
            _ => CHINESE,
        },
        b"Thai" | b"Laoo" | b"Khmr" | b"Bugi" => &["leelawadee ui"],
        b"Deva" | b"Beng" | b"Guru" | b"Gujr" | b"Orya" | b"Taml" | b"Telu" | b"Knda" | b"Mlym"
        | b"Sinh" | b"Olck" | b"Sora" => &["nirmala ui"],
        b"Ethi" | b"Tfng" | b"Nkoo" | b"Vaii" | b"Osma" | b"Adlm" => &["ebrima"],
        b"Cher" | b"Cans" | b"Osge" => &["gadugi"],
        b"Tibt" => &["microsoft himalaya"],
        b"Mymr" => &["myanmar text"],
        b"Mong" => &["mongolian baiti"],
        b"Yiii" => &["microsoft yi baiti"],
        b"Tale" => &["microsoft tai le"],
        b"Talu" => &["microsoft new tai lue"],
        b"Phag" => &["microsoft phagspa"],
        b"Java" => &["javanese text"],
        b"Thaa" => &["mv boli"],
        _ => &[],
    }
}
