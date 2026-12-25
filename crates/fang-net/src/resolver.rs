//! Finds the addresses of a name: through Windows, or with DNS over HTTPS (RFC 8484).

use crate::cache::CacheMode;
use crate::client::{Client, Config, Guard, Verdict};
use crate::dns::{self, Answer};
use crate::error::{Error, Result};
use crate::pool::PoolLimits;
use crate::proxy::base64;
use crate::request::{Cancel, Kind, Request};
use crate::route::Route;
use crate::site::Site;
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};
use url::Url;

/// How long the service may take, before Windows is asked or the lookup fails.
const PATIENCE: Duration = Duration::from_secs(3);
const STRICT_PATIENCE: Duration = Duration::from_secs(10);
/// A service that did not answer is left alone for this long, if Windows can be asked.
const PAUSE: Duration = Duration::from_secs(60);
/// The IPv4 addresses are known. This much longer is waited for those of IPv6.
const IPV6_PATIENCE: Duration = Duration::from_millis(100);
const MAX_ADDRESSES: usize = 16;
const MAX_ANSWER: u64 = 64 * 1024;
/// Names that are remembered, and for how many seconds at least and at most.
const MAX_CACHE: usize = 512;
const MIN_TIME: u32 = 30;
const MAX_TIME: u32 = 3600;
/// Names that did not exist can come into being.
const MISSING_TIME: u32 = 30;
const MAX_PUBLIC: usize = 4096;
const MAX_HOSTS_FILE: u64 = 8 * 1024 * 1024;

/// Who is asked for addresses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Dns {
    /// Windows, with the settings that it has.
    #[default]
    Windows,
    /// This service, or Windows if the service does not answer.
    Automatic(DnsService),
    /// Only this service.
    Strict(DnsService),
}

/// A DNS service that is reached over HTTPS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsService {
    url: Url,
    /// Where it is. Without any, Windows is asked for this one name.
    addresses: Vec<IpAddr>,
}

impl DnsService {
    /// `None` if this is no `https` address. The ending `{?dns}` that many services write
    /// behind their address is fine.
    pub fn new(address: &str, addresses: &[IpAddr]) -> Option<Self> {
        let address = address.trim();
        let url = Url::parse(address.strip_suffix("{?dns}").unwrap_or(address)).ok()?;
        let plain = url.username().is_empty() && url.password().is_none();
        let good = url.scheme() == "https" && plain && url.host().is_some();
        (good && !url.as_str().contains(['{', '}']) && !url.as_str().contains("%7B")).then(|| {
            Self {
                url,
                addresses: addresses.to_vec(),
            }
        })
    }

    #[cfg(test)]
    pub fn insecure(url: Url) -> Self {
        let addresses = Vec::new();
        Self { url, addresses }
    }
}

/// What to look up, and for whom.
pub(crate) struct Question<'a> {
    pub name: &'a str,
    /// Answers are kept apart by this site. A server could otherwise give everybody another
    /// address, and recognise them by it on other sites.
    pub top: &'a Site,
    pub wants: Wants,
    pub cancel: &'a Cancel,
    pub deadline: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wants {
    /// A page that a person opens.
    Page,
    /// Something that a page needs.
    Part,
    /// The proxy from the settings. It can be anywhere.
    Proxy,
}

pub(crate) struct Resolver {
    dns: Dns,
    /// Asks the service.
    client: Option<Client>,
    cache: Mutex<HashMap<(Site, String), Entry>>,
    /// The service failed. It is asked again after this time.
    paused: Mutex<Option<Instant>>,
    hosts_file: Option<PathBuf>,
    /// Asked for everything that the service does not know.
    windows: fn(&str) -> Vec<IpAddr>,
}

struct Entry {
    until: Instant,
    /// Empty if there is no such name.
    addresses: Vec<IpAddr>,
}

/// Lets the client for the service talk to nobody else, for example after a redirect.
struct OnlyService(Url);

impl Guard for OnlyService {
    fn check(&self, request: &Request) -> Verdict {
        let mut url = request.url.clone();
        url.set_query(self.0.query());
        match url == self.0 {
            true => Verdict::Allow,
            false => Verdict::Block,
        }
    }
}

