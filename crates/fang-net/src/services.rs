//! DNS services that a person can choose from a list. Their addresses are written down here, so
//! that nobody else has to be asked for them.

use crate::resolver::DnsService;

/// A service from the list.
pub struct KnownService {
    /// Never changes, because settings are saved with it.
    pub id: &'static str,
    pub name: &'static str,
    url: &'static str,
    addresses: &'static [&'static str],
}

impl KnownService {
    pub fn service(&self) -> DnsService {
        let addresses: Vec<_> = self.addresses.iter().flat_map(|ip| ip.parse()).collect();
        DnsService::new(self.url, &addresses).expect("the address in the list is right")
    }
}

pub const SERVICES: &[KnownService] = &[
    KnownService {
        id: "cloudflare",
        name: "Cloudflare (1.1.1.1)",
        url: "https://cloudflare-dns.com/dns-query",
        addresses: &[
            "2606:4700:4700::1111",
            "1.1.1.1",
            "1.0.0.1",
            "2606:4700:4700::1001",
        ],
    },
    KnownService {
        id: "quad9",
        name: "Quad9 (9.9.9.9)",
        url: "https://dns.quad9.net/dns-query",
        addresses: &["2620:fe::fe", "9.9.9.9", "149.112.112.112", "2620:fe::9"],
    },
    KnownService {
        id: "google",
        name: "Google (8.8.8.8)",
        url: "https://dns.google/dns-query",
        addresses: &[
            "2001:4860:4860::8888",
            "8.8.8.8",
            "8.8.4.4",
            "2001:4860:4860::8844",
        ],
    },
    KnownService {
        id: "mullvad",
        name: "Mullvad",
        url: "https://dns.mullvad.net/dns-query",
        addresses: &["2a07:e340::2", "194.242.2.2"],
    },
    KnownService {
        id: "adguard",
        name: "AdGuard",
        url: "https://dns.adguard-dns.com/dns-query",
        addresses: &[
            "2a10:50c0::ad1:ff",
            "94.140.14.14",
            "94.140.15.15",
            "2a10:50c0::ad2:ff",
        ],
    },
    KnownService {
        id: "cleanbrowsing",
        name: "CleanBrowsing Family",
        url: "https://doh.cleanbrowsing.org/doh/family-filter/",
        addresses: &["2a0d:2a00:1::", "185.228.168.168", "185.228.169.168"],
    },
    KnownService {
        id: "opendns",
        name: "OpenDNS",
        url: "https://doh.opendns.com/dns-query",
        addresses: &["2620:119:fc::2", "146.112.41.2"],
    },
];
