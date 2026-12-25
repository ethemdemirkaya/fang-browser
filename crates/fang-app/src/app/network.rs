//! DNS and proxy in the settings.

use super::options::{Chapter, Control, Row};
use super::view::{Panel, rect};
use super::{Action, App, Focus, Overlay};
use crate::loader::Loader;
use crate::network::{Choices, DnsMode, OWN, ProxyMode, SystemProxy};
use crate::strings::strings;
use fang_net::{DnsService, ProxyKind, ProxyServer, SERVICES};
use fang_ui::{TextField, Type};
use std::borrow::Cow;

const FIELD: f32 = 58.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Dns(DnsMode),
    /// A DNS service, by its place in the list.
    Service(usize),
    /// Asks for the address of another one.
    OwnService,
    Proxy(ProxyMode),
    /// Asks for the server.
    EditProxy,
}

pub struct NetworkDialog {
    /// It is about the proxy, not about the DNS service.
    proxy: bool,
    address: TextField,
    user: TextField,
    password: TextField,
    exceptions: TextField,
    /// The last try to save it was refused.
    invalid: bool,
}

impl NetworkDialog {
    pub fn field(&mut self, focus: Focus) -> &mut TextField {
        match focus {
            Focus::Name => &mut self.user,
            Focus::Password => &mut self.password,
            Focus::Exceptions => &mut self.exceptions,
            _ => &mut self.address,
        }
    }

    /// The field after this one.
    pub fn next(&self, focus: Focus) -> Focus {
        match focus {
            Focus::Link if self.proxy => Focus::Name,
            Focus::Name => Focus::Password,
            Focus::Password => Focus::Exceptions,
            _ => Focus::Link,
        }
    }
}

impl App {
    /// Takes the choices into use.
    pub fn use_network(&self) {
        Loader::shared().set_network(self.network.network(&self.system_proxy));
    }

    /// Another window changed something, or this one.
    pub fn network_changed(&mut self, network: Choices) {
        if network != self.network {
            self.network = network;
            self.use_network();
            self.scroll_by(0.0);
        }
    }

    pub fn system_proxy_changed(&mut self, system: SystemProxy) {
        if system != self.system_proxy {
            self.system_proxy = system;
            self.use_network();
            self.relayout();
        }
    }

    fn save_choices(&mut self, change: impl FnOnce(&mut Choices)) {
        let old = self.network.clone();
        let mut new = old.clone();
        change(&mut new);
        self.network_changed(new.clone());
        self.worker.run_setting(move |store| new.write(&old, store));
    }

    pub fn change_network(&mut self, change: Change) {
        match change {
            Change::Dns(mode) => self.save_choices(|choices| choices.dns = mode),
            Change::Service(index) => {
                if let Some(known) = SERVICES.get(index) {
                    self.save_choices(|choices| choices.service = known.id.into());
                }
            }
            // Without a server there is nothing to change to.
            Change::Proxy(ProxyMode::Own) if self.network.server.is_empty() => {
                self.ask_for_network(true);
            }
            Change::Proxy(mode) => self.save_choices(|choices| choices.proxy = mode),
            Change::OwnService => self.ask_for_network(false),
            Change::EditProxy => self.ask_for_network(true),
        }
    }

    fn ask_for_network(&mut self, proxy: bool) {
        let field = |text: &str| {
            let mut field = TextField::default();
            field.set(text);
            field
        };
        let now = &self.network;
        let mut password = TextField::secret();
        password.set(&now.password);
        self.overlay = Overlay::Network(NetworkDialog {
            proxy,
            address: field(if proxy { &now.server } else { &now.address }),
            user: field(&now.user),
            password,
            exceptions: field(&now.exceptions),
            invalid: false,
        });
        self.focus = Focus::Link;
    }

    /// Saves what is in the dialog, or shows it again if something is wrong.
    pub fn save_network(&mut self, dialog: NetworkDialog) {
        let address = dialog.address.text().trim().to_owned();
        let good = match dialog.proxy {
            true => ProxyServer::parse(&address, ProxyKind::Http).is_some(),
            false => DnsService::new(&address, &[]).is_some(),
        };
        if !good {
            self.overlay = Overlay::Network(NetworkDialog {
                invalid: true,
                ..dialog
            });
            return;
        }
        self.focus = Focus::Page;
        self.save_choices(|choices| {
            if dialog.proxy {
                choices.proxy = ProxyMode::Own;
                choices.server = address;
                choices.user = dialog.user.text().trim().to_owned();
                choices.password = dialog.password.text().to_owned();
                choices.exceptions = dialog.exceptions.text().trim().to_owned();
            } else {
                choices.service = OWN.into();
                choices.address = address;
            }
        });
    }

