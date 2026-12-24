//! Changes to addresses that need no filter list.

use url::{Host, Url};

/// Parameters that only identify a person or a click.
const TRACKING: &[&str] = &[
    "__hsfp",
    "__hssc",
    "__hstc",
    "__s",
    "_hsenc",
    "_hsmi",
    "_kx",
    "_openstat",
    "dclid",
    "epik",
    "fbclid",
    "gad_campaignid",
    "gad_source",
    "gbraid",
    "gclid",
    "gclsrc",
    "hsctatracking",
    "igsh",
    "igshid",
    "irclickid",
    "li_fat_id",
    "mc_cid",
    "mc_eid",
    "mkt_tok",
    "ml_subscriber",
    "ml_subscriber_hash",
    "msclkid",
    "oly_anon_id",
    "oly_enc_id",
    "rb_clickid",
    "s_cid",
    "sccid",
    "srsltid",
    "ttclid",
    "twclid",
    "vero_conv",
    "vero_id",
    "wbraid",
    "wickedid",
    "yclid",
    "ysclid",
];

/// Removes tracking parameters. Gives nothing if there are none. All other parts stay
/// exactly as they are, because some sites sign their addresses.
pub fn strip_tracking(url: &Url) -> Option<Url> {
    let query = url.query()?;
    let is_tracking = |part: &str| {
        let name = part.split('=').next().unwrap_or("").to_ascii_lowercase();
        name.starts_with("utm_") || TRACKING.contains(&name.as_str())
    };
    if !query.split('&').any(is_tracking) {
        return None;
    }
    let rest: Vec<_> = query.split('&').filter(|part| !is_tracking(part)).collect();
    let mut clean = url.clone();
    clean.set_query((!rest.is_empty()).then(|| rest.join("&")).as_deref());
    Some(clean)
}

/// What another site may learn about the page `from`: its origin at most, and nothing if
/// the connection is not secure any more.
pub fn trim_referrer(from: &Url, to: &Url) -> Option<Url> {
    if !matches!(from.scheme(), "http" | "https")
        || (from.scheme() == "https" && to.scheme() != "https")
    {
        return None;
    }
    let mut from = from.clone();
    from.set_fragment(None);
    from.set_username("").ok()?;
    from.set_password(None).ok()?;
    if from.origin() != to.origin() {
        from.set_path("/");
        from.set_query(None);
    }
    Some(from)
}

/// Whether an address belongs to this computer or the network at home, where nobody can get a
/// certificate.
pub fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(host)) => {
            let host = host.trim_end_matches('.');
            !host.contains('.')
                || [".localhost", ".local", ".internal", ".home.arpa", ".onion"]
                    .iter()
                    .any(|end| host.ends_with(end))
        }
        Some(Host::Ipv4(ip)) => is_local_v4(ip),
        Some(Host::Ipv6(ip)) => match ip.to_ipv4_mapped() {
            Some(ip) => is_local_v4(ip),
            None => {
                ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local()
            }
        },
        None => true,
    }
}

fn is_local_v4(ip: std::net::Ipv4Addr) -> bool {
    // Networks of providers and virtual ones, which `std` does not tell yet.
    let [first, second, ..] = ip.octets();
    let shared = first == 100 && second & 0xc0 == 64;
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified() || shared
}

/// The same address over https. Gives nothing for local addresses and numbers, where nobody
/// can get a certificate, and for unusual ports, where https would need another port.
pub fn upgrade(url: &Url) -> Option<Url> {
    if !matches!(url.host(), Some(Host::Domain(_))) || is_local(url) || url.port().is_some() {
        return None;
    }
    let secure = match url.scheme() {
        "http" => "https",
        "ws" => "wss",
        _ => return None,
    };
    let mut url = url.clone();
    url.set_scheme(secure).ok()?;
    Some(url)
}

/// Pages that only count a click and send people on: host, start of the path, and the
/// parameters that can hold the target. A host also stands for its subdomains.
const BOUNCERS: &[(&str, &str, &[&str])] = &[
    ("anrdoezrs.net", "/", &["url"]),
    ("awin1.com", "/cread.php", &["ued", "p"]),
    ("away.vk.com", "/away.php", &["to"]),
    ("click.linksynergy.com", "/", &["murl"]),
    ("dpbolvw.net", "/", &["url"]),
    ("duckduckgo.com", "/l/", &["uddg"]),
    ("exit.sc", "/", &["url"]),
    ("go.redirectingat.com", "/", &["url"]),
    ("go.skimresources.com", "/", &["url"]),
    ("jdoqocy.com", "/", &["url"]),
    ("kqzyfj.com", "/", &["url"]),
    ("l.facebook.com", "/l.php", &["u"]),
    ("l.instagram.com", "/", &["u"]),
    ("l.messenger.com", "/l.php", &["u"]),
    ("l.threads.net", "/", &["u"]),
    ("lm.facebook.com", "/l.php", &["u"]),
    ("medium.com", "/r/", &["url"]),
    ("out.reddit.com", "/", &["url"]),
    ("redirect.viglink.com", "/", &["u"]),
    ("shareasale.com", "/r.cfm", &["urllink"]),
    ("slack-redir.net", "/link", &["url"]),
    ("steamcommunity.com", "/linkfilter/", &["u", "url"]),
    ("t.umblr.com", "/redirect", &["z"]),
    ("tkqlhce.com", "/", &["url"]),
    ("vk.com", "/away.php", &["to"]),
    ("www.google.com", "/url", &["q", "url"]),
    ("www.linkedin.com", "/redir/redirect", &["url"]),
    ("www.tiktok.com", "/link/v2", &["target"]),
    ("www.youtube.com", "/redirect", &["q"]),
];

