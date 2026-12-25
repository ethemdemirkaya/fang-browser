//! DNS and proxy in the settings. The loader is shared by all tests, so what the choices do to
//! connections is tested in `tests/network.rs` and in the network crate.

use super::*;
use crate::app::network::Change;
use crate::network::{Choices, DnsMode, ProxyMode, SystemProxy};
use fang_net::{Dns, Network, Proxy, SERVICES};

const NONE: ModifiersState = ModifiersState::empty();

fn network(browser: &Browser) -> Network {
    browser.app.network.network(&browser.app.system_proxy)
}

fn open(browser: &mut Browser) {
    browser.app.resized((1100.0, 1000.0));
    browser.go("fang://settings");
    browser.app.act(Action::Chapter(Chapter::Network));
}

#[test]
fn chooses_a_dns_service() {
    let dir = TempDir::new();
    let text = strings();
    let mut browser = Browser::start(dir.path(), None);
    assert_eq!(network(&browser), Network::default(), "as Windows does it");
    open(&mut browser);
    browser.picture("settings-network.png");
    assert!(browser.find(SERVICES[1].name).is_none(), "nobody is asked");
    browser.click_on(text.dns_strict);
    assert_eq!(network(&browser).dns, Dns::Strict(SERVICES[0].service()));
    browser.click_on(SERVICES[1].name);
    browser.click_on(text.dns_automatic);
    assert_eq!(network(&browser).dns, Dns::Automatic(SERVICES[1].service()));
    browser.picture("settings-dns.png");

    browser.click_on(text.dns_own);
    browser.type_text("http://dns.example.com/");
    browser.press(NONE, "Enter");
    assert!(browser.find(text.dns_invalid).is_some());
    browser.picture("dns-dialog.png");
    browser.press(CTRL, "a");
    browser.type_text("https://dns.example.com/{?dns}");
    browser.press(NONE, "Enter");
    assert!(matches!(browser.app.overlay, Overlay::None));
    let own = network(&browser);
    assert_ne!(own.dns, Dns::Automatic(SERVICES[1].service()));
    browser.close();

    // A private window does the same, and so does the next start.
    let browser = Browser::start_private(dir.path());
    assert_eq!(network(&browser), own);
    let browser = Browser::start(dir.path(), None);
    assert_eq!(network(&browser), own);
}

#[test]
fn asks_for_a_proxy() {
    let dir = TempDir::new();
    let text = strings();
    let mut browser = Browser::start(dir.path(), None);
    open(&mut browser);
    browser.app.system_proxy_changed(SystemProxy {
        servers: "p.test:81".into(),
        ..SystemProxy::default()
    });
    assert_eq!(network(&browser).proxy, Proxy::parse("p.test:81", ""));
    let now = text.proxy_now.replace("{}", "p.test:81");
    assert!(browser.find(&now).is_some());
    browser.click_on(text.proxy_own);
    assert_eq!(browser.app.network.proxy, ProxyMode::System, "not yet");
    browser.type_text("socks4://localhost");
    browser.press(NONE, "Enter");
    assert!(browser.find(text.proxy_invalid).is_some());
    browser.press(CTRL, "a");
    for word in ["socks5://localhost:9", "ben", "gizli-71", "*.test"] {
        browser.type_text(word);
        browser.picture("proxy-dialog.png");
        browser.press(NONE, "Tab");
    }
    browser.press(NONE, "Enter");
    let choices = &browser.app.network;
    assert_eq!(choices.proxy, ProxyMode::Own);
    assert_eq!((&*choices.user, &*choices.password), ("ben", "gizli-71"));
    browser.picture("settings-proxy.png");
    // The dialog knows what was entered.
    browser.click_on(text.change);
    browser.press(NONE, "Escape");
    browser.close();
    let file = std::fs::read(dir.path().join("fang.db")).unwrap();
    let has = |word: &[u8]| file.windows(word.len()).any(|part| part == word);
    assert!(has(b"localhost:9") && !has(b"gizli-71"));

    let mut browser = Browser::start(dir.path(), None);
    assert_eq!(browser.app.network.password, "gizli-71");
    browser
        .app
        .act(Action::Network(Change::Proxy(ProxyMode::Off)));
    assert_eq!(network(&browser).proxy, Proxy::Off);
    browser
        .app
        .act(Action::Network(Change::Proxy(ProxyMode::Own)));
    assert_ne!(network(&browser).proxy, Proxy::Off, "it is remembered");
}

#[test]
fn follows_the_other_window() {
    let dir = TempDir::new();
    let mut normal = Browser::start(dir.path(), None);
    let mut private = Browser::start_private(dir.path());
    private
        .app
        .act(Action::Network(Change::Dns(DnsMode::Strict)));
    private.settle();
    normal.app.focused();
    normal.settle();
    assert_eq!(normal.app.network.dns, DnsMode::Strict);
    normal.app.network_changed(Choices::default());
}