impl Resolver {
    pub fn new(dns: Dns) -> Self {
        let client = match &dns {
            Dns::Windows => None,
            Dns::Automatic(service) | Dns::Strict(service) => Some(Client::with_route(
                Config {
                    pool: PoolLimits {
                        idle: 2,
                        ..PoolLimits::default()
                    },
                    guard: Some(Arc::new(OnlyService(service.url.clone()))),
                    cache: 0,
                    ..Config::default()
                },
                Route::to(service.addresses.clone()),
            )),
        };
        let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
        Self {
            dns,
            client,
            cache: Mutex::default(),
            paused: Mutex::default(),
            hosts_file: windows.map(|folder| folder.join("System32\\drivers\\etc\\hosts")),
            windows: ask_windows,
        }
    }

    pub fn lookup(&self, question: &Question, public: &PublicNames) -> Result<Vec<IpAddr>> {
        let name = question.name.trim_end_matches('.').to_ascii_lowercase();
        let found = match &self.dns {
            // Windows gets the name as it was written, because a dot at the end has a meaning.
            Dns::Windows => (self.windows)(question.name),
            Dns::Automatic(_) => match self.secure(&name, question)? {
                Some(found) => found,
                None => (self.windows)(question.name),
            },
            Dns::Strict(_) => match self.secure(&name, question)? {
                Some(found) => found,
                None if is_local_name(&name) => return Err(Error::LocalName(name)),
                None => return Err(Error::LocalAddress(name)),
            },
        };
        if found.is_empty() {
            return Err(Error::Dns(question.name.to_owned()));
        }
        match question.wants {
            Wants::Proxy => Ok(found),
            wants => public.check(&name, found, wants),
        }
    }

    /// Asks everybody but Windows. Nothing means that only Windows can know the answer.
    fn secure(&self, name: &str, question: &Question) -> Result<Option<Vec<IpAddr>>> {
        if name == "localhost" || name.ends_with(".localhost") {
            let own = [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()];
            return Ok(Some(own.into()));
        }
        if let Some(found) = self.written_down(name) {
            return Ok(Some(found));
        }
        if is_local_name(name) {
            return Ok(None);
        }
        let key = (question.top.clone(), name.to_owned());
        let now = Instant::now();
        // The memory must be free again before the service is asked.
        let known = {
            let cache = self.cache();
            let entry = cache.get(&key).filter(|entry| now < entry.until);
            entry.map(|entry| entry.addresses.clone())
        };
        let found = match known {
            Some(found) => found,
            None if lock(&self.paused).is_some_and(|until| now < until) => return Ok(None),
            None => match self.ask(name, question) {
                Ok((found, seconds)) => {
                    self.remember(key, &found, seconds);
                    found
                }
                Err(error) => {
                    // The person went on, which says nothing about the service.
                    question.cancel.check()?;
                    if matches!(self.dns, Dns::Strict(_)) {
                        return Err(Error::SecureDns(error.to_string()));
                    }
                    *lock(&self.paused) = Some(Instant::now() + PAUSE);
                    return Ok(None);
                }
            },
        };
        // This is how filtering services say no.
        let found: Vec<_> = found
            .into_iter()
            .filter(|ip| !ip.is_unspecified())
            .collect();
        // A service of the internet cannot know who is where in this network. Windows can: a
        // company may have its own answers for its names.
        let odd = !found.is_empty() && found.iter().all(|ip| is_private(*ip));
        Ok((!odd || question.wants == Wants::Proxy).then_some(found))
    }

