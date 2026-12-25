//! What scripts may ask other sites for, and how much they learn from the answer.
//!
//! These are the rules of the Fetch standard. They are kept here, at the lowest place, so that
//! nothing above can pass on more of an answer than the page may have.

use crate::error::{Error, Result};
use crate::http::{self, Headers};
use crate::request::Request;
use crate::site::Site;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How far the answer may come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Only from the page itself.
    SameOrigin,
    /// From everywhere, but the page learns nothing about it.
    NoCors,
    /// From those who allow it.
    Cors,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credentials {
    Omit,
    SameOrigin,
    Include,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirects {
    Follow,
    Refuse,
    /// The page wants to know that there was one, but not where it leads.
    Manual,
}

/// What a script asked for. A request with this also decides about its cookies itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    pub mode: Mode,
    pub credentials: Credentials,
    pub redirects: Redirects,
}

/// How much of an answer there is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Basic,
    /// From another origin that allows it, with the headers that it shares.
    Shared,
    /// From another origin that was not asked. There is no status, no header and no body.
    Opaque,
    /// A redirect that was not followed. It is as empty as `Opaque`.
    Moved,
}

/// The longest time that a permission is remembered, and the time if the server says nothing.
const MAX_AGE: u64 = 2 * 60 * 60;
const AGE: u64 = 5;
const MAX_PERMITS: usize = 100;

/// Another origin allowed this kind of request.
struct Permit {
    top: Site,
    origin: String,
    url: String,
    credentials: bool,
    method: String,
    headers: Vec<String>,
    until: Instant,
}

/// Permissions of other origins, so that they are not asked before every request.
#[derive(Default)]
pub(crate) struct Permits(Mutex<Vec<Permit>>);

impl Permits {
    fn all(&self) -> std::sync::MutexGuard<'_, Vec<Permit>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn has(&self, request: &Request, origin: &str, headers: &[String]) -> bool {
        let mut all = self.all();
        let now = Instant::now();
        all.retain(|permit| permit.until > now);
        let top = request.top_site();
        all.iter().any(|permit| {
            permit.url == request.url.as_str()
                && permit.top == top
                && permit.origin == origin
                && permit.credentials == request.credentials
                && permit.method == request.method
                && headers.iter().all(|name| permit.headers.contains(name))
        })
    }

    pub fn add(&self, request: &Request, origin: &str, headers: Vec<String>, answer: &Headers) {
        let age = http::header(answer, "access-control-max-age");
        let age = age.and_then(|age| age.trim().parse().ok()).unwrap_or(AGE);
        let mut all = self.all();
        if all.len() == MAX_PERMITS {
            all.remove(0);
        }
        all.push(Permit {
            top: request.top_site(),
            origin: origin.into(),
            url: request.url.as_str().into(),
            credentials: request.credentials,
            method: request.method.clone(),
            headers,
            until: Instant::now() + Duration::from_secs(age.min(MAX_AGE)),
        });
    }

    pub fn clear(&self) {
        self.all().clear();
    }
}

/// The items of all headers with this name.
fn items(headers: &Headers, name: &str) -> Vec<String> {
    http::all(headers, name)
        .flat_map(|value| value.split(','))
        .map(|item| item.trim().to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

/// Whether the server lets `origin` read this answer.
pub(crate) fn shares(headers: &Headers, origin: &str, credentials: bool) -> bool {
    let mut allowed = http::all(headers, "access-control-allow-origin");
    let (Some(first), None) = (allowed.next(), allowed.next()) else {
        return false;
    };
    let first = first.trim();
    if !credentials {
        return first == "*" || first == origin;
    }
    let with = http::header(headers, "access-control-allow-credentials");
    first == origin && with.is_some_and(|with| with.trim() == "true")
}

/// Whether the answer to a question allows the request that comes after it.
pub(crate) fn permits(
    status: u16,
    answer: &Headers,
    origin: &str,
    request: &Request,
    headers: &[String],
) -> bool {
    let credentials = request.credentials;
    let methods: Vec<String> = http::all(answer, "access-control-allow-methods")
        .flat_map(|value| value.split(','))
        .map(|item| item.trim().to_owned())
        .collect();
    let names = items(answer, "access-control-allow-headers");
    let all = |list: &[String]| !credentials && list.iter().any(|item| item == "*");
    (200..300).contains(&status)
        && shares(answer, origin, credentials)
        && (is_simple_method(&request.method) || methods.contains(&request.method) || all(&methods))
        && headers
            .iter()
            .all(|name| names.contains(name) || all(&names) && name != "authorization")
}

pub(crate) fn is_simple_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "POST")
}

/// Whether every page could send this header to every site, even without scripts.
pub(crate) fn is_simple_header(name: &str, value: &str) -> bool {
    let odd = |c: char| c < ' ' && c != '\t' || "\"():<>?@[\\]{}\u{7f}".contains(c);
    let plain = |c: char| c.is_ascii_alphanumeric() || " *,-.;=".contains(c);
    value.len() <= 128
        && match name.to_ascii_lowercase().as_str() {
            "accept" => !value.contains(odd),
            "accept-language" | "content-language" => value.chars().all(plain),
            "content-type" => {
                let kind = value.split(';').next().unwrap_or("").trim();
                let known = [
                    "application/x-www-form-urlencoded",
                    "multipart/form-data",
                    "text/plain",
                ];
                !value.contains(odd) && known.iter().any(|known| kind.eq_ignore_ascii_case(known))
            }
            _ => false,
        }
}

