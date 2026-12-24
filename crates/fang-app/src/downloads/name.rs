//! Names for downloaded files. A server chooses them, so they can try to leave the folder, to
//! reach a device of Windows, or to look like another type of file.

use fang_net::Url;

/// UTF-16 units. Leaves room for the folder, a number and the ending of the unfinished file.
const MAX_NAME: usize = 120;
const MAX_ENDING: usize = 20;

/// Files that can do harm when they are opened: programs, scripts, installers, shortcuts,
/// documents with macros and images of disks.
const DANGEROUS: &[&str] = &[
    "ad",
    "ade",
    "adp",
    "appinstaller",
    "application",
    "appref-ms",
    "appx",
    "appxbundle",
    "asp",
    "aspx",
    "bas",
    "bat",
    "cab",
    "cfg",
    "chi",
    "chm",
    "cmd",
    "com",
    "cpl",
    "crt",
    "csh",
    "diagcab",
    "dll",
    "docm",
    "dotm",
    "drv",
    "exe",
    "fon",
    "gadget",
    "grp",
    "hlp",
    "hta",
    "hte",
    "htt",
    "img",
    "inf",
    "ini",
    "ins",
    "iso",
    "isp",
    "jar",
    "job",
    "jnlp",
    "js",
    "jse",
    "ksh",
    "library-ms",
    "lnk",
    "local",
    "manifest",
    "mda",
    "mdb",
    "mde",
    "mdt",
    "mdw",
    "mdz",
    "mht",
    "mhtml",
    "mof",
    "msc",
    "msg",
    "msh",
    "msh1",
    "msh2",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "ocx",
    "ops",
    "pcd",
    "pif",
    "plg",
    "potm",
    "ppam",
    "ppsm",
    "pptm",
    "prf",
    "prg",
    "ps1",
    "ps1xml",
    "ps2",
    "ps2xml",
    "psc1",
    "psc2",
    "psd1",
    "psm1",
    "py",
    "pyc",
    "pyo",
    "pyw",
    "pyz",
    "pyzw",
    "rdp",
    "reg",
    "rgs",
    "scf",
    "scr",
    "sct",
    "search-ms",
    "searchconnector-ms",
    "settingcontent-ms",
    "sh",
    "shb",
    "shs",
    "slk",
    "sldm",
    "swf",
    "sys",
    "theme",
    "themepack",
    "url",
    "vb",
    "vbe",
    "vbs",
    "vbscript",
    "vhd",
    "vhdx",
    "vsix",
    "vsmacros",
    "vxd",
    "website",
    "ws",
    "wsc",
    "wsf",
    "wsh",
    "xbap",
    "xlam",
    "xll",
    "xlsm",
    "xltm",
    "xnk",
    "xrm-ms",
];

/// Endings for files whose name has none.
const TYPES: &[(&str, &str)] = &[
    ("application/pdf", "pdf"),
    ("application/zip", "zip"),
    ("application/x-zip-compressed", "zip"),
    ("application/json", "json"),
    ("application/gzip", "gz"),
    ("application/x-gzip", "gz"),
    ("application/x-7z-compressed", "7z"),
    ("application/vnd.rar", "rar"),
    ("application/x-msdownload", "exe"),
    ("application/x-msi", "msi"),
    ("application/epub+zip", "epub"),
    ("audio/mpeg", "mp3"),
    ("audio/ogg", "ogg"),
    ("audio/wav", "wav"),
    ("image/avif", "avif"),
    ("image/bmp", "bmp"),
    ("image/gif", "gif"),
    ("image/jpeg", "jpg"),
    ("image/png", "png"),
    ("image/svg+xml", "svg"),
    ("image/webp", "webp"),
    ("image/x-icon", "ico"),
    ("image/vnd.microsoft.icon", "ico"),
    ("text/css", "css"),
    ("text/csv", "csv"),
    ("text/html", "html"),
    ("text/plain", "txt"),
    ("video/mp4", "mp4"),
    ("video/webm", "webm"),
];

/// The value of a header with one byte per char, as text.
fn utf8(text: &str) -> String {
    let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c).ok()).collect();
    match bytes.map(String::from_utf8) {
        Some(Ok(text)) => text,
        _ => text.to_owned(),
    }
}

/// `%20` and similar. Bytes that are no UTF-8 count as Latin-1.
fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = after.get(..2).and_then(|two| std::str::from_utf8(two).ok());
        let byte = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match byte.filter(|_| *first == b'%') {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes)
        .unwrap_or_else(|error| error.as_bytes().iter().map(|byte| *byte as char).collect())
}

/// The first word of `Content-Disposition` and its values.
fn disposition(header: &str) -> (String, Vec<(String, String)>) {
    let mut parts = Vec::new();
    let (mut part, mut quoted, mut escaped) = (String::new(), false, false);
    for char in header.chars() {
        match char {
            _ if escaped => {
                part.push(char);
                escaped = false;
            }
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => parts.push(std::mem::take(&mut part)),
            _ => part.push(char),
        }
    }
    parts.push(part);
    let mut parts = parts.into_iter();
    let kind = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
    let values = parts.filter_map(|part| {
        let (name, value) = part.split_once('=')?;
        let name = name.trim().to_ascii_lowercase();
        Some((name, value.trim().to_owned()))
    });
    (kind, values.collect())
}