    /// Asks the service for IPv4 and IPv6 at the same time.
    fn ask(&self, name: &str, question: &Question) -> Result<(Vec<IpAddr>, u32)> {
        let (Some(client), Dns::Automatic(service) | Dns::Strict(service)) =
            (&self.client, &self.dns)
        else {
            return Ok((Vec::new(), 0));
        };
        let patience = match self.dns {
            Dns::Strict(_) => STRICT_PATIENCE,
            _ => PATIENCE,
        };
        let end = question.deadline.min(Instant::now() + patience);
        let cancel = question.cancel;
        let (sender, second) = mpsc::sync_channel(1);
        let ipv6 = has_ipv6();
        if ipv6 {
            let (client, url) = (client.clone(), service.url.clone());
            let (name, cancel) = (name.to_owned(), cancel.clone());
            std::thread::Builder::new()
                .name("fang-dns".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    let _ = sender.send(ask_service(&client, &url, &name, true, &cancel, end));
                })?;
        }
        let first = ask_service(client, &service.url, name, false, cancel, end)?;
        let Answer::Found(mut found, mut seconds) = first else {
            return Ok((Vec::new(), MISSING_TIME));
        };
        let mut wait = end.saturating_duration_since(Instant::now());
        if !found.is_empty() {
            wait = wait.min(IPV6_PATIENCE);
        }
        if ipv6 {
            match second.recv_timeout(wait) {
                Ok(Ok(Answer::Found(more, valid))) if !more.is_empty() => {
                    seconds = if found.is_empty() {
                        valid
                    } else {
                        seconds.min(valid)
                    };
                    // Systems try IPv6 first. The connection does not wait for long if it is
                    // broken.
                    found.splice(..0, more);
                }
                Ok(Err(error)) if found.is_empty() => return Err(error),
                Err(_) if found.is_empty() => return Err(Error::Timeout),
                _ => {}
            }
        }
        if found.is_empty() {
            return Ok((found, MISSING_TIME));
        }
        Ok((found, seconds.clamp(MIN_TIME, MAX_TIME)))
    }

    fn remember(&self, key: (Site, String), addresses: &[IpAddr], seconds: u32) {
        let mut cache = self.cache();
        let now = Instant::now();
        if cache.len() >= MAX_CACHE {
            cache.retain(|_, entry| now < entry.until);
        }
        if cache.len() >= MAX_CACHE {
            let first = cache.iter().min_by_key(|(_, entry)| entry.until);
            if let Some(key) = first.map(|(key, _)| key.clone()) {
                cache.remove(&key);
            }
        }
        let until = now + Duration::from_secs(seconds.into());
        let addresses = addresses.iter().copied().take(MAX_ADDRESSES).collect();
        cache.insert(key, Entry { until, addresses });
    }

    /// The person can write down addresses in a file of Windows. It is read every time, because
    /// it is small for most people, and would take too much memory for the others.
    fn written_down(&self, name: &str) -> Option<Vec<IpAddr>> {
        use std::io::Read;
        let file = std::fs::File::open(self.hosts_file.as_ref()?).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_HOSTS_FILE).read_to_end(&mut bytes).ok()?;
        let found = in_hosts(&String::from_utf8_lossy(&bytes), name);
        (!found.is_empty()).then_some(found)
    }

    pub fn close_idle(&self) {
        if let Some(client) = &self.client {
            client.close_idle();
        }
    }

    pub fn forget(&self) {
        self.cache().clear();
    }

    fn cache(&self) -> MutexGuard<'_, HashMap<(Site, String), Entry>> {
        lock(&self.cache)
    }

    #[cfg(test)]
    pub fn for_test(
        dns: Dns,
        hosts_file: Option<PathBuf>,
        windows: fn(&str) -> Vec<IpAddr>,
    ) -> Self {
        Self {
            hosts_file,
            windows,
            ..Self::new(dns)
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ask_windows(name: &str) -> Vec<IpAddr> {
    let found = (name, 0).to_socket_addrs();
    let found = found.into_iter().flatten().map(|address| address.ip());
    found.take(MAX_ADDRESSES).collect()
}

/// One question to the service, without anything that would tell it who asks.
fn ask_service(
    client: &Client,
    service: &Url,
    name: &str,
    ipv6: bool,
    cancel: &Cancel,
    end: Instant,
) -> Result<Answer> {
    let question = dns::question(name, ipv6).ok_or_else(|| Error::Dns(name.to_owned()))?;
    let text = base64(question).replace('+', "-").replace('/', "_");
    let mut url = service.clone();
    url.query_pairs_mut()
        .append_pair("dns", text.trim_end_matches('='));
    let mut request = Request::page(url);
    request.kind = Kind::Fetch;
    request.credentials = false;
    request.gpc = false;
    request.cache = CacheMode::Off;
    request.cancel = cancel.clone();
    request.max_body = Some(MAX_ANSWER);
    request.timeout = end.saturating_duration_since(Instant::now());
    let kind = "application/dns-message";
    request.headers = vec![
        ("Accept".into(), kind.into()),
        ("User-Agent".into(), "Mozilla/5.0".into()),
    ];
    let answer = client.send(&request)?;
    if answer.status != 200 {
        return Err(Error::Protocol(format!("HTTP {}", answer.status)));
    }
    let given = answer.header("content-type").unwrap_or("");
    let given = given.split(';').next().unwrap_or("").trim();
    if !given.eq_ignore_ascii_case(kind) {
        return Err(Error::Protocol("the answer is not a DNS message".into()));
    }
    dns::read(&answer.body, name, ipv6).map_err(|why| Error::Protocol(why.into()))
}

/// Whether this computer has a way to IPv6 servers. Nothing is sent to find that out.
fn has_ipv6() -> bool {
    let google: Ipv6Addr = Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888);
    UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0))
        .and_then(|socket| socket.connect((google, 443)))
        .is_ok()
}

