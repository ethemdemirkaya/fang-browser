//! Installed fonts that are in use. Files are memory mapped, so only the used parts take up
//! RAM, and that memory can be dropped by the system at any time.

use crate::face::{Face, Source};
use crate::library::open_here;
use read_fonts::model::Blob;
use std::rc::Rc;
use std::sync::Arc;

/// Fonts that stay open after layout. Each one takes up to 100 KB.
const MAX_FACES: usize = 12;

/// Generic families, fonts that Windows replaces, and local names of Asian fonts.
fn real_name(family: &str) -> &str {
    match family {
        "sans-serif" | "helvetica" => "arial",
        "serif" | "times" => "times new roman",
        "monospace" => "consolas",
        "system-ui" => "segoe ui",
        "cursive" => "comic sans ms",
        "fantasy" => "impact",
        "emoji" => "segoe ui emoji",
        "math" => "cambria math",
        "courier" => "courier new",
        "メイリオ" => "meiryo",
        "游ゴシック" => "yu gothic",
        "ｍｓ ｐゴシック" => "ms pgothic",
        "微软雅黑" => "microsoft yahei",
        "微軟正黑體" => "microsoft jhenghei",
        "宋体" => "simsun",
        "맑은 고딕" => "malgun gothic",
        _ => family,
    }
}

/// Describes an installed font. All names are in lower case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub name: Box<str>,
    /// Weight and italic if the name is that of a family. Without them it is the full name
    /// of one font.
    pub style: Option<(u16, bool)>,
}

/// The bytes of a font file.
pub type Data = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// The answer to a [`Query`].
pub struct FontFile {
    pub data: Data,
    /// Place in a file with several fonts.
    pub index: u32,
    /// Two answers with the same number are the same font.
    pub number: u32,
}

/// Finds installed fonts. Every query is made only once.
pub type Finder = Box<dyn FnMut(&Query) -> Option<FontFile>>;

/// A font that was needed at least once.
struct Known {
    number: u32,
    data: Data,
    index: u32,
    id: u32,
    source: Option<Source>,
}

pub(crate) struct Installed {
    finder: Finder,
    /// The place in `files` for each query, if there is such a font.
    asked: Vec<(Query, Option<usize>)>,
    files: Vec<Known>,
    faces: Vec<Rc<Face>>,
}

impl Installed {
    pub fn new(finder: Option<Finder>) -> Self {
        Self {
            finder: finder.unwrap_or_else(|| Box::new(open_here)),
            asked: Vec::new(),
            files: Vec::new(),
            faces: Vec::new(),
        }
    }

    /// The best font of a family. The name is in lower case.
    pub fn find(&mut self, family: &str, weight: u16, italic: bool) -> Option<Rc<Face>> {
        let source = self.source(real_name(family), Some((weight, italic)))?;
        Some(self.face(&source, weight, italic))
    }

    /// The font with this full name, for `src: local(...)`. The name is in lower case.
    pub fn full_name(&mut self, name: &str) -> Option<Source> {
        self.source(name, None)
    }

    fn source(&mut self, name: &str, style: Option<(u16, bool)>) -> Option<Source> {
        let is_it = |(query, _): &&(Query, _)| &*query.name == name && query.style == style;
        let at = match self.asked.iter().find(is_it) {
            Some((_, at)) => *at,
            None => {
                let query = Query {
                    name: name.into(),
                    style,
                };
                let at = (self.finder)(&query).and_then(|file| self.keep(file));
                self.asked.push((query, at));
                at
            }
        };
        let file = &mut self.files[at?];
        if file.source.is_none() {
            let mut source = Source::new(Blob::Shared(file.data.clone()), file.index)?;
            source.id = file.id;
            file.source = Some(source);
        }
        file.source.clone()
    }

    fn keep(&mut self, file: FontFile) -> Option<usize> {
        let known = self
            .files
            .iter()
            .position(|known| known.number == file.number);
        if known.is_some() {
            return known;
        }
        let source = Source::new(Blob::Shared(file.data.clone()), file.index)?;
        self.files.push(Known {
            number: file.number,
            data: file.data,
            index: file.index,
            id: source.id,
            source: Some(source),
        });
        Some(self.files.len() - 1)
    }

    /// The font in the wanted style, drawn bolder or slanted if it has no such style itself.
    pub fn face(&mut self, source: &Source, weight: u16, italic: bool) -> Rc<Face> {
        let style = source.style(weight, italic);
        if let Some(face) = self.faces.iter().find(|face| face.is(source, style)) {
            return face.clone();
        }
        let face = Rc::new(Face::new(source, style));
        self.faces.push(face.clone());
        face
    }

    /// Forgets fonts that nobody uses any more.
    pub fn clean(&mut self) {
        self.faces.retain(|face| Rc::strong_count(face) > 1);
    }

    pub fn has_many_faces(&self) -> bool {
        self.faces.len() > MAX_FACES
    }

    /// Forgets everything but the mapped files.
    pub fn close(&mut self) {
        self.faces = Vec::new();
        self.files.iter_mut().for_each(|file| file.source = None);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn asks_once_and_keeps_numbers() {
        let count = Rc::new(Cell::new(0));
        let counter = count.clone();
        let mut fonts = Installed::new(Some(Box::new(move |query| {
            counter.set(counter.get() + 1);
            open_here(query)
        })));
        let regular = fonts.find("arial", 400, false).unwrap();
        let other = fonts.find("sans-serif", 500, false).unwrap();
        assert!(Rc::ptr_eq(&regular, &other));
        assert!(fonts.find("no such font", 400, false).is_none());
        assert_eq!(count.get(), 3);
        fonts.close();
        let again = fonts.find("arial", 400, false).unwrap();
        assert!(!Rc::ptr_eq(&regular, &again) && regular.id == again.id);
        assert!(fonts.find("no such font", 400, false).is_none());
        assert_eq!(count.get(), 3);
        drop(again);
        fonts.clean();
        assert!(fonts.faces.is_empty());
    }

    #[test]
    fn survives_a_broken_file() {
        let mut fonts = Installed::new(Some(Box::new(|_| {
            Some(FontFile {
                data: Arc::new(b"no font".to_vec()),
                index: 9,
                number: 0,
            })
        })));
        assert!(fonts.find("arial", 400, false).is_none());
        assert!(fonts.full_name("arial").is_none());
    }
}
