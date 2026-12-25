//! What the person chose about DNS and proxies, and the proxy of Windows.

use crate::strings::strings;
use fang_net::{
    Dns, DnsService, Error, KnownService, Network, Proxy, ProxyKind, ProxyProblem, ProxyServer,
    SERVICES,
};
use fang_store::{Result, Store, keys};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};

/// The name of the service with an own address.
pub const OWN: &str = "own";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DnsMode {
    #[default]
    Windows,
    Automatic,
    Strict,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProxyMode {
    #[default]
    System,
    Off,
    Own,
}

/// What the person chose.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Choices {
    pub dns: DnsMode,
    /// `id` of a known service, or [`OWN`].
    pub service: String,
    /// Address of the own service.
    pub address: String,
    pub proxy: ProxyMode,
    pub server: String,
    pub user: String,
    pub password: String,
    pub exceptions: String,
}

impl Choices {
    pub fn read(store: &Store) -> Result<Self> {
        Ok(Self {
            dns: match store.setting(&keys::DNS)?.as_str() {
                "automatic" => DnsMode::Automatic,
                "strict" => DnsMode::Strict,
                _ => DnsMode::Windows,
            },
            service: store.setting(&keys::DNS_SERVICE)?,
            address: store.setting(&keys::DNS_ADDRESS)?,
            proxy: match store.setting(&keys::PROXY)?.as_str() {
                "off" => ProxyMode::Off,
                "own" => ProxyMode::Own,
                _ => ProxyMode::System,
            },
            server: store.setting(&keys::PROXY_SERVER)?,
            user: store.setting(&keys::PROXY_USER)?,
            password: open_secret(&store.setting(&keys::PROXY_SECRET)?).unwrap_or_default(),
            exceptions: store.setting(&keys::PROXY_EXCEPTIONS)?,
        })
    }

    /// Writes what is different from `old`.
    pub fn write(&self, old: &Self, store: &mut Store) -> Result<()> {
        let dns = |mode| match mode {
            DnsMode::Windows => "windows",
            DnsMode::Automatic => "automatic",
            DnsMode::Strict => "strict",
        };
        let proxy = |mode| match mode {
            ProxyMode::System => "system",
            ProxyMode::Off => "off",
            ProxyMode::Own => "own",
        };
        for (key, old, new) in [
            (&keys::DNS, dns(old.dns), dns(self.dns)),
            (&keys::DNS_SERVICE, &*old.service, &*self.service),
            (&keys::DNS_ADDRESS, &old.address, &self.address),
            (&keys::PROXY, proxy(old.proxy), proxy(self.proxy)),
            (&keys::PROXY_SERVER, &old.server, &self.server),
            (&keys::PROXY_USER, &old.user, &self.user),
            (&keys::PROXY_EXCEPTIONS, &old.exceptions, &self.exceptions),
        ] {
            if old != new {
                store.set_setting(key, &new.to_owned())?;
            }
        }
        if old.password != self.password {
            // If Windows cannot encrypt it, it is only known until the end.
            let secret = seal_secret(&self.password).unwrap_or_default();
            store.set_setting(&keys::PROXY_SECRET, &secret)?;
        }
        Ok(())
    }

    /// The chosen service from the list, or nothing for the own one.
    pub fn known_service(&self) -> Option<&'static KnownService> {
        if self.service == OWN && DnsService::new(&self.address, &[]).is_some() {
            return None;
        }
        // A service can disappear from the list. The names stay encrypted then.
        let chosen = SERVICES.iter().find(|known| known.id == self.service);
        chosen.or(SERVICES.first())
    }

    pub fn network(&self, system: &SystemProxy) -> Network {
        let service = || match self.known_service() {
            Some(known) => Some(known.service()),
            None => DnsService::new(&self.address, &[]),
        };
        let dns = match self.dns {
            DnsMode::Windows => Dns::Windows,
            DnsMode::Automatic => service().map_or(Dns::Windows, Dns::Automatic),
            DnsMode::Strict => service().map_or(Dns::Windows, Dns::Strict),
        };
        let proxy = match self.proxy {
            ProxyMode::System => Proxy::parse(&system.servers, &system.exceptions),
            ProxyMode::Off => Proxy::Off,
            ProxyMode::Own => match ProxyServer::parse(&self.server, ProxyKind::Http) {
                Some(mut server) => {
                    let login = (self.user.clone(), self.password.clone());
                    server.login = Some(login).filter(|(user, _)| !user.is_empty());
                    Proxy::one(server, &self.exceptions)
                }
                None => Proxy::Unusable,
            },
        };
        Network { dns, proxy }
    }
}

/// The proxy that is set in Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemProxy {
    /// As Windows writes it: `host:port`, or one for each protocol.
    pub servers: String,
    pub exceptions: String,
    /// A script chooses the proxy. It is written in JavaScript and comes from the network, so it
    /// can only run where pages run too.
    pub script: bool,
}

