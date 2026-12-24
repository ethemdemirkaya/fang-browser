//! Runs the shared HTML parser tests of the web platform.
//!
//! `tests/data` has a small part of them, which always runs. To run all of them, download
//! them with `python tools/fetch_html_tests.py <folder>` and set `FANG_HTML_TESTS` to that
//! folder. The output counts the tests that are skipped or known to fail; all others must pass.
//!
//! Result with all tests of the pinned versions: tokenizer 7040 of 7046 (6 skipped, they
//! need lone surrogates), tree construction 3890 of 3904 (8 known failures, 6 skipped that
//! need JavaScript). Each tree test runs with scripting on and off unless it asks for one.
//! Expected parse errors are not compared, because the parser does not report them.

use fang_dom::{AttrNamespace, Document, Element, Name, Namespace, NodeId, NodeKind};
use fang_html::{State, Token, Tokenizer, parse_fragment, parse_with_scripting};
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// Folders that contain `tokenizer` and `tree-construction`.
fn folders() -> Vec<PathBuf> {
    let small = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let all = std::env::var_os("FANG_HTML_TESTS").map(PathBuf::from);
    [Some(small), all].into_iter().flatten().collect()
}

fn files(folder: &Path, extension: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(folder)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", folder.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == extension) {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            found.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
    assert!(!found.is_empty(), "no tests in {}", folder.display());
    found.sort();
    found
}

#[derive(Default)]
struct Score {
    passed: usize,
    failed: usize,
    known: usize,
    skipped: usize,
}

impl Score {
    fn check(&mut self, file: &str, input: &str, expected: &str, found: &str) {
        if expected == found {
            self.passed += 1;
            return;
        }
        // `<selectedcontent>` copies the chosen option into itself. That is behaviour of
        // the select element, which Fang does not have yet.
        if input.contains("<selectedcontent>") {
            self.known += 1;
            return;
        }
        self.failed += 1;
        if self.failed <= 20 {
            println!("--- {file}: {input:?}\nexpected:\n{expected}\nfound:\n{found}");
        }
    }

    fn finish(self, what: &str, folder: &Path) {
        println!(
            "{what} in {}: {} passed, {} failed, {} known failures, {} skipped",
            folder.display(),
            self.passed,
            self.failed,
            self.known,
            self.skipped
        );
        assert_eq!(self.failed, 0, "{what}");
    }
}

#[test]
fn tokenizer() {
    for folder in folders() {
        let mut score = Score::default();
        for (file, text) in files(&folder.join("tokenizer"), "test") {
            let json = Json::parse(&text);
            // "xmlViolationTests" are for parsers that must produce valid XML.
            for test in json.get("tests").map_or(&[][..], Json::list) {
                tokenizer_test(&file, test, &mut score);
            }
        }
        score.finish("tokenizer", &folder);
    }
}

fn tokenizer_test(file: &str, test: &Json, score: &mut Score) {
    let escaped = test.get("doubleEscaped").is_some();
    let states: Vec<&str> = match test.get("initialStates") {
        Some(list) => list.list().iter().map(Json::text).collect(),
        None => vec!["Data state"],
    };
    let (Some(input), Some(expected)) = (
        unescape(test.get("input").unwrap().text(), escaped),
        expected_tokens(test.get("output").unwrap().list(), escaped),
    ) else {
        // A lone surrogate cannot be in a Rust string, and the decoder never makes one.
        score.skipped += states.len();
        return;
    };
    for state in states {
        let mut tokenizer = Tokenizer::new(&input);
        tokenizer.set_state(match state {
            "Data state" => State::Data,
            "PLAINTEXT state" => State::Plaintext,
            "RCDATA state" => State::Rcdata,
            "RAWTEXT state" => State::Rawtext,
            "Script data state" => State::ScriptData,
            "CDATA section state" => State::Cdata,
            other => panic!("unknown state {other}"),
        });
        if let Some(name) = test.get("lastStartTag") {
            tokenizer.set_last_start(name.text().into());
        }
        let mut found = Vec::new();
        for token in tokenizer {
            push_token(&mut found, token);
        }
        score.check(file, &input, &expected.join("\n"), &found.join("\n"));
    }
}