/// Whether the server wants the answer to be saved and not shown.
pub fn is_attachment(header: Option<&str>) -> bool {
    header.is_some_and(|header| {
        let kind = disposition(header).0;
        // Some servers leave the first word out.
        !matches!(&*kind, "inline" | "") && !kind.contains('=')
    })
}

fn from_header(header: &str) -> Option<String> {
    let (_, values) = disposition(header);
    let find = |wanted| values.iter().find(|(name, _)| name == wanted);
    let long = find("filename*").and_then(|(_, value)| {
        let (charset, rest) = value.split_once('\'')?;
        let (_, text) = rest.split_once('\'')?;
        let known =
            charset.eq_ignore_ascii_case("utf-8") || charset.eq_ignore_ascii_case("iso-8859-1");
        known.then(|| decode(text))
    });
    let name = long.or_else(|| Some(utf8(&find("filename")?.1)));
    name.filter(|name| !name.trim().is_empty())
}

/// Characters that nobody sees, or that turn the text around: `gpj.exe` can look like `exe.jpg`.
fn is_invisible(char: char) -> bool {
    matches!(
        char,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

/// A name of Windows for a device or a special file, with any ending.
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end();
    let stem = stem.to_uppercase();
    let port = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    let digit = |rest: &str| {
        let mut chars = rest.chars();
        let first = chars.next();
        chars.next().is_none() && first.is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c))
    };
    matches!(
        &*stem,
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || port.is_some_and(digit)
        || matches!(
            &*name.to_uppercase(),
            "DESKTOP.INI" | "THUMBS.DB" | "AUTORUN.INF"
        )
}

/// Name and ending. `.tar.gz` and similar stay together.
pub fn split(name: &str) -> (&str, &str) {
    let Some(mut dot) = name.rfind('.').filter(|dot| *dot > 0) else {
        return (name, "");
    };
    if name[..dot].to_ascii_lowercase().ends_with(".tar") && dot > 4 {
        dot -= 4;
    }
    if name.len() - dot > MAX_ENDING {
        return (name, "");
    }
    name.split_at(dot)
}

/// Turns any text into the name of a file in a folder. It may be empty.
pub fn clean(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut clean = String::new();
    for char in name.chars().filter(|char| !is_invisible(*char)) {
        let char = match char {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            // Many spaces would push the ending out of sight.
            char if char.is_whitespace() || char.is_control() => ' ',
            char => char,
        };
        if char != ' ' || !clean.ends_with(' ') {
            clean.push(char);
        }
    }
    // Windows drops these at the end without a word, so the ending would be another one.
    let clean = clean.trim_end_matches(['.', ' ']).trim_start();
    let mut clean = match clean.strip_prefix('.') {
        Some(rest) => format!("_{rest}"),
        None => clean.to_owned(),
    };
    // `x.{CLSID}` would open as something else, and its ending is hidden.
    if split(&clean).1.contains('{') || clean.rsplit('.').next().is_some_and(|e| e.starts_with('{'))
    {
        clean = clean.replace(['{', '}'], "_");
    }
    if is_reserved(&clean) {
        clean.insert(0, '_');
    }
    shorten(&clean)
}

/// Cuts the middle, so that the ending stays.
fn shorten(name: &str) -> String {
    let units = |text: &str| text.encode_utf16().count();
    if units(name) <= MAX_NAME {
        return name.to_owned();
    }
    let (stem, ending) = split(name);
    let mut room = MAX_NAME - units(ending);
    let mut end = 0;
    for (at, char) in stem.char_indices() {
        if room < char.len_utf16() {
            break;
        }
        room -= char.len_utf16();
        end = at + char.len_utf8();
    }
    format!("{}{ending}", stem[..end].trim_end_matches(['.', ' ']))
}

/// The name for an answer. `wanted` is what the link asks for; the server knows better.
pub fn choose(header: Option<&str>, wanted: Option<&str>, url: &Url, kind: &str) -> String {
    let from_url = || {
        let last = url.path_segments().and_then(|mut parts| parts.next_back());
        clean(&decode(last.unwrap_or("")))
    };
    let mut name = header
        .and_then(from_header)
        .map_or(String::new(), |name| clean(&name));
    if name.is_empty() {
        name = wanted.map_or(String::new(), clean);
    }
    if name.is_empty() {
        name = from_url();
    }
    if name.is_empty() {
        name = "download".into();
    }
    if split(&name).1.is_empty()
        && let Some((_, ending)) = TYPES.iter().find(|(known, _)| *known == kind)
    {
        name = shorten(&format!("{name}.{ending}"));
    }
    name
}

