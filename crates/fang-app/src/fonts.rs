//! Fonts for pages. A page process cannot open the installed ones, so it asks for them by
//! name, and those that the page brings along are downloaded like other files.

use data_url::DataUrl;
use fang_css::{FontFace, FontSource, Stylesheet};
use fang_net::Url;
use fang_sandbox::message::{FontHandle, FromPage, MAX_FONT_NAME, MAX_URL};
use fang_sandbox::{Process, SharedFile, share_file};
use fang_text::{Finder, FontFile, Query, WebFonts, find_font, unpack};
use std::io::Write;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, PoisonError};

/// Installed fonts that a page may ask for, also those that do not exist.
pub const MAX_INSTALLED: usize = 500;
/// Fonts that a page may download.
pub const MAX_DOWNLOADS: usize = 100;
/// Bytes of fonts that are copied for one page, see [`share_file`]. The others cost nothing,
/// but a hijacked page could fill the memory by asking for the same copy again and again.
pub const MAX_COPIED: u64 = 64 << 20;

/// Finds installed fonts for a page process. Waits for each answer.
pub fn finder(
    to: Arc<Mutex<impl Write + 'static>>,
    answers: Receiver<Option<FontHandle>>,
) -> Finder {
    let mut left = MAX_INSTALLED;
    Box::new(move |query| {
        if left == 0 || query.name.len() > MAX_FONT_NAME {
            return None;
        }
        left -= 1;
        let question = FromPage::Font {
            name: query.name.to_string(),
            style: query.style,
        };
        let to = &mut *to.lock().unwrap_or_else(PoisonError::into_inner);
        question.send(to).ok()?;
        let font = answers.recv().ok()??;
        Some(FontFile {
            data: Arc::new(SharedFile::open(font.file).ok()?),
            index: font.index,
            number: font.number,
        })
    })
}

/// The answer of the browser process. The name is not trusted, see [`find_font`].
/// `copies` is what is left of [`MAX_COPIED`].
pub fn open(
    name: String,
    style: Option<(u16, bool)>,
    page: Option<&Process>,
    copies: &mut u64,
) -> Option<FontHandle> {
    let name = name.into();
    let font = find_font(&Query { name, style })?;
    if font.private_path {
        take(copies, font.file.metadata().ok()?.len())?;
    }
    Some(FontHandle {
        file: share_file(&font.file, font.private_path, page).ok()?,
        index: font.index,
        number: font.number,
    })
}

/// Takes `length` bytes, or nothing if fewer are left.
fn take(left: &mut u64, length: u64) -> Option<()> {
    *left = left.checked_sub(length)?;
    Some(())
}

/// The fonts in the rules of a style sheet, with complete addresses.
pub fn faces(sheet: &Stylesheet, base: &Url) -> Vec<FontFace> {
    let mut faces = sheet.faces().to_vec();
    for face in &mut faces {
        face.sources.retain_mut(|source| {
            let FontSource::Url(address) = source else {
                return true;
            };
            let url = base.join(address).ok();
            let url = url.filter(|url| matches!(url.scheme(), "http" | "https" | "data"));
            *address = url.as_ref().map_or("", Url::as_str).into();
            url.is_some()
        });
    }
    faces
}

/// The fonts that the last layout missed. Those inside of the style sheet, and those that
/// cannot be downloaded, are handled at once, and then the page has to be laid out again.
/// The others are added to `downloads`.
pub fn take_wanted(fonts: &WebFonts, downloads: &mut Vec<Url>, left: &mut usize) -> bool {
    let mut again = false;
    for address in fonts.wanted() {
        let mut file = None;
        if address.starts_with("data:") {
            let data = DataUrl::process(&address).ok();
            file = data.and_then(|data| Some(data.decode_to_vec().ok()?.0));
        } else if address.len() <= MAX_URL
            && *left > 0
            && let Ok(url) = Url::parse(&address)
        {
            *left -= 1;
            downloads.push(url);
            continue;
        }
        fonts.add(&address, file.and_then(unpack));
        again = true;
    }
    again
}

#[cfg(test)]
mod tests {
    use super::*;
    use fang_css::Viewport;
    use std::sync::mpsc;

    #[test]
    fn completes_addresses() {
        let view = Viewport {
            width: 100.0,
            height: 100.0,
        };
        let css = "@font-face{font-family:x;src:local(y),url(../f.woff2),url(file:///c:/x)}";
        let base = Url::parse("https://a.test/css/a/b.css").unwrap();
        let faces = faces(&Stylesheet::parse(css, view), &base);
        assert_eq!(faces[0].sources.len(), 2);
        let url = "https://a.test/css/f.woff2";
        assert_eq!(faces[0].sources[1], FontSource::Url(url.into()));
    }

    #[test]
    fn asks_within_the_limits() {
        let (send, answers) = mpsc::channel();
        (0..MAX_INSTALLED).for_each(|_| send.send(None).unwrap());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut find = finder(sent.clone(), answers);
        let mut ask = |name: String| {
            let style = None;
            assert!(
                find(&Query {
                    name: name.into(),
                    style
                })
                .is_none()
            );
        };
        // The browser process would end the page for this.
        ask("x".repeat(MAX_FONT_NAME + 1));
        assert!(sent.lock().unwrap().is_empty());
        (0..MAX_INSTALLED).for_each(|number| ask(number.to_string()));
        let all = sent.lock().unwrap().len();
        ask("one more".into());
        assert_eq!(sent.lock().unwrap().len(), all);
        // Without an answer it goes on when the browser process is gone.
        let (_, answers) = mpsc::channel();
        let query = Query {
            name: "arial".into(),
            style: None,
        };
        assert!(finder(sent, answers)(&query).is_none());
    }

    #[test]
    fn copies_within_the_limit() {
        let mut left = MAX_COPIED;
        assert!(take(&mut left, MAX_COPIED - 10).is_some());
        assert!(take(&mut left, 11).is_none());
        // A smaller font still fits.
        assert!(take(&mut left, 10).is_some());
        assert!(take(&mut left, 1).is_none());
    }

    #[test]
    fn shares_only_installed_fonts() {
        // The fonts of Windows are not copied.
        let left = &mut 0;
        let font = open("arial".into(), Some((400, false)), None, left).unwrap();
        let file = SharedFile::open(font.file).unwrap();
        assert!(file.as_ref().starts_with(&[0, 1, 0, 0]));
        for name in ["arial.ttf", "../../win.ini", "c:\\windows\\win.ini", ""] {
            assert_eq!(open(name.into(), None, None, left), None, "{name}");
        }
    }
}
