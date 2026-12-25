//! Loads things from the web: connections, TLS, redirects and limits.

mod cache;
mod certificate;
mod client;
mod cookie;
mod cors;
mod date;
mod disk;
mod dns;
mod error;
mod h2;
mod hpack;
mod hsts;
mod http;
mod pool;
mod proxy;
mod request;
mod resolver;
mod route;
mod services;
mod site;
mod stream;
#[cfg(test)]
mod tests;

pub use cache::CacheMode;
pub use certificate::Certificate;
pub use client::{Client, Config, Guard, Partial, Receiver, Response, USER_AGENT, Verdict};
pub use cookie::{Cookie, CookieJar, CookiePolicy, SameSite};
pub use cors::{Credentials, Mode, Redirects, Rules, Shape, is_forbidden};
pub use error::{CertificateProblem, Error, ProxyProblem, Result};
pub use hsts::{Hsts, SecureHost};
pub use http::strong_validator;
pub use pool::PoolLimits;
pub use proxy::{Exceptions, Proxy, ProxyKind, ProxyServer};
pub use request::{Cancel, Kind, Request};
pub use resolver::{Dns, DnsService};
pub use route::Network;
pub use services::{KnownService, SERVICES};
pub use site::{Site, registrable};
pub use url::Url;

/// Turns what a person types into an address: `example.com` becomes `https://example.com/`.
pub fn parse_address(text: &str) -> std::result::Result<Url, url::ParseError> {
    let text = text.trim();
    match Url::parse(text) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Ok(url),
        _ => Url::parse(&format!("https://{text}")),
    }
}

/// Loads `url` with GET, without cookies or cache. For anything more use a [`Client`].
pub fn get(url: &Url) -> Result<Response> {
    static CLIENT: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    let mut request = Request::page(url.clone());
    request.credentials = false;
    request.cache = CacheMode::Off;
    CLIENT.get_or_init(Client::default).send(&request)
}
