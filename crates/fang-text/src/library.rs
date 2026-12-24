//! The list of fonts installed with Windows, and which file fits best to a name. Only the
//! browser process can read them; page processes ask it for files by name.

use crate::face::Source;
use crate::installed::{Data, FontFile, Query};
use read_fonts::model::Blob;
use read_fonts::types::NameId;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Families whose files are remembered.
const MAX_FAMILIES: usize = 64;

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

struct Library {
    folder: PathBuf,
    /// Lower case name and file of every font, one per line, read when it is first needed.
    list: Option<String>,
    families: Vec<(Box<str>, Arc<[Variant]>)>,
    /// Fonts that were given out. The place in this list is their number.
    given: Vec<(Box<str>, u32)>,
}

/// One for the whole program, so the list is read only once.
static LIBRARY: Mutex<Library> = Mutex::new(Library {
    folder: PathBuf::new(),
    list: None,
    families: Vec::new(),
    given: Vec::new(),
});

/// An installed font for somebody who cannot open files.
pub struct OpenFont {
    pub file: File,
    /// Place in a file with several fonts.
    pub index: u32,
    /// The same for the same font, as long as the program runs.
    pub number: u32,
    /// It does not belong to Windows, so its path can contain the name of the person.
    pub private_path: bool,
}

/// The installed font that fits best. The names can come from anywhere: they are only
/// compared with those of the installed fonts.
pub fn find_font(query: &Query) -> Option<OpenFont> {
    let mut library = LIBRARY.lock().unwrap_or_else(PoisonError::into_inner);
    if library.folder.as_os_str().is_empty() {
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        library.folder = PathBuf::from(windows).join("Fonts");
    }
    match query.style {
        Some((weight, italic)) => library.find(&query.name, weight, italic),
        None => library.full_name(&query.name),
    }
}

/// The same for this process, as mapped memory.
pub(crate) fn open_here(query: &Query) -> Option<FontFile> {
    let font = find_font(query)?;
    Some(FontFile {
        data: map(&font.file)?,
        index: font.index,
        number: font.number,
    })
}

impl Library {
    fn find(&mut self, family: &str, weight: u16, italic: bool) -> Option<OpenFont> {
        let known = KNOWN
            .iter()
            .filter(|known| known.0 == family)
            .min_by_key(|known| distance((known.1, known.1), known.2, weight, italic));
        let symbols = SYMBOLS.iter().find(|known| known.0 == family);
        let known = known
            .map(|known| known.3)
            .or(symbols.map(|known| known.1))
            .and_then(|file| self.open(file, 0));
        known.or_else(|| {
            let variants = self.family(family);
            let best = variants
                .iter()
                .min_by_key(|found| distance(found.weight, found.italic, weight, italic))?;
            self.open(&best.file, best.index)
        })
    }

    fn full_name(&mut self, name: &str) -> Option<OpenFont> {
        // Names in the list are full names, except that "Regular" is left out.
        let short = name.strip_suffix(" regular").unwrap_or(name);
        let (file, index) = self.entries().find_map(|(names, file)| {
            let index = names.split(" & ").position(|entry| entry == short)?;
            Some((Box::<str>::from(file), index as u32))
        })?;
        self.open(&file, index)
    }

    fn open(&mut self, name: &str, index: u32) -> Option<OpenFont> {
        let file = File::open(self.folder.join(name)).ok()?;
        let known = self
            .given
            .iter()
            .position(|known| (&*known.0, known.1) == (name, index));
        let number = known.unwrap_or_else(|| {
            self.given.push((name.into(), index));
            self.given.len() - 1
        });
        Some(OpenFont {
            file,
            index,
            number: number as u32,
            private_path: Path::new(name).components().count() > 1,
        })
    }

    fn entries(&mut self) -> impl Iterator<Item = (&str, &str)> {
        let list = self.list.get_or_insert_with(read_list);
        list.lines().filter_map(|line| line.split_once('\t'))
    }

    fn family(&mut self, family: &str) -> Arc<[Variant]> {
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
            let opened = std::fs::File::open(folder.join(&*file)).ok()?;
            let source = Source::new(Blob::Shared(map(&opened)?), index)?;
            has_name(&source, family).then_some(Variant {
                weight: source.weight,
                italic: source.italic,
                file,
                index,
            })
        };
        let found: Arc<[Variant]> = wanted.into_iter().filter_map(variant).collect();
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

fn map(file: &File) -> Option<Data> {
    // SAFETY: Windows does not let anybody shorten a mapped file, and installed fonts are
    // replaced as a whole, not written to.
    let map = unsafe { memmap2::Mmap::map(file) }.ok()?;
    Some(Arc::new(map))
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
    fn only_finds_installed_fonts() {
        let find = |name: &str, style| {
            find_font(&Query {
                name: name.into(),
                style,
            })
        };
        let style = Some((400, false));
        let arial = find("arial", style).unwrap();
        assert_eq!(
            find("arial", Some((500, false))).unwrap().number,
            arial.number
        );
        assert_ne!(
            find("arial", Some((700, false))).unwrap().number,
            arial.number
        );
        for name in ["arial", "arial regular", "arial bold"] {
            assert!(find(name, None).is_some(), "{name}");
        }
        // None of these is taken for a file.
        let long = "a".repeat(100_000);
        let names = [
            "",
            " ",
            "arial.ttf",
            "..\\fonts\\arial.ttf",
            "c:\\windows\\fonts\\arial.ttf",
            "\\\\server\\share",
            "arial nonsense",
            "arial\0",
            "arial\tarial.ttf",
            &long,
        ];
        for name in names {
            assert!(find(name, style).is_none(), "{name}");
            assert!(find(name, None).is_none(), "{name}");
        }
        // This one is only in the list, with separate files for its styles.
        let mut library = LIBRARY.lock().unwrap();
        let courier = library.family("courier new");
        let styles: Vec<_> = courier.iter().map(|v| (v.weight, v.italic)).collect();
        assert!(styles.contains(&((700, 700), true)), "{styles:?}");
    }
}