/// Writes a token in the same form as `expected_tokens`, and joins text.
fn push_token(out: &mut Vec<String>, token: Token) {
    let line = match token {
        Token::Text(text) => {
            match out.last_mut() {
                Some(last) if last.starts_with("Character") => last.push_str(&text),
                _ => out.push(format!("Character {text}")),
            }
            return;
        }
        Token::Comment(text) => format!("Comment {text}"),
        Token::ProcessingInstruction { target, data } => {
            format!("ProcessingInstruction {target} {data}")
        }
        Token::End(name) => format!("EndTag {name}"),
        Token::Start(tag) => {
            let mut attrs: Vec<_> = tag
                .attrs
                .iter()
                .map(|(name, value)| format!(" {name}={value:?}"))
                .collect();
            attrs.sort();
            format!(
                "StartTag {}{} {}",
                tag.name,
                attrs.concat(),
                tag.self_closing
            )
        }
        Token::Doctype(token) => format!(
            "DOCTYPE {:?} {:?} {:?} {}",
            token.name, token.public_id, token.system_id, !token.force_quirks
        ),
    };
    out.push(line);
}

fn expected_tokens(tokens: &[Json], escaped: bool) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for token in tokens {
        let parts = token.list();
        let text = |at: usize| unescape(parts[at].text(), escaped);
        let optional = |at: usize| match &parts[at] {
            Json::Null => Some(None),
            _ => text(at).map(Some),
        };
        let line = match parts[0].text() {
            "Character" => match out.last_mut() {
                Some(last) if last.starts_with("Character") => {
                    last.push_str(&text(1)?);
                    continue;
                }
                _ => format!("Character {}", text(1)?),
            },
            "StartTag" => {
                let Json::Object(attrs) = &parts[2] else {
                    panic!("no attributes");
                };
                let mut list = Vec::new();
                for (name, value) in attrs {
                    let name = unescape(name, escaped)?;
                    list.push(format!(" {name}={:?}", unescape(value.text(), escaped)?));
                }
                list.sort();
                let closed = parts.get(3) == Some(&Json::Bool(true));
                format!("StartTag {}{} {closed}", text(1)?, list.concat())
            }
            "DOCTYPE" => format!(
                "DOCTYPE {:?} {:?} {:?} {}",
                optional(1)?,
                optional(2)?,
                optional(3)?,
                parts[4] == Json::Bool(true)
            ),
            "ProcessingInstruction" => format!("ProcessingInstruction {} {}", text(1)?, text(2)?),
            kind => format!("{kind} {}", text(1)?),
        };
        out.push(line);
    }
    Some(out)
}

/// Decodes `\uXXXX` in tests that are escaped twice. `None` for a lone surrogate.
fn unescape(text: &str, escaped: bool) -> Option<String> {
    if text.contains(LONE_SURROGATE) {
        return None;
    }
    if !escaped {
        return Some(text.into());
    }
    let decoded = Json::parse(&format!("\"{}\"", text.replace('"', "\\\"")));
    unescape(decoded.text(), false)
}

/// Stands for a lone surrogate. This private character is not used in the tests.
const LONE_SURROGATE: char = '\u{10fffd}';

