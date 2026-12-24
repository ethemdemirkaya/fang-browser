//! Fonts installed with Windows. Files are memory mapped, so only the used parts take up
//! RAM, and that memory can be dropped by the system at any time.

use crate::face::{Face, Source};
use read_fonts::types::NameId;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// Families whose files are remembered.
const MAX_FAMILIES: usize = 64;
/// Fonts that stay open after layout. Each one takes up to 100 KB.
const MAX_FACES: usize = 12;

/// The most used fonts, so that most pages need no look at the list of all fonts:
/// family, weight, italic, file.
const KNOWN: [(&str, u16, bool, &str); 25] = [
    ("segoe ui", 300, false, "segoeuil.ttf"),
    ("segoe ui", 300, true, "seguili.ttf"),
    ("segoe ui", 350, false, "segoeuisl.ttf"),
    ("segoe ui", 350, true, "seguisli.ttf"),
    ("segoe ui", 400, false, "segoeui.ttf"),
    ("segoe ui", 400, true, "segoeuii.ttf"),
    ("segoe ui", 600, false, "seguisb.ttf"),
    ("segoe ui", 600, true, "seguisbi.ttf"),
    ("segoe ui", 700, false, "segoeuib.ttf"),
    ("segoe ui", 700, true, "segoeuiz.ttf"),
    ("segoe ui", 900, false, "seguibl.ttf"),
    ("segoe ui", 900, true, "seguibli.ttf"),
    ("arial", 400, false, "arial.ttf"),
    ("arial", 400, true, "ariali.ttf"),
    ("arial", 700, false, "arialbd.ttf"),
    ("arial", 700, true, "arialbi.ttf"),
    ("arial", 900, false, "ariblk.ttf"),
    ("times new roman", 400, false, "times.ttf"),
    ("times new roman", 400, true, "timesi.ttf"),
    ("times new roman", 700, false, "timesbd.ttf"),
    ("times new roman", 700, true, "timesbi.ttf"),
    ("consolas", 400, false, "consola.ttf"),
    ("consolas", 400, true, "consolai.ttf"),
    ("consolas", 700, false, "consolab.ttf"),
    ("consolas", 700, true, "consolaz.ttf"),
];
/// Single fonts that are often needed for missing characters.
const SYMBOLS: [(&str, &str); 2] = [
    ("segoe ui emoji", "seguiemj.ttf"),
    ("segoe ui symbol", "seguisym.ttf"),
];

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

/// One style of a font family.
struct Variant {
    weight: (u16, u16),
    italic: bool,
    file: Box<str>,
    index: u32,
}

/// How far a font is from the wanted weight and slant. Smaller is better. The order comes
/// from the CSS font matching rules.
pub(crate) fn distance(
    (light, bold): (u16, u16),
    italic: bool,
    wanted: u16,
    slanted: bool,
) -> (bool, u8, u16) {
    let (group, far) = if (light..=bold).contains(&wanted) {
        (0, 0)
    } else if light > wanted {
        let group = match wanted {
            400..=500 if light <= 500 => 1,
            ..=500 => 3,
            _ => 1,
        };
        (group, light - wanted)
    } else {
        (2, wanted - bold)
    };
    (italic != slanted, group, far)
}

/// A font file that was opened at least once.
struct File {
    name: Box<str>,
    index: u32,
    id: u32,
    source: Option<Source>,
}

pub(crate) struct Installed {
    folder: PathBuf,
    /// Lower case name and file of every font, one per line, read when it is first needed.
    list: Option<String>,
    families: Vec<(Box<str>, Rc<[Variant]>)>,
    files: Vec<File>,
    faces: Vec<Rc<Face>>,
}

impl Installed {
    pub fn new() -> Self {
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        Self {
            folder: PathBuf::from(windows).join("Fonts"),
            list: None,
            families: Vec::new(),
            files: Vec::new(),
            faces: Vec::new(),
        }
    }

    pub fn open_all(&mut self) {
        let files = KNOWN.iter().map(|known| known.3);
        for file in files.chain(SYMBOLS.iter().map(|known| known.1)) {
            self.open(file, 0);
        }
    }

    /// The best font of a family. The name is in lower case.
    pub fn find(&mut self, family: &str, weight: u16, italic: bool) -> Option<Rc<Face>> {
        let family = real_name(family);
        let known = KNOWN
            .iter()
            .filter(|known| known.0 == family)
            .min_by_key(|known| distance((known.1, known.1), known.2, weight, italic));
        let symbols = SYMBOLS.iter().find(|known| known.0 == family);
        let source = known
            .map(|known| known.3)
            .or(symbols.map(|known| known.1))
            .and_then(|file| self.open(file, 0));
        let source = source.or_else(|| {
            let variants = self.family(family);
            let best = variants
                .iter()
                .min_by_key(|found| distance(found.weight, found.italic, weight, italic))?;
            self.open(&best.file, best.index)
        })?;
        Some(self.face(&source, weight, italic))
    }