impl SystemProxy {
    pub fn read() -> Self {
        // Tests must not depend on this computer.
        if cfg!(test) {
            return Self::default();
        }
        let policy = "Software\\Policies\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";
        // An administrator can set it for everybody.
        let root = match number(HKEY_LOCAL_MACHINE, policy, "ProxySettingsPerUser") {
            Some(0) => HKEY_LOCAL_MACHINE,
            _ => HKEY_CURRENT_USER,
        };
        let key = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";
        let script = text(root, key, "AutoConfigURL").is_some_and(|url| !url.is_empty());
        if number(root, key, "ProxyEnable").is_none_or(|on| on == 0) {
            return Self {
                script,
                ..Self::default()
            };
        }
        Self {
            servers: text(root, key, "ProxyServer").unwrap_or_default(),
            exceptions: text(root, key, "ProxyOverride").unwrap_or_default(),
            script,
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn number(root: HKEY, key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let (mut value, mut size) = (0u32, 4u32);
    // SAFETY: the value has room for four bytes, as `size` says.
    let error = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    (error == 0).then_some(value)
}

fn text(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut value = vec![0u16; 32 * 1024];
    let mut size = 2 * value.len() as u32;
    // SAFETY: `size` is the size of the buffer in bytes. Longer values give an error.
    let error = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let end = value.iter().position(|unit| *unit == 0)?;
    (error == 0).then(|| String::from_utf16_lossy(&value[..end]))
}

/// Encrypts a password so that only this user on this computer can read it. Written as hex.
fn seal_secret(text: &str) -> Option<String> {
    if text.is_empty() {
        return Some(String::new());
    }
    let sealed = protect(text.as_bytes(), true)?;
    Some(sealed.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn open_secret(text: &str) -> Option<String> {
    let digits: Vec<_> = text
        .chars()
        .map(|c| c.to_digit(16))
        .collect::<Option<_>>()?;
    if digits.is_empty() || digits.len() % 2 != 0 {
        return None;
    }
    let sealed: Vec<_> = digits
        .chunks(2)
        .map(|pair| (pair[0] << 4 | pair[1]) as u8)
        .collect();
    String::from_utf8(protect(&sealed, false)?).ok()
}

fn protect(data: &[u8], seal: bool) -> Option<Vec<u8>> {
    let given = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().ok()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut result = CRYPT_INTEGER_BLOB::default();
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: Windows only reads `given`. It makes the memory of `result`, which is copied and
    // then freed.
    unsafe {
        let done = if seal {
            CryptProtectData(&given, null(), null(), null(), null(), flags, &mut result)
        } else {
            CryptUnprotectData(
                &given,
                null_mut(),
                null(),
                null(),
                null(),
                flags,
                &mut result,
            )
        };
        if done == 0 || result.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(result.pbData, result.cbData as usize).to_vec();
        LocalFree(result.pbData.cast());
        Some(bytes)
    }
}

/// Why a page did not load, for the person.
pub fn explain(error: &Error) -> String {
    let text = strings();
    match error {
        Error::Dns(name) => text.not_found.replace("{}", name),
        Error::SecureDns(why) => text.dns_failed.replace("{}", why),
        Error::LocalName(name) => text.dns_local.replace("{}", name),
        Error::LocalAddress(name) => text.dns_moved.replace("{}", name),
        Error::Proxy(ProxyProblem::Unreachable(why)) => text.proxy_unreachable.replace("{}", why),
        Error::Proxy(ProxyProblem::Login) => text.proxy_login.into(),
        Error::Proxy(ProxyProblem::Refused(why)) => text.proxy_refused.replace("{}", why),
        Error::Proxy(ProxyProblem::Unusable) => text.proxy_unusable.into(),
        error => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_choices_and_encrypts_the_password() {
        let mut store = Store::private().unwrap();
        let old = Choices::read(&store).unwrap();
        assert_eq!(old.network(&SystemProxy::default()), Network::default());
        let new = Choices {
            dns: DnsMode::Strict,
            service: "quad9".into(),
            proxy: ProxyMode::Own,
            server: "socks5://127.0.0.1:9050".into(),
            user: "ben".into(),
            password: "şifre 71".into(),
            exceptions: "*.test".into(),
            ..old.clone()
        };
        new.write(&old, &mut store).unwrap();
        assert!(Choices::read(&store).unwrap() == new);
        let saved = store.setting(&keys::PROXY_SECRET).unwrap();
        let plain: String = new
            .password
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(saved.len() > 100 && !saved.contains(&plain), "{saved}");
        for bad in ["", "abc", "zz", "00", "ş"] {
            assert_eq!(open_secret(bad), None);
        }
    }

    #[test]
    fn makes_the_network() {
        let system = SystemProxy {
            servers: "p.test:81".into(),
            exceptions: "<local>".into(),
            script: false,
        };
        let mut choices = Choices::default();
        assert_eq!(
            choices.network(&system).proxy,
            Proxy::parse("p.test:81", "<local>")
        );
        choices.proxy = ProxyMode::Off;
        assert_eq!(choices.network(&system), Network::default());
        choices.proxy = ProxyMode::Own;
        assert_eq!(
            choices.network(&system).proxy,
            Proxy::Unusable,
            "not directly"
        );

        choices.dns = DnsMode::Strict;
        let first = SERVICES[0].service();
        assert_eq!(choices.network(&system).dns, Dns::Strict(first.clone()));
        choices.service = OWN.into();
        choices.address = "nonsense".into();
        assert_eq!(choices.network(&system).dns, Dns::Strict(first));
        choices.address = "https://dns.example.com/x".into();
        let own = DnsService::new(&choices.address, &[]).unwrap();
        assert_eq!(choices.network(&system).dns, Dns::Strict(own));
    }
}