    pub(super) fn network_rows(&self) -> Vec<Row> {
        let text = strings();
        let now = &self.network;
        let row = |label: &'static str, detail: Cow<'static, str>, control| Row {
            chapter: Chapter::Network,
            label: label.into(),
            detail,
            control,
        };
        let act = Action::Network;
        let dns = [
            (text.dns_windows, DnsMode::Windows),
            (text.dns_automatic, DnsMode::Automatic),
            (text.dns_strict, DnsMode::Strict),
        ];
        let dns = dns.map(|(name, mode)| (name, mode == now.dns, act(Change::Dns(mode))));
        let detail = match now.dns {
            DnsMode::Windows => text.dns_windows_detail,
            DnsMode::Automatic => text.dns_automatic_detail,
            DnsMode::Strict => text.dns_strict_detail,
        };
        let mut rows = vec![row(text.dns, detail.into(), Control::Choice(dns.into()))];
        if now.dns != DnsMode::Windows {
            let chosen = now.known_service().map(|known| known.id);
            for (index, known) in SERVICES.iter().enumerate() {
                let service =
                    Control::Service(chosen == Some(known.id), act(Change::Service(index)));
                rows.push(row(known.name, "".into(), service));
            }
            let own = Control::Service(chosen.is_none(), act(Change::OwnService));
            rows.push(row(text.dns_own, now.address.clone().into(), own));
        }
        let modes = [
            (text.proxy_system, ProxyMode::System),
            (text.proxy_off, ProxyMode::Off),
            (text.proxy_own, ProxyMode::Own),
        ];
        let modes = modes.map(|(name, mode)| (name, mode == now.proxy, act(Change::Proxy(mode))));
        let system = &self.system_proxy;
        let detail: Cow<_> = match now.proxy {
            ProxyMode::System if !system.servers.is_empty() => {
                text.proxy_now.replace("{}", &system.servers).into()
            }
            ProxyMode::System if system.script => text.proxy_script.into(),
            ProxyMode::System => text.proxy_none.into(),
            ProxyMode::Off => text.proxy_direct.into(),
            ProxyMode::Own => text.proxy_own_detail.into(),
        };
        rows.push(row(text.proxy, detail, Control::Choice(modes.into())));
        if now.proxy == ProxyMode::Own {
            let edit = Control::Button(text.change, act(Change::EditProxy));
            rows.push(row(text.proxy_server, now.server.clone().into(), edit));
        }
        rows
    }

    pub fn network_panel<'a>(&'a self, dialog: &'a NetworkDialog, panel: &mut Panel<'a>) {
        let text = strings();
        let example = "https://dns.example.com/dns-query";
        let service = [(text.address, &dialog.address, example, Focus::Link)];
        let proxy = [
            (
                text.address,
                &dialog.address,
                "socks5://127.0.0.1:1080",
                Focus::Link,
            ),
            (text.proxy_user, &dialog.user, "", Focus::Name),
            (text.proxy_password, &dialog.password, "", Focus::Password),
            (
                text.proxy_exceptions,
                &dialog.exceptions,
                "*.example.com; 192.168.*; <local>",
                Focus::Exceptions,
            ),
        ];
        let (title, invalid, fields) = match dialog.proxy {
            true => (text.proxy, text.proxy_invalid, &proxy[..]),
            false => (text.dns_service, text.dns_invalid, &service[..]),
        };
        let fields_end = 36.0 + fields.len() as f32 * FIELD;
        let inside = self.dialog_box(460.0, fields_end + 104.0, panel);
        let (x, y, width) = (inside.x, inside.y, inside.width);
        panel.text(rect(x, y, width, 28.0), title, Type::Title);
        for (row, (label, field, example, focus)) in fields.iter().enumerate() {
            let y = y + 36.0 + row as f32 * FIELD;
            panel.dim(rect(x, y, width, 18.0), *label);
            let area = rect(x, y + 20.0, width, 32.0);
            panel.field(area, field, example, *focus, self.focus);
        }
        let area = rect(x, y + fields_end + 2.0, width, 18.0);
        if dialog.invalid {
            panel.text(area, invalid, Type::Small);
        } else if !dialog.proxy {
            panel.dim(area, text.dns_own_detail);
        }
        self.dialog_buttons(inside, text.save, panel);
    }
}