/// Just enough JSON for the test files, so that no extra crate is needed.
#[derive(Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number,
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn parse(text: &str) -> Self {
        let mut rest = text;
        let value = Self::value(&mut rest);
        assert!(rest.trim().is_empty(), "text after JSON");
        value
    }

    fn get(&self, key: &str) -> Option<&Self> {
        let Self::Object(entries) = self else {
            return None;
        };
        let entry = entries.iter().find(|(k, _)| k == key);
        entry.map(|(_, value)| value)
    }

    fn list(&self) -> &[Self] {
        match self {
            Self::List(items) => items,
            other => panic!("not a list: {other:?}"),
        }
    }

    fn text(&self) -> &str {
        match self {
            Self::Text(text) => text,
            other => panic!("not a text: {other:?}"),
        }
    }

    fn accept(rest: &mut &str, wanted: &str) -> bool {
        *rest = rest.trim_start();
        match rest.strip_prefix(wanted) {
            Some(after) => {
                *rest = after;
                true
            }
            None => false,
        }
    }

    fn value(rest: &mut &str) -> Self {
        for (word, value) in [
            ("null", Self::Null),
            ("true", Self::Bool(true)),
            ("false", Self::Bool(false)),
        ] {
            if Self::accept(rest, word) {
                return value;
            }
        }
        if Self::accept(rest, "[") {
            let mut items = Vec::new();
            while !Self::accept(rest, "]") {
                items.push(Self::value(rest));
                Self::accept(rest, ",");
            }
            return Self::List(items);
        }
        if Self::accept(rest, "{") {
            let mut entries = Vec::new();
            while !Self::accept(rest, "}") {
                let key = Self::value(rest).text().to_string();
                assert!(Self::accept(rest, ":"));
                entries.push((key, Self::value(rest)));
                Self::accept(rest, ",");
            }
            return Self::Object(entries);
        }
        if Self::accept(rest, "\"") {
            return Self::Text(Self::string(rest));
        }
        let len = rest
            .find(|c: char| !c.is_ascii_digit() && !"+-.eE".contains(c))
            .unwrap_or(rest.len());
        assert!(len > 0, "bad JSON at {:?}", &rest[..rest.len().min(20)]);
        *rest = &rest[len..];
        Self::Number
    }

    fn string(rest: &mut &str) -> String {
        let mut units: Vec<u16> = Vec::new();
        let mut chars = rest.chars();
        loop {
            match chars.next().expect("open string") {
                '"' => break,
                '\\' => match chars.next().expect("open escape") {
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        units.push(u16::from_str_radix(&hex, 16).unwrap());
                    }
                    'n' => units.push(10),
                    't' => units.push(9),
                    'r' => units.push(13),
                    'f' => units.push(12),
                    'b' => units.push(8),
                    other => units.push(other as u16),
                },
                other => units.extend(other.encode_utf16(&mut [0; 2]).iter()),
            }
        }
        *rest = chars.as_str();
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(LONE_SURROGATE))
            .collect()
    }
}

#[test]
fn tree_construction() {
    for folder in folders() {
        let mut score = Score::default();
        for (file, text) in files(&folder.join("tree-construction"), "dat") {
            for test in tree_tests(&text) {
                let modes: &[bool] = match test.scripting {
                    Some(true) => &[true],
                    Some(false) => &[false],
                    None => &[false, true],
                };
                if file.starts_with("scripted_") {
                    // These only pass in a browser that runs their scripts.
                    score.skipped += modes.len();
                    continue;
                }
                for scripting in modes {
                    let found = test.run(*scripting);
                    score.check(&file, &test.data, &test.document, &found);
                }
            }
        }
        score.finish("tree construction", &folder);
    }
}

#[derive(Default)]
struct TreeTest {
    data: String,
    context: Option<String>,
    scripting: Option<bool>,
    document: String,
}

impl TreeTest {
    fn run(&self, scripting: bool) -> String {
        let mut out = String::new();
        let Some(context) = &self.context else {
            let doc = parse_with_scripting(&self.data, scripting);
            dump(&doc, doc.root(), 0, &mut out);
            return out.trim_end().into();
        };
        let (namespace, name) = match context.split_once(' ') {
            Some(("svg", name)) => (Namespace::Svg, name),
            Some(("math", name)) => (Namespace::MathMl, name),
            _ => (Namespace::Html, &**context),
        };
        let mut element = Element::new(name, Vec::new());
        element.namespace = namespace;
        let mut doc = Document::new();
        let context = doc.create_element(element);
        let fragment = parse_fragment(&mut doc, context, &self.data, scripting);
        dump(&doc, fragment, 0, &mut out);
        out.trim_end().into()
    }
}

