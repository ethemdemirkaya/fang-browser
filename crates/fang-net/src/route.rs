//! The way to the servers: who knows their addresses, and which proxy passes connections on.

use crate::error::{Error, ProxyProblem, Result};
use crate::proxy::Proxy;
use crate::resolver::{Dns, PublicNames, Question, Resolver, Wants};
use std::net::IpAddr;
use std::sync::Arc;
use url::Url;

/// What a person can choose about the way to the servers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub dns: Dns,
    pub proxy: Proxy,
}

/// A [`Network`] in use. Changing something makes a new route, so that a request never uses half
/// of the old and half of the new settings.
pub(crate) struct Route {
    /// Connections of another route are not used any more.
    pub number: u32,
    pub network: Network,
    pub resolver: Resolver,
    /// Known before. Then nobody is asked.
    fixed: Vec<IpAddr>,
    public: Arc<PublicNames>,
}

impl Route {
    pub fn new(network: Network) -> Self {
        Self {
            number: 0,
            resolver: Resolver::new(network.dns.clone()),
            network,
            fixed: Vec::new(),
            public: Arc::default(),
        }
    }

    /// Always to these addresses. Without any, Windows is asked.
    pub fn to(addresses: Vec<IpAddr>) -> Self {
        Self {
            fixed: addresses,
            ..Self::new(Network::default())
        }
    }

    pub fn next(&self, network: Network) -> Self {
        Self {
            number: self.number.wrapping_add(1),
            public: self.public.clone(),
            ..Self::new(network)
        }
    }

    pub fn addresses(&self, question: &Question) -> Result<Vec<IpAddr>> {
        if !self.fixed.is_empty() {
            return Ok(self.fixed.clone());
        }
        let result = self.resolver.lookup(question, &self.public);
        match result {
            Err(Error::Dns(_)) if question.wants == Wants::Proxy => Err(Error::Proxy(
                ProxyProblem::Unreachable(format!("the name {} was not found", question.name)),
            )),
            result => result,
        }
    }

