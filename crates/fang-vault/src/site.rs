//! Which site a password belongs to, and where it may go.

use std::fmt;
use url::{Host, Url};

/// The origin of a page: scheme, host and port. Only the browser makes it, from the address
/// that it has loaded itself.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site(Url);

impl Site {
    /// `None` for everything that is not a page from the web.
    pub fn of(url: &Url) -> Option<Self> {
        if !matches!(url.scheme(), "http" | "https") || url.host_str()?.is_empty() {
            return None;
        }
        Url::parse(&url.origin().ascii_serialization())
            .ok()
            .map(Self)
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::of(&Url::parse(text).ok()?)
    }

    pub fn is_secure(&self) -> bool {
        self.0.scheme() == "https"
    }

    pub fn host(&self) -> &str {
        self.0.host_str().unwrap_or("")
    }

    /// The address of the start page.
    pub fn address(&self) -> &str {
        self.0.as_str()
    }

    /// `example.com` of `login.example.com`. Numbers and names without a dot stay whole.
    fn domain(&self) -> &str {
        match self.0.host() {
            Some(Host::Domain(name)) => psl::domain_str(name).unwrap_or(name),
            _ => self.host(),
        }
    }

    /// Whether a password of this site may be offered on `other` after an extra click: another
    /// part of the same domain, and never from https to http.
    pub fn is_related(&self, other: &Self) -> bool {
        self != other && self.domain() == other.domain() && (other.is_secure() || !self.is_secure())
    }
}

/// Like `https://example.com`, with the port if it is a special one.
impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.0.as_str().trim_end_matches('/'))
    }
}

/// Where somebody has a password is private too.
impl fmt::Debug for Site {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Site")
    }
}