    /// The font with this full name, for `src: local(...)`. The name is in lower case.
    pub fn full_name(&mut self, name: &str) -> Option<Source> {
        let file = |entry: (&str, &str)| (Box::<str>::from(entry.0), Box::<str>::from(entry.1));
        let entries: Vec<_> = self.entries().map(file).collect();
        // Names in the list are full names, except that "Regular" is left out.
        let short = name.strip_suffix(" regular").unwrap_or(name);
        entries.iter().find_map(|(names, file)| {
            let index = names.split(" & ").position(|entry| entry == short)?;
            self.open(file, index as u32)
        })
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

    /// Closes all files.
    pub fn close(&mut self) {
        self.faces = Vec::new();
        self.files.iter_mut().for_each(|file| file.source = None);
    }

    fn open(&mut self, file: &str, index: u32) -> Option<Source> {
        let is_it = |known: &&mut File| &*known.name == file && known.index == index;
        let known = self.files.iter_mut().find(is_it);
        if let Some(File {
            source: Some(source),
            ..
        }) = &known
        {
            return Some(source.clone());
        }
        let mut source = map(&self.folder.join(file), index)?;
        if let Some(known) = known {
            source.id = known.id;
            known.source = Some(source.clone());
        } else {
            self.files.push(File {
                name: file.into(),
                index,
                id: source.id,
                source: Some(source.clone()),
            });
        }
        Some(source)
    }

    fn entries(&mut self) -> impl Iterator<Item = (&str, &str)> {
        let list = self.list.get_or_insert_with(read_list);
        list.lines().filter_map(|line| line.split_once('\t'))
    }

    fn family(&mut self, family: &str) -> Rc<[Variant]> {
        if let Some((_, found)) = self.families.iter().find(|(name, _)| &**name == family) {
            return found.clone();
        }
        // The list has names such as "arial bold italic", partly in the language of the
        // user. The files know better, so look into those that begin with the family.
        let mut wanted: Vec<(Box<str>, u32)> = Vec::new();
        for (names, file) in self.entries() {
            for (index, name) in names.split(" & ").enumerate() {
                let rest = name.strip_prefix(family);
                if rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')) {
                    wanted.push((file.into(), index as u32));
                }
            }
        }
        let folder = &self.folder;
        let variant = |(file, index): (Box<str>, u32)| {
            let source = map(&folder.join(&*file), index)?;
            has_name(&source, family).then_some(Variant {
                weight: source.weight,
                italic: source.italic,
                file,
                index,
            })
        };
        let found: Rc<[Variant]> = wanted.into_iter().filter_map(variant).collect();
        if self.families.len() >= MAX_FAMILIES {
            self.families.clear();
        }
        self.families.push((family.into(), found.clone()));
        found
    }
}

fn has_name(source: &Source, family: &str) -> bool {
    let names = source.font.names();
    [NameId::TYPOGRAPHIC_FAMILY_NAME, NameId::FAMILY_NAME]
        .into_iter()
        .filter_map(|id| names.get(id))
        .flat_map(|name| name.iter())
        .any(|name| {
            name.name()
                .chars()
                .flat_map(char::to_lowercase)
                .eq(family.chars())
        })
}

fn map(path: &Path, index: u32) -> Option<Source> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: Windows does not let anybody shorten a mapped file, and installed fonts are
    // replaced as a whole, not written to.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Source::new(read_fonts::model::Blob::Shared(Arc::new(map)), index)
}

#[cfg(windows)]
fn read_list() -> String {
    use windows_registry::{CURRENT_USER, LOCAL_MACHINE};
    let mut list = String::new();
    // Fonts of the system, and those that the user installed without being administrator.
    for root in [LOCAL_MACHINE, CURRENT_USER] {
        let Ok(key) = root.open("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts") else {
            continue;
        };
        for (name, file) in key.values().into_iter().flatten() {
            let Ok(file) = String::try_from(file) else {
                continue;
            };
            // "Arial Bold (TrueType)"
            let name = name.rfind(" (").map_or(&*name, |end| &name[..end]);
            if !name.contains(['\t', '\n']) && !file.contains('\n') {
                list.push_str(&name.to_lowercase());
                list.push('\t');
                list.push_str(&file);
                list.push('\n');
            }
        }
    }
    list.shrink_to_fit();
    list
}

#[cfg(not(windows))]
fn read_list() -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_weights_like_css() {
        let best = |wanted, all: &[u16]| {
            let far = |weight: &&u16| distance((**weight, **weight), false, wanted, false);
            *all.iter().min_by_key(far).unwrap()
        };
        assert_eq!(best(400, &[300, 500, 700]), 500);
        assert_eq!(best(500, &[300, 400, 600]), 400);
        assert_eq!(best(450, &[400, 500]), 500);
        assert_eq!(best(300, &[100, 200, 400]), 200);
        assert_eq!(best(300, &[400, 700]), 400);
        assert_eq!(best(600, &[400, 500, 700, 900]), 700);
        assert_eq!(best(900, &[400, 700]), 700);
        assert_eq!(distance((100, 900), true, 550, true), (false, 0, 0));
        assert!(distance((900, 900), true, 400, true) < distance((400, 400), false, 400, true));
    }

    #[cfg(windows)]
    #[test]
    fn finds_installed_fonts() {
        let mut fonts = Installed::new();
        let regular = fonts.find("arial", 400, false).unwrap();
        assert!(Rc::ptr_eq(
            &regular,
            &fonts.find("sans-serif", 500, false).unwrap()
        ));
        assert!(!Rc::ptr_eq(
            &regular,
            &fonts.find("arial", 700, false).unwrap()
        ));
        assert!(fonts.find("no such font", 400, false).is_none());
        // This one is only in the list, with separate files for its styles.
        let names: Vec<_> = fonts
            .family("courier new")
            .iter()
            .map(|v| (v.weight, v.italic))
            .collect();
        assert!(names.contains(&((700, 700), true)), "{names:?}");
        assert!(fonts.full_name("arial bold").is_some());
        assert!(fonts.full_name("arial").is_some());
        assert!(fonts.full_name("arial regular").is_some());
        assert!(fonts.full_name("arial nonsense").is_none());
        fonts.close();
        let again = fonts.find("arial", 400, false).unwrap();
        assert!(!Rc::ptr_eq(&regular, &again) && regular.id == again.id);
        drop(again);
        fonts.clean();
        assert!(fonts.faces.is_empty());
    }
}