    pub fn proxy(&self, url: &Url) -> Result<Option<&crate::proxy::ProxyServer>> {
        self.network.proxy.server(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::tests::{answer, asked};
    use crate::proxy::{ProxyKind, ProxyServer};
    use crate::request::Cancel;
    use crate::resolver::DnsService;
    use crate::site::Site;
    use crate::tests::{Server, ok};
    use crate::{Client, Config, Kind, Request};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    type Log = Arc<Mutex<Vec<String>>>;

    /// A DNS service. `find` gives the IPv4 address of a name, or a whole answer to send.
    fn service(find: fn(&str) -> std::result::Result<&'static str, String>) -> (Url, Log) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/dns-query", listener.local_addr().unwrap());
        let log = Log::default();
        let seen = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, seen) = (stream.unwrap(), seen.clone());
                std::thread::spawn(move || {
                    while let Some(head) = head(&mut stream) {
                        let text = head.split(' ').nth(1).unwrap();
                        let text = text.strip_prefix("/dns-query?dns=").expect("a question");
                        let question = from_base64(text);
                        let (name, ipv6) = asked(&question);
                        assert!(!head.contains("Fang") && !head.contains("Cookie"));
                        if !ipv6 {
                            seen.lock().unwrap().push(name.clone());
                        }
                        let message = match find(&name) {
                            Err(whole) => {
                                let _ = stream.write_all(whole.as_bytes());
                                continue;
                            }
                            Ok("") => answer(&question, 3, &[]),
                            Ok(_) if ipv6 => answer(&question, 0, &[]),
                            Ok(ip) => {
                                let ips = ip.split(' ').map(|ip| ip.parse::<std::net::Ipv4Addr>());
                                let ips: Vec<_> = ips.map(|ip| ip.unwrap().octets()).collect();
                                let ips = ips.iter().map(|ip| (&*name, 1, 300, &ip[..]));
                                answer(&question, 0, &ips.collect::<Vec<_>>())
                            }
                        };
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/dns-message\r\n\
                             Content-Length: {}\r\n\r\n",
                            message.len()
                        );
                        let _ = stream.write_all(&[head.as_bytes(), &message].concat());
                    }
                });
            }
        });
        (Url::parse(&url).unwrap(), log)
    }

    fn head(stream: &mut TcpStream) -> Option<String> {
        let (mut head, mut byte) = (Vec::new(), [0]);
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).ok()?;
            head.push(byte[0]);
        }
        String::from_utf8(head).ok()
    }

    fn from_base64(text: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        let (mut bits, mut count) = (0u32, 0);
        for letter in text.bytes() {
            let value = match letter {
                b'A'..=b'Z' => letter - b'A',
                b'a'..=b'z' => letter - b'a' + 26,
                b'0'..=b'9' => letter - b'0' + 52,
                b'-' => 62,
                b'_' => 63,
                _ => panic!("{text}"),
            };
            (bits, count) = (bits << 6 | u32::from(value), count + 6);
            if count >= 8 {
                count -= 8;
                bytes.push((bits >> count) as u8);
            }
        }
        bytes
    }

    /// What Windows says in these tests. Nobody else is asked.
    fn windows(name: &str) -> Vec<IpAddr> {
        let found = match name {
            "intern.example.com" | "router" => "10.0.0.1",
            "moves.example.com" => "192.168.0.1",
            "a.example.com" | "broken.example.com" => "9.9.9.9",
            _ => return Vec::new(),
        };
        vec![found.parse().unwrap()]
    }

    fn route(dns: Dns) -> Route {
        let route = Route::new(Network::default());
        let resolver = Resolver::for_test(dns.clone(), None, windows);
        Route { resolver, ..route }
    }

    fn look(route: &Route, name: &str, wants: Wants, top: &str) -> Result<String> {
        let found = route.addresses(&Question {
            name,
            top: &Site::of(&Url::parse(top).unwrap()),
            wants,
            cancel: &Cancel::new(),
            deadline: Instant::now() + Duration::from_secs(20),
        })?;
        let found: Vec<_> = found.iter().map(IpAddr::to_string).collect();
        Ok(found.join(" "))
    }

    fn page(route: &Route, name: &str) -> Result<String> {
        look(route, name, Wants::Page, "https://top.example/")
    }

    fn find(name: &str) -> std::result::Result<&'static str, String> {
        let page = |head: &str| Err(format!("HTTP/1.1 {head}\r\nContent-Length: 2\r\n\r\nhi"));
        match name {
            "a.example.com" => Ok("1.2.3.4 1.2.3.5"),
            "mixed.example.com" => Ok("1.2.3.4 192.168.0.1"),
            "intern.example.com" | "moves.example.com" => Ok("10.0.0.7"),
            "blocked.example.com" => Ok("0.0.0.0"),
            "proxy.example.com" => Ok("127.0.0.1"),
            "broken.example.com" => page("503 No"),
            "login.example.com" => page("200 OK\r\nContent-Type: text/html"),
            "away.example.com" => page("302 Found\r\nLocation: http://127.0.0.1:1/"),
            _ => Ok(""),
        }
    }

    #[test]
    fn asks_the_service_and_remembers() {
        let (url, log) = service(find);
        let route = route(Dns::Strict(DnsService::insecure(url)));
        let ips = "1.2.3.4 1.2.3.5";
        assert_eq!(page(&route, "A.example.com.").as_deref(), Ok(ips));
        assert_eq!(page(&route, "a.example.com").as_deref(), Ok(ips));
        assert_eq!(log.lock().unwrap().len(), 1, "from the memory");
        // Another site must not notice that this one asked before.
        let other = look(&route, "a.example.com", Wants::Part, "https://b.example/");
        assert_eq!(other.as_deref(), Ok(ips));
        assert_eq!(log.lock().unwrap().len(), 2);
        for name in ["missing.example.com", "blocked.example.com"] {
            assert_eq!(page(&route, name), Err(Error::Dns(name.into())));
            assert_eq!(page(&route, name), Err(Error::Dns(name.into())));
        }
        assert_eq!(log.lock().unwrap().len(), 4, "also what is missing");
        route.resolver.forget();
        page(&route, "a.example.com").unwrap();
        assert_eq!(log.lock().unwrap().len(), 5);
        assert_eq!(page(&route, "x.localhost").as_deref(), Ok("127.0.0.1 ::1"));
        assert_eq!(log.lock().unwrap().len(), 5);
    }

    #[test]
    fn strict_never_asks_windows() {
        let (url, log) = service(find);
        let strict = route(Dns::Strict(DnsService::insecure(url)));
        for name in ["broken", "login", "away"].map(|name| format!("{name}.example.com")) {
            let result = page(&strict, &name);
            assert!(matches!(result, Err(Error::SecureDns(_))), "{result:?}");
        }
        for name in ["router", "nas.local", "x.home.arpa", "tv.lan"] {
            assert_eq!(page(&strict, name), Err(Error::LocalName(name.into())));
        }
        assert_eq!(log.lock().unwrap().len(), 3, "local names stay here");
        let name = "intern.example.com";
        assert_eq!(page(&strict, name), Err(Error::LocalAddress(name.into())));
        assert_eq!(page(&strict, "mixed.example.com").as_deref(), Ok("1.2.3.4"));

        let gone = Url::parse("http://127.0.0.1:1/dns-query").unwrap();
        let gone = route(Dns::Strict(DnsService::insecure(gone)));
        let result = page(&gone, "a.example.com");
        assert!(matches!(result, Err(Error::SecureDns(_))), "{result:?}");
    }

    #[test]
    fn automatic_asks_windows_if_needed() {
        let (url, log) = service(find);
        let auto = route(Dns::Automatic(DnsService::insecure(url)));
        assert_eq!(
            page(&auto, "a.example.com").as_deref(),
            Ok("1.2.3.4 1.2.3.5")
        );
        assert_eq!(page(&auto, "router").as_deref(), Ok("10.0.0.1"));
        assert_eq!(page(&auto, "intern.example.com").as_deref(), Ok("10.0.0.1"));
        // What the service refuses to find stays unfound, or its filter would be useless.
        let name = "missing.example.com";
        assert_eq!(page(&auto, name), Err(Error::Dns(name.into())));
        let count = log.lock().unwrap().len();
        // After a failure Windows is asked at once for a while.
        assert_eq!(page(&auto, "broken.example.com").as_deref(), Ok("9.9.9.9"));
        auto.resolver.forget();
        assert_eq!(page(&auto, "a.example.com").as_deref(), Ok("9.9.9.9"));
        assert_eq!(log.lock().unwrap().len(), count + 1);
    }

    #[test]
    fn a_name_does_not_move_into_the_own_network() {
        let (url, _) = service(|_| Ok("1.2.3.4"));
        let before = route(Dns::Strict(DnsService::insecure(url)));
        let name = "moves.example.com";
        let part = |route: &Route| look(route, name, Wants::Part, "https://moves.example.com/");
        // The memory of names outlives a change of the settings.
        let after = Route {
            public: before.public.clone(),
            ..route(Dns::Windows)
        };
        assert_eq!(
            part(&after).as_deref(),
            Ok("192.168.0.1"),
            "it always was there"
        );
        part(&before).unwrap();
        assert_eq!(part(&after), Err(Error::LocalAddress(name.into())));
        // A person can go there.
        assert_eq!(page(&after, name).as_deref(), Ok("192.168.0.1"));
    }

    #[test]
    fn knows_the_file_of_the_person() {
        let folder = std::env::temp_dir().join(format!("fang-hosts-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("hosts");
        let text = "# 1.1.1.1 a.example.com\r\n\u{feff}127.0.0.1\tnas.local A.Example.com # x\r\n\
                    ::1 a.example.com\r\n0.0.0.0 ads.example.com\r\nbad a.example.com";
        std::fs::write(&file, text).unwrap();
        let (url, log) = service(find);
        let dns = Dns::Strict(DnsService::insecure(url));
        let route = Route {
            resolver: Resolver::for_test(dns, Some(file), windows),
            ..Route::new(Network::default())
        };
        assert_eq!(
            page(&route, "a.example.com").as_deref(),
            Ok("127.0.0.1 ::1")
        );
        assert_eq!(page(&route, "nas.local").as_deref(), Ok("127.0.0.1"));
        assert!(log.lock().unwrap().is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reads_the_address_of_a_service() {
        let good = |text| DnsService::new(text, &[]).is_some();
        assert!(good("https://dns.example.com/dns-query"));
        assert!(good(" https://dns.example.com/dns-query{?dns} "));
        assert!(good("https://1.2.3.4/x?key=1"));
        for bad in [
            "",
            "dns.example.com",
            "http://dns.example.com/",
            "https://dns.example.com/{dns}",
            "https://me:pw@dns.example.com/",
        ] {
            assert!(!good(bad), "{bad}");
        }
    }

    /// A proxy that notes who should be reached, and leads everybody to `site`.
    fn proxy(kind: ProxyKind, site: &Server) -> (ProxyServer, Log) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Log::default();
        let (seen, site) = (log.clone(), site.url.port().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, seen) = (stream.unwrap(), seen.clone());
                std::thread::spawn(move || {
                    match kind {
                        ProxyKind::Http => {
                            let Some(head) = head(&mut stream) else {
                                return;
                            };
                            seen.lock().unwrap().push(head.clone());
                            if head.contains("denied") {
                                let _ = stream
                                    .write_all(b"HTTP/1.1 407 No\r\nContent-Length: 4\r\n\r\nevil");
                                return;
                            }
                            let _ = stream.write_all(ok("", "from the proxy").as_bytes());
                            return;
                        }
                        ProxyKind::Socks => {
                            let mut hello = [0; 3];
                            if stream.read_exact(&mut hello).is_err() {
                                return;
                            }
                            stream.write_all(&[5, 0]).unwrap();
                            let mut ask = [0; 5];
                            stream.read_exact(&mut ask).unwrap();
                            assert_eq!(ask[3], 3, "a name");
                            let mut rest = vec![0; usize::from(ask[4]) + 2];
                            stream.read_exact(&mut rest).unwrap();
                            rest.truncate(ask[4].into());
                            seen.lock().unwrap().push(String::from_utf8(rest).unwrap());
                            stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                        }
                    }
                    let mut server = TcpStream::connect(("127.0.0.1", site)).unwrap();
                    let (mut back, mut from) =
                        (stream.try_clone().unwrap(), server.try_clone().unwrap());
                    std::thread::spawn(move || std::io::copy(&mut from, &mut back));
                    let _ = std::io::copy(&mut stream, &mut server);
                });
            }
        });
        let server = ProxyServer {
            kind,
            host: "127.0.0.1".into(),
            port,
            login: None,
        };
        (server, log)
    }

    fn load(client: &Client, address: &str) -> Result<String> {
        let answer = client.send(&Request::page(Url::parse(address).unwrap()))?;
        Ok(String::from_utf8(answer.body).unwrap())
    }

    #[test]
    fn loads_through_a_proxy() {
        let site = Server::start(|_| ok("", "from the site"));
        let (http, asked) = proxy(ProxyKind::Http, &site);
        let http = ProxyServer {
            login: Some(("me".into(), "pw".into())),
            ..http
        };
        let network = |server| Network {
            proxy: Proxy::one(server, "<-loopback> 127.0.0.*"),
            ..Network::default()
        };
        let client = Client::new(Config {
            network: network(http),
            ..Config::default()
        });
        // This name exists nowhere. Only the proxy is asked for it.
        let address = "http://name.invalid:81/x?y#z";
        assert_eq!(load(&client, address).as_deref(), Ok("from the proxy"));
        let head = asked.lock().unwrap()[0].clone();
        assert!(
            head.starts_with("GET http://name.invalid:81/x?y HTTP/1.1\r\n"),
            "{head}"
        );
        assert!(head.contains("Host: name.invalid:81\r\nProxy-Authorization: Basic "));
        // A page of the proxy never looks like one of the site.
        let mut shown = 0;
        let request = Request::page(Url::parse("http://denied.invalid/").unwrap());
        let result = client.send_watched(&request, &mut |_| shown += 1);
        assert_eq!(result.unwrap_err(), Error::Proxy(ProxyProblem::Login));
        assert_eq!(shown, 0);
        // An exception goes straight to the site, without the password.
        assert_eq!(
            load(&client, site.url.as_str()).as_deref(),
            Ok("from the site")
        );
        assert_eq!(asked.lock().unwrap().len(), 2);
        assert!(!site.seen()[0].contains("Proxy-"));

        let (socks, asked) = proxy(ProxyKind::Socks, &site);
        client.set_network(network(socks));
        assert_eq!(
            load(&client, "http://name.invalid:82/").as_deref(),
            Ok("from the site")
        );
        assert_eq!(*asked.lock().unwrap(), ["name.invalid"]);
        let top = Url::parse("http://name.invalid:82/").unwrap();
        let part = Request::resource(Kind::Image, top.clone(), &top);
        client.send(&part).unwrap();

        // The open connection of the old proxy is not used any more.
        client.set_network(Network {
            proxy: Proxy::Unusable,
            ..Network::default()
        });
        let result = load(&client, "http://name.invalid:82/");
        assert_eq!(result, Err(Error::Proxy(ProxyProblem::Unusable)));
        let gone = ProxyServer::parse("127.0.0.1:1", ProxyKind::Http).unwrap();
        client.set_network(network(gone));
        let result = load(&client, "http://name.invalid:82/");
        let problem = matches!(result, Err(Error::Proxy(ProxyProblem::Unreachable(_))));
        assert!(problem, "{result:?}");
    }

    #[test]
    fn finds_the_proxy_with_the_service() {
        let (url, log) = service(find);
        let site = Server::start(|_| ok("", "from the site"));
        let (mut server, _) = proxy(ProxyKind::Socks, &site);
        server.host = "proxy.example.com".into();
        let client = Client::new(Config {
            network: Network {
                dns: Dns::Strict(DnsService::insecure(url)),
                proxy: Proxy::one(server, ""),
            },
            ..Config::default()
        });
        assert_eq!(
            load(&client, "http://secret.example.com/").as_deref(),
            Ok("from the site")
        );
        assert_eq!(*log.lock().unwrap(), ["proxy.example.com"]);
    }

    #[test]
    fn the_list_of_services_is_right() {
        let mut ids: Vec<_> = crate::SERVICES.iter().map(|known| known.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), crate::SERVICES.len());
        for known in crate::SERVICES {
            known.service();
        }
    }

    /// By hand only: `cargo test -p fang-net real_services -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the internet"]
    fn asks_the_real_services() {
        for known in crate::SERVICES {
            let route = route(Dns::Strict(known.service()));
            let start = Instant::now();
            let first = page(&route, "example.com");
            let (time, start) = (start.elapsed(), Instant::now());
            let missing = page(&route, "this-name-does-not-exist-71.com");
            println!(
                "{}: {first:?} {time:?}, {missing:?} {:?}",
                known.id,
                start.elapsed()
            );
        }
    }
}