/// Names that no service of the internet can know. They are not sent there either.
fn is_local_name(name: &str) -> bool {
    let known = |name: &str| psl::suffix(name.as_bytes()).is_some_and(|end| end.is_known());
    !name.contains('.')
        || [".local", ".internal", ".home.arpa", ".test", ".invalid"]
            .iter()
            .any(|end| name.ends_with(end))
        || !known(name)
}

/// The addresses of a name in a file like `hosts`.
fn in_hosts(file: &str, name: &str) -> Vec<IpAddr> {
    let mut found = Vec::new();
    for line in file.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut words = line.trim_start_matches('\u{feff}').split_whitespace();
        let Some(ip) = words.next() else { continue };
        if found.len() < MAX_ADDRESSES
            && words.any(|word| word.eq_ignore_ascii_case(name))
            && let Ok(ip) = ip.parse()
        {
            found.push(ip);
        }
    }
    found
}

/// Whether an address belongs to this computer or to the networks around it.
pub(crate) fn is_private(ip: IpAddr) -> bool {
    let v4 = |ip: Ipv4Addr| {
        let [a, b, ..] = ip.octets();
        ip.is_private()
            || ip.is_loopback()
            || ip.is_link_local()
            || ip.is_broadcast()
            || a == 0
            // Shared by the customers of one provider, and for measurements.
            || a == 100 && b & 0xc0 == 64
            || a == 198 && b & 0xfe == 18
    };
    match ip {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => {
            let part = ip.segments();
            let inner = |high: u16, low: u16| {
                let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
                v4(Ipv4Addr::new(a, b, c, d))
            };
            ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.to_ipv4_mapped().is_some_and(v4)
                // IPv4 addresses that are written as IPv6 (NAT64 and 6to4).
                || part[..6] == [0x64, 0xff9b, 0, 0, 0, 0] && inner(part[6], part[7])
                || part[0] == 0x2002 && inner(part[1], part[2])
        }
    }
}

/// Names that led to the internet since the start, against DNS rebinding: a page could let its
/// own name point to the router later, and then read what the router says as if it were its own.
#[derive(Default)]
pub(crate) struct PublicNames {
    /// Oldest first after `next`. Only hashes, because they are smaller.
    names: Mutex<(Vec<u64>, usize)>,
    /// Nobody can find names with the same hash without it.
    secret: RandomState,
}

impl PublicNames {
    fn check(&self, name: &str, found: Vec<IpAddr>, wants: Wants) -> Result<Vec<IpAddr>> {
        let hash = self.secret.hash_one(name);
        let mut names = lock(&self.names);
        let (known, next) = &mut *names;
        let public: Vec<_> = found
            .iter()
            .copied()
            .filter(|ip| !is_private(*ip))
            .collect();
        if public.is_empty() {
            // A person may open such an address: on the way home, the name of the own server
            // changes its meaning. A page may not reach it.
            let odd = wants == Wants::Part && known.contains(&hash);
            return match odd {
                true => Err(Error::LocalAddress(name.to_owned())),
                false => Ok(found),
            };
        }
        if !known.contains(&hash) {
            if known.len() < MAX_PUBLIC {
                known.push(hash);
            } else {
                known[*next] = hash;
                *next = (*next + 1) % MAX_PUBLIC;
            }
        }
        // A mixture would let the page choose, by not answering at the public address.
        Ok(public)
    }
}