/// Finds the real target of a redirect page. Gives nothing if this is not one.
pub fn debounce(url: &Url) -> Option<Url> {
    let mut found: Option<Url> = None;
    // Trackers are sometimes chained.
    for _ in 0..5 {
        match debounce_once(found.as_ref().unwrap_or(url)) {
            Some(next) => found = Some(next),
            None => break,
        }
    }
    found
}

fn debounce_once(url: &Url) -> Option<Url> {
    let host = url.host_str()?;
    let (.., names) = BOUNCERS.iter().find(|(bouncer, path, _)| {
        let same = host
            .strip_suffix(bouncer)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
        same && url.path().starts_with(path)
    })?;
    names.iter().find_map(|name| {
        let (_, target) = url.query_pairs().find(|(key, _)| key == name)?;
        let target = Url::parse(&target).ok()?;
        // Only what the redirect page itself could do: open another place on the web.
        let useful = matches!(target.scheme(), "http" | "https")
            && matches!(target.host(), Some(Host::Domain(host)) if host.contains('.'))
            && target.username().is_empty()
            && target.password().is_none();
        useful.then_some(target)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn strips_only_tracking() {
        let strip = |text| strip_tracking(&url(text)).map(String::from);
        let check = |text, want: &str| assert_eq!(strip(text).as_deref(), Some(want));
        check(
            "https://a.test/?a=1&utm_source=x&UTM_Medium=y&b=%20+&fbclid=1#f",
            "https://a.test/?a=1&b=%20+#f",
        );
        check("https://a.test/x?gclid=1", "https://a.test/x");
        for same in [
            "https://a.test/",
            "https://a.test/?utm=1&q=fbclid&&",
            "https://a.test/?",
        ] {
            assert_eq!(strip(same), None);
        }
    }

    #[test]
    fn trims_referrers() {
        let from = url("https://u:p@a.test/x?q#f");
        let trim = |to| trim_referrer(&from, &url(to)).map(String::from);
        assert_eq!(
            trim("https://a.test/").as_deref(),
            Some("https://a.test/x?q")
        );
        assert_eq!(
            trim("https://b.a.test/").as_deref(),
            Some("https://a.test/")
        );
        assert_eq!(trim("http://a.test/"), None);
        assert_eq!(trim_referrer(&url("file:///C:/x"), &from), None);
    }

    #[test]
    fn upgrades_public_hosts() {
        let check = |text| upgrade(&url(text)).map(String::from);
        assert_eq!(
            check("http://a.test/x?y"),
            Some("https://a.test/x?y".into())
        );
        assert_eq!(check("ws://a.test/"), Some("wss://a.test/".into()));
        for text in [
            "https://a.test/",
            "http://localhost/",
            "http://router/",
            "http://printer.local/",
            "http://192.168.1.1/",
            "http://[::1]/",
            "http://a.test:8080/",
        ] {
            assert_eq!(check(text), None, "{text}");
        }
    }

    #[test]
    fn knows_local_addresses() {
        for local in [
            "localhost",
            "router",
            "a.local.",
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "169.254.1.1",
            "[::1]",
            "[fd00::1]",
            "[fe80::1]",
            "[::ffff:10.0.0.1]",
        ] {
            assert!(is_local(&url(&format!("http://{local}/"))), "{local}");
        }
        for public in ["a.test", "8.8.8.8", "[2001:db8::1]", "[::ffff:8.8.8.8]"] {
            assert!(!is_local(&url(&format!("http://{public}/"))), "{public}");
        }
    }

    #[test]
    fn finds_real_targets() {
        let check = |text| debounce(&url(text)).map(String::from);
        let want = Some("https://a.test/?x=1&y".to_owned());
        assert_eq!(
            check("https://l.facebook.com/l.php?u=https%3A%2F%2Fa.test%2F%3Fx%3D1%26y&h=z"),
            want
        );
        let chain = "https://www.google.com/url?q=https%3A%2F%2Fout.reddit.com%2F%3Furl%3D\
            https%253A%252F%252Fa.test%252F%253Fx%253D1%2526y";
        assert_eq!(check(chain), want);
        for text in [
            "https://l.facebook.com/l.php?u=javascript:alert(1)",
            "https://l.facebook.com/l.php?u=file:///C:/x",
            "https://l.facebook.com/l.php?u=http://192.168.1.1/",
            "https://l.facebook.com/l.php?u=https://good.test@evil.test/",
            "https://l.facebook.com/l.php?u=/local",
            "https://l.facebook.com/other?u=https://a.test/",
            "https://evil-facebook.com/l.php?u=https://a.test/",
            "https://a.test/?url=https://b.test/",
        ] {
            assert_eq!(check(text), None, "{text}");
        }
    }
}
