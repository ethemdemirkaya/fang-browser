//! What a person chose, for all sites and for single ones.

use crate::Blocking;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Https {
    Off,
    /// Tries `https` first and goes back to `http` if that does not work.
    #[default]
    Standard,
    /// Never opens a page over `http` before the person agreed.
    Strict,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cookies {
    /// Third parties get cookies, but separate ones for every site.
    Allow,
    #[default]
    BlockThirdParty,
    BlockAll,
}

/// The rules for all sites without their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub blocking: Blocking,
    pub https: Https,
    pub cookies: Cookies,
    /// Load no scripts.
    pub no_scripts: bool,
    /// Give scripts less to recognize the person by. For the script engine.
    pub hide_fingerprint: bool,
    /// Delete cookies and files of a site when its last tab is closed.
    pub forget: bool,
    /// Remove parameters like `utm_source` and `fbclid`.
    pub strip_tracking: bool,
    /// Skip redirect pages that only count clicks.
    pub debounce: bool,
    /// Only block ads and trackers, and change nothing else. Then fewer pages break.
    pub only_ads: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            blocking: Blocking::Standard,
            https: Https::Standard,
            cookies: Cookies::BlockThirdParty,
            no_scripts: false,
            hide_fingerprint: true,
            forget: false,
            strip_tracking: true,
            debounce: true,
            only_ads: false,
        }
    }
}

/// What is different on one site. Nothing means: as in the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SiteRules {
    /// The shields are down.
    pub off: bool,
    pub blocking: Option<Blocking>,
    pub https: Option<Https>,
    pub cookies: Option<Cookies>,
    pub no_scripts: Option<bool>,
    pub hide_fingerprint: Option<bool>,
    pub forget: Option<bool>,
}

const BLOCKING: [(&str, Blocking); 3] = [
    ("off", Blocking::Off),
    ("standard", Blocking::Standard),
    ("aggressive", Blocking::Aggressive),
];
const HTTPS: [(&str, Https); 3] = [
    ("off", Https::Off),
    ("standard", Https::Standard),
    ("strict", Https::Strict),
];
const COOKIES: [(&str, Cookies); 3] = [
    ("allow", Cookies::Allow),
    ("third_party", Cookies::BlockThirdParty),
    ("all", Cookies::BlockAll),
];
const SWITCH: [(&str, bool); 2] = [("off", false), ("on", true)];

fn find<T: Copy>(names: &[(&str, T)], text: &str) -> Option<T> {
    let found = names.iter().find(|(name, _)| *name == text);
    found.map(|(_, value)| *value)
}

fn name<T: PartialEq>(names: &[(&'static str, T)], value: &T) -> &'static str {
    let found = names.iter().find(|(_, other)| other == value);
    found.map_or("", |(name, _)| name)
}

macro_rules! stored {
    ($type:ty, $names:ident) => {
        impl $type {
            /// The name in the profile. Unknown names give nothing.
            pub fn from_name(text: &str) -> Option<Self> {
                find(&$names, text)
            }

            /// Never change these names, profiles have them.
            pub fn name(self) -> &'static str {
                name(&$names, &self)
            }
        }
    };
}
stored!(Blocking, BLOCKING);
stored!(Https, HTTPS);
stored!(Cookies, COOKIES);

impl SiteRules {
    /// Whether nothing is different from the settings.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Reads what [`Self::text`] wrote. Parts of other versions are left out.
    pub fn parse(text: &str) -> Self {
        let mut rules = Self::default();
        for part in text.split_whitespace() {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            let switch = || find(&SWITCH, value);
            match name {
                "off" => rules.off = true,
                "blocking" => rules.blocking = Blocking::from_name(value),
                "https" => rules.https = Https::from_name(value),
                "cookies" => rules.cookies = Cookies::from_name(value),
                "no_scripts" => rules.no_scripts = switch(),
                "hide_fingerprint" => rules.hide_fingerprint = switch(),
                "forget" => rules.forget = switch(),
                _ => {}
            }
        }
        rules
    }

    /// For the profile.
    pub fn text(&self) -> String {
        let switch = |value: Option<bool>| value.map(|on| name(&SWITCH, &on));
        let parts = [
            ("blocking", self.blocking.map(Blocking::name)),
            ("https", self.https.map(Https::name)),
            ("cookies", self.cookies.map(Cookies::name)),
            ("no_scripts", switch(self.no_scripts)),
            ("hide_fingerprint", switch(self.hide_fingerprint)),
            ("forget", switch(self.forget)),
        ];
        let parts = parts
            .into_iter()
            .filter_map(|(name, value)| Some(format!("{name}={}", value?)));
        let off = self.off.then(|| "off".to_owned());
        off.into_iter().chain(parts).collect::<Vec<_>>().join(" ")
    }

    /// The rules that count on this site.
    pub fn with(&self, settings: &Settings) -> Settings {
        let blocking = self.blocking.unwrap_or(settings.blocking);
        if self.off || settings.only_ads {
            return Settings {
                blocking: if self.off { Blocking::Off } else { blocking },
                https: Https::Off,
                cookies: Cookies::Allow,
                no_scripts: false,
                hide_fingerprint: false,
                forget: false,
                strip_tracking: false,
                debounce: false,
                only_ads: settings.only_ads,
            };
        }
        Settings {
            blocking,
            https: self.https.unwrap_or(settings.https),
            cookies: self.cookies.unwrap_or(settings.cookies),
            no_scripts: self.no_scripts.unwrap_or(settings.no_scripts),
            hide_fingerprint: self.hide_fingerprint.unwrap_or(settings.hide_fingerprint),
            forget: self.forget.unwrap_or(settings.forget),
            ..*settings
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_the_profile() {
        let rules = SiteRules {
            off: true,
            blocking: Some(Blocking::Aggressive),
            https: Some(Https::Strict),
            cookies: Some(Cookies::BlockAll),
            no_scripts: Some(true),
            hide_fingerprint: Some(false),
            forget: Some(true),
        };
        assert_eq!(SiteRules::parse(&rules.text()), rules);
        assert_eq!(SiteRules::default().text(), "");
        let odd = SiteRules::parse("new=1 https=soon cookies=all forget");
        assert_eq!(odd.text(), "cookies=all");
    }

    #[test]
    fn a_site_changes_only_what_it_says() {
        let settings = Settings::default();
        assert_eq!(SiteRules::default().with(&settings), settings);
        let rules = SiteRules {
            https: Some(Https::Strict),
            ..SiteRules::default()
        };
        assert_eq!(rules.with(&settings).https, Https::Strict);
        assert_eq!(rules.with(&settings).cookies, Cookies::BlockThirdParty);
        let only_ads = Settings {
            only_ads: true,
            ..settings
        };
        let ads = rules.with(&only_ads);
        assert_eq!((ads.blocking, ads.https), (Blocking::Standard, Https::Off));
        let off = SiteRules { off: true, ..rules }.with(&settings);
        assert_eq!((off.blocking, off.cookies), (Blocking::Off, Cookies::Allow));
    }
}
