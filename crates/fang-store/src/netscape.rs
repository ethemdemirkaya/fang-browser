//! The bookmark file format from the 1990s that all browsers still read and write.
//!
//! It looks like HTML but its lists are never closed properly, so it is read tag by tag.

use crate::{Bookmark, Time};

pub const HEAD: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
";

/// Folders that are nested deeper are put into the last allowed one.
pub const MAX_DEPTH: usize = 100;

#[derive(Debug, PartialEq, Eq)]
pub enum Item {
    /// Start of the bookmarks bar.
    Toolbar,
    Folder {
        title: String,
        added: Option<Time>,
    },
    /// End of the folder or bar that was started last.
    End,
    Link {
        title: String,
        url: String,
        added: Option<Time>,
    },
}

pub fn write(bookmark: &Bookmark, depth: usize, out: &mut String) {
    let indent = "    ".repeat(depth);
    let title = escape(&bookmark.title);
    let added = bookmark.added / 1000;
    out.push_str(&match &bookmark.url {
        Some(url) => {
            let url = escape(url);
            format!("{indent}<DT><A HREF=\"{url}\" ADD_DATE=\"{added}\">{title}</A>\n")
        }
        None => format!("{indent}<DT><H3 ADD_DATE=\"{added}\">{title}</H3>\n"),
    });
}

pub fn parse(html: &str) -> Vec<Item> {
    let mut items = Vec::new();
    // For every open list: did it start a folder of ours?
    let mut lists = Vec::new();
    let mut depth = 0;
    let mut heading = None;
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        rest = &rest[start + 1..];
        let Some(end) = tag_end(rest) else { break };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let name = tag.split(|c: char| c.is_ascii_whitespace()).next();
        match name.unwrap_or_default().to_ascii_lowercase().as_str() {
            "h3" => {
                let title = text_until(&mut rest, "</h3");
                let toolbar = attribute(tag, "personal_toolbar_folder")
                    .is_some_and(|value| value.eq_ignore_ascii_case("true"));
                heading = Some(if toolbar {
                    Item::Toolbar
                } else {
                    Item::Folder {
                        title,
                        added: added(tag),
                    }
                });
            }
            "dl" => {
                // A list without a heading is the outermost one.
                let folder = heading.take().filter(|_| depth < MAX_DEPTH);
                lists.push(folder.is_some());
                if let Some(folder) = folder {
                    items.push(folder);
                    depth += 1;
                }
            }
            "/dl" if lists.pop() == Some(true) => {
                items.push(Item::End);
                depth -= 1;
            }
            "a" => {
                let title = text_until(&mut rest, "</a");
                if let Some(url) = attribute(tag, "href").filter(|url| !url.is_empty()) {
                    items.push(Item::Link {
                        title,
                        url,
                        added: added(tag),
                    });
                }
            }
            _ => {}
        }
    }
    items
}

/// Finds the `>` that ends a tag. Addresses in quotes can contain one.
fn tag_end(text: &str) -> Option<usize> {
    let mut quoted = false;
    text.find(|c| {
        quoted ^= c == '"';
        c == '>' && !quoted
    })
}

/// Takes the text up to an end tag. A missing end tag ends the text at the next tag.
fn text_until(rest: &mut &str, end: &str) -> String {
    let stop = rest.find('<').unwrap_or(rest.len());
    let mut text = &rest[..stop];
    // Some programs write titles with tags inside. Only look nearby, or a file without end tags
    // would take forever.
    let near = rest
        .char_indices()
        .take(2000)
        .map(|(at, _)| at)
        .find(|at| starts_with(&rest[*at..], end));
    if let Some(near) = near {
        text = &rest[..near];
        *rest = &rest[near..];
    } else {
        *rest = &rest[stop..];
    }
    unescape(text.trim())
}

fn starts_with(text: &str, start: &str) -> bool {
    text.get(..start.len())
        .is_some_and(|text| text.eq_ignore_ascii_case(start))
}

/// Value of `name="value"`.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    loop {
        let quote = rest.find("=\"")?;
        let key = rest[..quote]
            .rsplit(|c: char| c.is_ascii_whitespace())
            .next()?;
        let value = &rest[quote + 2..];
        let end = value.find('"')?;
        if key.eq_ignore_ascii_case(name) {
            return Some(unescape(&value[..end]));
        }
        rest = &value[end + 1..];
    }
}

/// The file has seconds.
fn added(tag: &str) -> Option<Time> {
    let seconds: Time = attribute(tag, "add_date")?.trim().parse().ok()?;
    seconds.checked_mul(1000).filter(|time| *time > 0)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        // The longest name that can be meant is `&#1114111;`.
        let end = rest.bytes().take(10).position(|byte| byte == b';');
        match end.and_then(|end| Some((entity(&rest[1..end])?, end))) {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let number = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(number)?
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_file_from_chrome() {
        let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1" PERSONAL_TOOLBAR_FOLDER="true">Bar</H3>
    <DL><p>
        <DT><A HREF="https://a.example/?x=1&amp;y=>" ICON="data:image/png;base64,AA==">A &#39;1&#39;</A>
        <DT><H3>Sub &lt;b&gt;</H3>
        <DL><p>
        </DL><p>
    </DL><p>
    <DT><a href="https://b.example" add_date="20">B
</DL><p>"#;
        let link = |title: &str, url: &str, added| Item::Link {
            title: title.into(),
            url: url.into(),
            added,
        };
        assert_eq!(
            parse(html),
            [
                Item::Toolbar,
                link("A '1'", "https://a.example/?x=1&y=>", None),
                Item::Folder {
                    title: "Sub <b>".into(),
                    added: None
                },
                Item::End,
                Item::End,
                link("B", "https://b.example", Some(20_000)),
            ]
        );
    }

    #[test]
    fn survives_nonsense() {
        for html in [
            "<",
            "<a",
            "<a href=\"",
            "</dl></dl>",
            "<h3>ş",
            "<a href=\"x\">&#x110000;&;&ş",
            "<dl",
        ] {
            parse(html);
            for end in (0..html.len()).filter(|end| html.is_char_boundary(*end)) {
                parse(&html[..end]);
            }
        }
        let deep = "<h3>x</h3><dl>".repeat(500);
        assert_eq!(parse(&deep).len(), MAX_DEPTH);
    }
}
