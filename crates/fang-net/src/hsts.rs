//! HTTP Strict Transport Security, RFC 6797: sites that say that they always have a secure
//! connection are never asked without one again.

use std::sync::{Mutex, MutexGuard, PoisonError};
use url::{Host, Url};

const MAX_HOSTS: usize = 2000;
/// Two years. More than this only keeps old things.
const MAX_AGE: u64 = 2 * 365 * 24 * 60 * 60;
/// Honest lines are much shorter.
const MAX_LINE: usize = 1024;

/// A host and what it said. All fields are plain values, so a store can write them to disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecureHost {
    pub host: String,
    pub subdomains: bool,
    /// Seconds since 1970.
    pub expires: u64,
    /// When it was said for the first time.
    pub created: u64,
}

/// The hosts of one profile, in memory. The newest is last.
#[derive(Default)]
pub struct Hsts(Mutex<Vec<SecureHost>>);

impl Hsts {
    fn hosts(&self) -> MutexGuard<'_, Vec<SecureHost>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn export(&self) -> Vec<SecureHost> {
        self.hosts().clone()
    }

    pub fn import(&self, hosts: impl IntoIterator<Item = SecureHost>) {
        for host in hosts {
            self.insert(host);
        }
    }

    pub fn clear(&self) {
        *self.hosts() = Vec::new();
    }

    /// Forgets a domain and everything below it.
    pub fn clear_domain(&self, domain: &str) {
        self.hosts().retain(|known| !is_below(&known.host, domain));
    }

    fn insert(&self, new: SecureHost) {
        let mut hosts = self.hosts();
        hosts.retain(|known| known.host != new.host);
        if hosts.len() >= MAX_HOSTS {
            hosts.remove(0);
        }
        hosts.push(new);
    }

    /// Handles the header of an answer. Only a secure connection can say this, because
    /// otherwise anybody on the way could.
    pub(crate) fn store(&self, url: &Url, line: &str, now: u64) {
        let (Some(Host::Domain(host)), "https") = (url.host(), url.scheme()) else {
            return;
        };
        let host = host.trim_end_matches('.');
        let Some((age, subdomains)) = parse(line).filter(|_| !host.is_empty()) else {
            return;
        };
        if age == 0 {
            self.hosts().retain(|known| known.host != host);
            return;
        }
        let hosts = self.hosts();
        let old = hosts.iter().find(|known| known.host == host);
        let created = old.map_or(now, |known| known.created);
        drop(hosts);
        self.insert(SecureHost {
            host: host.to_owned(),
            subdomains,
            expires: now + age.min(MAX_AGE),
            created,
        });
    }

    /// The secure address, if the host of this one asked for it.
    pub(crate) fn upgrade(&self, url: &Url, now: u64) -> Option<Url> {
        let (Host::Domain(host), "http") = (url.host()?, url.scheme()) else {
            return None;
        };
        let host = host.trim_end_matches('.');
        let known = self.hosts().iter().any(|known| {
            known.expires > now
                && (known.host == host || known.subdomains && is_below(host, &known.host))
        });
        let mut url = url.clone();
        (known && url.set_scheme("https").is_ok()).then_some(url)
    }
}

/// Also true for the domain itself.
fn is_below(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// `max-age` and whether subdomains are meant too. Nothing if the line is not valid.
fn parse(line: &str) -> Option<(u64, bool)> {
    if line.len() > MAX_LINE {
        return None;
    }
    let (mut age, mut subdomains) = (None, false);
    for part in line.split(';') {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        match name.trim().to_ascii_lowercase().as_str() {
            "max-age" if age.is_some() => return None,
            "max-age" => {
                let digits = value.trim().trim_matches('"');
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                // Too many digits mean "for a very long time".
                age = Some(digits.parse().unwrap_or(u64::MAX));
            }
            "includesubdomains" => subdomains = true,
            _ => {}
        }
    }
    Some((age?, subdomains))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn reads_the_header() {
        assert_eq!(parse("max-age=31536000"), Some((31_536_000, false)));
        let all = "Max-Age=\"5\" ; includeSubDomains; preload";
        assert_eq!(parse(all), Some((5, true)));
        assert_eq!(
            parse("max-age=99999999999999999999999").unwrap().0,
            u64::MAX
        );
        for bad in [
            "",
            "max-age",
            "max-age=-1",
            "max-age=1; max-age=2",
            "includeSubDomains",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse(&format!("max-age=1;{}", "x".repeat(2000))), None);
    }

    #[test]
    fn remembers_only_what_secure_hosts_say() {
        let hsts = Hsts::default();
        let secure = |text: &str, now| hsts.upgrade(&url(text), now).map(String::from);
        hsts.store(&url("http://a.test/"), "max-age=100", 0);
        hsts.store(&url("https://127.0.0.1/"), "max-age=100", 0);
        assert_eq!(hsts.export(), []);
        hsts.store(&url("https://a.test/"), "max-age=100", 0);
        assert_eq!(
            secure("http://a.test/x", 99).as_deref(),
            Some("https://a.test/x")
        );
        assert_eq!(
            secure("http://a.test./", 99).as_deref(),
            Some("https://a.test./")
        );
        assert_eq!(secure("http://a.test/", 100), None);
        assert_eq!(secure("http://b.a.test/", 0), None);
        hsts.store(
            &url("https://a.test/"),
            "max-age=100; includeSubDomains",
            50,
        );
        assert_eq!(hsts.export()[0].created, 0);
        assert!(secure("http://b.a.test/", 120).is_some());
        assert_eq!(secure("http://ba.test/", 120), None);
        hsts.store(&url("https://a.test/"), "max-age=0", 60);
        assert_eq!(hsts.export(), []);
    }

    #[test]
    fn has_a_limit() {
        let hsts = Hsts::default();
        for i in 0..MAX_HOSTS + 5 {
            hsts.store(&url(&format!("https://h{i}.test/")), "max-age=9", 0);
        }
        assert_eq!(hsts.export().len(), MAX_HOSTS);
        assert!(hsts.upgrade(&url("http://h0.test/"), 1).is_none());
        hsts.clear_domain("h9.test");
        assert_eq!(hsts.export().len(), MAX_HOSTS - 1);
    }
}
