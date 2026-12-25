//! Suggestions from the search engine. They are off until the person turns them on, because the
//! engine then sees what is typed.

use super::{App, Event};
use crate::loader::Loader;
use crate::tabs::typed_address;
use fang_net::{Cancel, Url};
use std::time::{Duration, Instant};

/// A pause in typing after which the engine is asked, so that it does not see every letter.
const PAUSE: Duration = Duration::from_millis(200);
const MAX: usize = 4;
/// Nobody types a longer search. It is rather something that was pasted by mistake.
const LONGEST: usize = 100;

#[derive(Default)]
pub struct Phrases {
    ask_at: Option<Instant>,
    asked: Option<Asked>,
    found: Vec<String>,
}

/// A question that ends when it is dropped.
struct Asked(Cancel);

impl Drop for Asked {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl Phrases {
    pub fn found(&self) -> &[String] {
        &self.found
    }
}

impl super::omnibox::Omnibox {
    pub fn ask_at(&self) -> Option<Instant> {
        self.phrases.ask_at
    }
}

/// Whether text may go to a search engine. Addresses are nobody's business, not even when they
/// are only half typed.
fn may_send(text: &str) -> bool {
    let is_part = |word: &str| {
        word.contains("://") || word.contains('@') || word.to_lowercase().starts_with("www.")
    };
    let one_word = !text.contains(char::is_whitespace);
    !text.is_empty()
        && text.len() <= LONGEST
        && !text.split_whitespace().any(is_part)
        && !(one_word && text.contains(['.', ':', '/', '\\', '!']))
        && typed_address(text).is_none()
}

/// Reads `["words", ["suggestion", ...], ...]`.
fn read(answer: &[u8], typed: &str) -> Vec<String> {
    let answer: serde_json::Value = serde_json::from_slice(answer).unwrap_or_default();
    let list = answer.get(1).and_then(|list| list.as_array());
    let texts = list.into_iter().flatten().filter_map(|text| text.as_str());
    let texts = texts.map(|text| {
        let clean = text.chars().filter(|char| !char.is_control());
        clean.take(LONGEST).collect::<String>().trim().to_owned()
    });
    let texts = texts.filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case(typed));
    texts.take(MAX).collect()
}

impl App {
    /// The text in the address bar changed: stops the last question and maybe plans another.
    pub fn plan_phrases(&mut self) {
        let typed = self.omnibox.typed().trim().to_lowercase();
        let wanted = self.phrase_question().is_some();
        let phrases = &mut self.omnibox.phrases;
        phrases.asked = None;
        phrases.ask_at = wanted.then(|| Instant::now() + PAUSE);
        // Those that still fit stay until better ones arrive.
        let fits = |text: &String| wanted && text.to_lowercase().starts_with(&typed);
        phrases.found.retain(fits);
    }

    /// Where to ask, and for what. `None` if nothing may be sent.
    fn phrase_question(&self) -> Option<(Url, String)> {
        let wanted = if self.private {
            self.settings.suggest_private
        } else {
            self.settings.suggest_search && !self.temporary
        };
        if !wanted {
            return None;
        }
        let typed = self.omnibox.typed().trim();
        let (engine, words) = match &self.omnibox.engine {
            Some(engine) => (engine, typed),
            None => self.engines.pick(typed),
        };
        // `!w fang` is a command for Brave Search and nothing to complete.
        if !may_send(words) || words.starts_with('!') {
            return None;
        }
        let url = Url::parse(&engine.suggestions(words)?).ok()?;
        Some((url, words.to_owned()))
    }

    /// The pause is over.
    pub fn ask_engine(&mut self) {
        self.omnibox.phrases.ask_at = None;
        if !self.suggestions_shown() {
            return;
        }
        let Some((url, words)) = self.phrase_question() else {
            return;
        };
        let cancel = Cancel::new();
        self.omnibox.phrases.asked = Some(Asked(cancel.clone()));
        let send = self.send.clone();
        std::thread::spawn(move || {
            let answer = Loader::shared().phrases(url, &cancel);
            let found = answer.map_or(Vec::new(), |answer| read(&answer, &words));
            send(Event::Answer(Box::new(move |app| {
                if !cancel.is_cancelled() {
                    app.omnibox.phrases.found = found;
                    app.rebuild();
                }
            })));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_no_addresses() {
        for text in ["hava", "hava durumu", "a.b nedir", "c++", "3 / 4"] {
            assert!(may_send(text), "{text}");
        }
        for text in [
            "",
            "ornek.test",
            "ornek.",
            "https:",
            "https://a",
            "a b://c",
            "www.a b",
            "ben@a.test",
            "ben@a.test parola",
            "localhost:80",
            "c:\\a",
            "10.0.0.1",
            "fang://history",
            "yol/x",
        ] {
            assert!(!may_send(text), "{text}");
        }
        assert!(!may_send(&"a ".repeat(60)));
    }

    #[test]
    fn reads_answers() {
        let answer = r#"["a",["a","a b","","x\u0000y",7,"c","d","e"],[],{"k":1}]"#;
        assert_eq!(read(answer.as_bytes(), "A"), ["a b", "xy", "c", "d"]);
        for broken in ["", "<html>", "{}", "[]", "[1,2]", "[[],{}]"] {
            assert!(read(broken.as_bytes(), "a").is_empty());
        }
    }
}