/// The headers for which the other origin has to be asked first, sorted.
pub(crate) fn unusual_headers(headers: &Headers) -> Vec<String> {
    let odd = headers
        .iter()
        .filter(|(name, value)| !is_simple_header(name, value));
    let mut names: Vec<_> = odd.map(|(name, _)| name.to_ascii_lowercase()).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Headers that a script can never set, because servers trust in them.
pub fn is_forbidden(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("proxy-")
        || name.starts_with("sec-")
        || matches!(
            name.as_str(),
            "accept-charset"
                | "accept-encoding"
                | "access-control-request-headers"
                | "access-control-request-method"
                | "access-control-request-private-network"
                | "connection"
                | "content-length"
                | "cookie"
                | "cookie2"
                | "date"
                | "dnt"
                | "expect"
                | "host"
                | "http2-settings"
                | "keep-alive"
                | "origin"
                | "referer"
                | "set-cookie"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "via"
        )
}

/// What a page may see of the headers. Cookies are never in it.
pub(crate) fn visible(headers: &Headers, shape: Shape, credentials: bool) -> Headers {
    if matches!(shape, Shape::Opaque | Shape::Moved) {
        return Headers::new();
    }
    let exposed = items(headers, "access-control-expose-headers");
    let all = !credentials && exposed.iter().any(|name| name == "*");
    let is_seen = |name: &str| {
        let name = name.to_ascii_lowercase();
        let is_cookie = name == "set-cookie" || name == "set-cookie2";
        let is_usual = matches!(
            name.as_str(),
            "cache-control"
                | "content-language"
                | "content-length"
                | "content-type"
                | "expires"
                | "last-modified"
                | "pragma"
        );
        !is_cookie && (shape == Shape::Basic || all || is_usual || exposed.contains(&name))
    };
    let seen = headers.iter().filter(|(name, _)| is_seen(name));
    seen.cloned().collect()
}

impl Rules {
    /// Refuses what the page could not have asked for, and leaves out what it cannot say to a
    /// site that does not know about it.
    pub(crate) fn check(self, request: &mut Request) -> Result<()> {
        request.headers.retain(|(name, _)| !is_forbidden(name));
        if self.mode == Mode::NoCors {
            if !is_simple_method(&request.method) {
                return Err(Error::Refused(
                    "this needs the permission of the other site",
                ));
            }
            let headers = &mut request.headers;
            headers.retain(|(name, value)| is_simple_header(name, value));
        }
        Ok(())
    }

    /// Whether cookies go along. `crossed`: another origin takes part.
    pub(crate) fn sends_cookies(self, crossed: bool) -> bool {
        match self.credentials {
            Credentials::Omit => false,
            Credentials::SameOrigin => !crossed,
            Credentials::Include => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(list: &[(&str, &str)]) -> Headers {
        let own = |(name, value): &(&str, &str)| (name.to_string(), value.to_string());
        list.iter().map(own).collect()
    }

    #[test]
    fn needs_a_permission_for_the_right_origin() {
        let me = "https://a.test";
        let allow = "Access-Control-Allow-Origin";
        assert!(!shares(&headers(&[]), me, false));
        assert!(shares(&headers(&[(allow, "*")]), me, false));
        assert!(!shares(&headers(&[(allow, "*")]), me, true));
        assert!(shares(&headers(&[(allow, me)]), me, false));
        assert!(!shares(&headers(&[(allow, me)]), me, true));
        let cookies = ("access-control-allow-credentials", "true");
        assert!(shares(&headers(&[(allow, me), cookies]), me, true));
        assert!(!shares(&headers(&[(allow, "*"), cookies]), me, true));
        assert!(!shares(
            &headers(&[(allow, "https://a.test.evil")]),
            me,
            false
        ));
        // Two answers are none.
        assert!(!shares(&headers(&[(allow, me), (allow, me)]), me, false));
        assert!(!shares(
            &headers(&[(allow, "https://a.test, *")]),
            me,
            false
        ));
    }

    #[test]
    fn hides_headers() {
        let all = headers(&[
            ("Content-Type", "text/plain"),
            ("Set-Cookie", "secret=1"),
            ("X-One", "1"),
            ("X-Two", "2"),
            ("Access-Control-Expose-Headers", "x-one, set-cookie"),
        ]);
        let names = |shape, credentials| {
            let seen = visible(&all, shape, credentials).into_iter();
            seen.map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(names(Shape::Shared, false), ["Content-Type", "X-One"]);
        assert_eq!(names(Shape::Basic, true).len(), 4);
        assert!(!names(Shape::Basic, true).contains(&"Set-Cookie".to_owned()));
        assert!(names(Shape::Opaque, false).is_empty());
        let star = headers(&[
            ("X-One", "1"),
            ("Set-Cookie", "a"),
            ("Access-Control-Expose-Headers", "*"),
        ]);
        assert_eq!(visible(&star, Shape::Shared, false).len(), 2);
        assert_eq!(visible(&star, Shape::Shared, true).len(), 0);
    }

    #[test]
    fn knows_which_headers_every_page_could_send() {
        for (name, value, simple) in [
            ("Accept", "*/*", true),
            ("accept", "a\"b", false),
            ("Content-Type", "text/plain;charset=UTF-8", true),
            ("Content-Type", "application/json", false),
            ("Accept-Language", "tr-TR,tr;q=0.8", true),
            ("X-Requested-With", "XMLHttpRequest", false),
            ("Authorization", "x", false),
        ] {
            assert_eq!(is_simple_header(name, value), simple, "{name}: {value}");
        }
        for name in ["Cookie", "sec-fetch-site", "Origin", "Proxy-X", "HOST"] {
            assert!(is_forbidden(name), "{name}");
        }
        assert!(!is_forbidden("X-Requested-With"));
    }
}