/// `name (2).zip`. The first number is 0, which is the name itself.
pub fn numbered(name: &str, number: u32) -> String {
    if number == 0 {
        return name.to_owned();
    }
    let (stem, ending) = split(name);
    format!("{stem} ({number}){ending}")
}

/// Whether opening the file can do harm.
pub fn is_dangerous(name: &str) -> bool {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    let ending = ending.trim().to_lowercase();
    DANGEROUS.contains(&&*ending)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_hostile_names_harmless() {
        let long = "ç".repeat(500) + ".pdf";
        for (name, wanted) in [
            ("../../Windows/x.dll", "x.dll"),
            ("..\\..\\x.dll", "x.dll"),
            ("C:\\x.txt", "x.txt"),
            ("C:x.txt", "C_x.txt"),
            ("a.txt:hidden.exe", "a.txt_hidden.exe"),
            ("..", ""),
            ("...", ""),
            ("folder/", ""),
            ("CON", "_CON"),
            ("con.txt", "_con.txt"),
            ("nul .tar.gz", "_nul .tar.gz"),
            ("com1", "_com1"),
            ("LPT³.log", "_LPT³.log"),
            ("COM10", "COM10"),
            ("console.log", "console.log"),
            ("desktop.ini", "_desktop.ini"),
            ("file.exe. . .", "file.exe"),
            (" file.txt ", "file.txt"),
            (".htaccess", "_htaccess"),
            ("photo\u{202e}gpj.exe", "photogpj.exe"),
            ("a\u{200b}b\u{feff}\u{2066}.zip", "ab.zip"),
            ("photo.jpg                      .exe", "photo.jpg .exe"),
            ("a\u{3000}\u{a0}b.txt", "a b.txt"),
            ("a\r\nb\0\t.txt", "a b .txt"),
            ("a<b>|?*\".txt", "a_b_____.txt"),
            (
                "x.{645FF040-5081-101B-9F08-00AA002F954E}",
                "x._645FF040-5081-101B-9F08-00AA002F954E_",
            ),
            ("Işık çok güzel 日本.pdf", "Işık çok güzel 日本.pdf"),
        ] {
            assert_eq!(clean(name), wanted, "{name:?}");
        }
        let short = clean(&long);
        assert!(short.ends_with("ç.pdf") && short.encode_utf16().count() == MAX_NAME);
        // Cleaning again changes nothing, so no trick needs two rounds.
        for name in [
            "\u{200b}.\u{200b}.",
            "._",
            "con\u{200b}",
            ". .x",
            "x. .\u{202e}.",
        ] {
            assert_eq!(clean(&clean(name)), clean(name), "{name:?}");
        }
        assert_eq!(clean("con\u{200b}"), "_con");
    }

    #[test]
    fn chooses_a_name() {
        let url = Url::parse("https://a.test/files/My%20file.zip?x=/no.txt").unwrap();
        let from = |header: &str| choose(Some(header), Some("page.txt"), &url, "");
        assert_eq!(from("attachment; filename=\"a;b \\\"c.txt\""), "a;b _c.txt");
        assert_eq!(from("attachment; filename=plain.txt; x=y"), "plain.txt");
        assert_eq!(
            from("attachment; filename=\"a.txt\"; filename*=UTF-8''%C3%A7%2F..%2Fb.txt"),
            "b.txt"
        );
        assert_eq!(from("attachment; FileName=\"\u{c3}\u{a7}.txt\""), "ç.txt");
        assert_eq!(from("attachment; filename=\"..\""), "page.txt");
        assert_eq!(from("attachment"), "page.txt");
        assert_eq!(choose(None, None, &url, ""), "My file.zip");
        let bare = Url::parse("https://a.test/").unwrap();
        assert_eq!(choose(None, None, &bare, "application/pdf"), "download.pdf");
        assert_eq!(
            choose(None, Some("rapor"), &bare, "application/pdf"),
            "rapor.pdf"
        );
        for (header, wanted) in [
            (Some("attachment"), true),
            (Some("Attachment; filename=x"), true),
            (Some("odd"), true),
            (Some("inline; filename=x"), false),
            (Some("filename=x"), false),
            (None, false),
        ] {
            assert_eq!(is_attachment(header), wanted, "{header:?}");
        }
    }

    #[test]
    fn numbers_and_warns() {
        assert_eq!(numbered("a.txt", 0), "a.txt");
        assert_eq!(numbered("a.b.txt", 2), "a.b (2).txt");
        assert_eq!(numbered("a.tar.gz", 1), "a (1).tar.gz");
        assert_eq!(numbered("README", 1), "README (1)");
        for name in [
            "a.exe",
            "a.pdf.EXE",
            "x.Lnk",
            "a.docm",
            "a.js",
            "a.iso",
            "setup.msi",
        ] {
            assert!(is_dangerous(name), "{name}");
        }
        for name in ["a.pdf", "exe", "a.exe.txt", "a.zip", "a.jpg"] {
            assert!(!is_dangerous(name), "{name}");
        }
    }
}
