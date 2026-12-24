//! Sites: the unit that cookies, cache and connections are separated by.

use std::fmt;
use url::{Host, Url};

/// A scheme and a registrable domain, like `https://example.co.uk`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Site(Box<str>);

impl Site {
    pub fn of(url: &Url) -> Self {
        let host = url.host_str().unwrap_or("");
        let domain = match url.host() {
            Some(Host::Domain(name)) => registrable(name).unwrap_or(name),
            _ => host,
        };
        Self(format!("{}://{domain}", url.scheme()).into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// For stored data that was made with [`Site::as_str`].
    pub fn from_stored(text: &str) -> Self {
        Self(text.into())
    }
}

impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `a.b.co.uk` gives `b.co.uk`. A public suffix itself gives nothing.
pub fn registrable(host: &str) -> Option<&str> {
    psl::domain_str(host)
}

pub(crate) fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

/// The `Origin` form of an address: no path, no credentials.
pub(crate) fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_sites() {
        let check = |url, want| assert_eq!(Site::of(&Url::parse(url).unwrap()).as_str(), want);
        check("https://www.example.com:8443/x", "https://example.com");
        check("http://a.b.example.co.uk/", "http://example.co.uk");
        check("https://me.github.io/", "https://me.github.io");
        check("https://github.io/", "https://github.io");
        check("http://127.0.0.1:80/", "http://127.0.0.1");
        check("http://[::1]/", "http://[::1]");
        check("http://localhost/", "http://localhost");
    }
}