fn tree_tests(text: &str) -> Vec<TreeTest> {
    let mut tests: Vec<TreeTest> = Vec::new();
    let mut section = "";
    // Data can contain "\r", so only "\n" separates lines.
    for line in text.split('\n') {
        // Inside a document, text can look like a section name.
        match line {
            "#data" => {
                tests.push(TreeTest::default());
                section = line;
                continue;
            }
            "#description" | "#errors" | "#new-errors" | "#document-fragment" | "#document" => {
                section = line;
                continue;
            }
            "#script-on" | "#script-off" => {
                tests.last_mut().unwrap().scripting = Some(line == "#script-on");
                continue;
            }
            _ => {}
        }
        let Some(test) = tests.last_mut() else {
            continue;
        };
        match section {
            "#data" => {
                test.data.push_str(line);
                test.data.push('\n');
            }
            "#document-fragment" => test.context = Some(line.into()),
            "#document" => {
                test.document.push_str(line);
                test.document.push('\n');
            }
            _ => {}
        }
    }
    for test in &mut tests {
        test.data.pop();
        test.document.truncate(test.document.trim_end().len());
    }
    tests
}

/// Prints a tree in the format of the tests.
fn dump(doc: &Document, parent: NodeId, depth: usize, out: &mut String) {
    let indent = " ".repeat(2 * depth);
    for id in doc.children(parent) {
        write!(out, "| {indent}").unwrap();
        match doc.kind(id) {
            NodeKind::Document | NodeKind::Fragment => unreachable!("never a child"),
            NodeKind::Text(text) => writeln!(out, "\"{text}\"").unwrap(),
            NodeKind::Comment(text) => writeln!(out, "<!-- {text} -->").unwrap(),
            NodeKind::ProcessingInstruction { target, data } => {
                writeln!(out, "<?{target} {data}?>").unwrap();
            }
            NodeKind::Doctype(doctype) => {
                write!(out, "<!DOCTYPE {}", doctype.name).unwrap();
                if !doctype.public_id.is_empty() || !doctype.system_id.is_empty() {
                    let (public, system) = (&doctype.public_id, &doctype.system_id);
                    write!(out, " \"{public}\" \"{system}\"").unwrap();
                }
                writeln!(out, ">").unwrap();
            }
            NodeKind::Element(element) => {
                let prefix = match element.namespace {
                    Namespace::Html => "",
                    Namespace::Svg => "svg ",
                    Namespace::MathMl => "math ",
                };
                writeln!(out, "<{prefix}{}>", element.name).unwrap();
                let mut attrs: Vec<_> = element
                    .attrs
                    .iter()
                    .map(|(name, value)| (attribute_name(name), value))
                    .collect();
                attrs.sort();
                for (name, value) in attrs {
                    writeln!(out, "| {indent}  {name}=\"{value}\"").unwrap();
                }
                if let Some(contents) = doc.template_contents(id) {
                    writeln!(out, "| {indent}  content").unwrap();
                    dump(doc, contents, depth + 2, out);
                }
                dump(doc, id, depth + 1, out);
            }
        }
    }
}

fn attribute_name(name: &Name) -> String {
    let local = name.split_once(':').map_or(&**name, |(_, local)| local);
    match name.namespace() {
        None => name.to_string(),
        Some(AttrNamespace::XLink) => format!("xlink {local}"),
        Some(AttrNamespace::Xml) => format!("xml {local}"),
        Some(AttrNamespace::Xmlns) => format!("xmlns {local}"),
    }
}
