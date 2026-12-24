//! Known filter lists. Fang does not contain their text, because their licences (GPL and
//! Creative Commons) differ from ours. The program downloads them for the person.

use adblock::lists::{ExpiresInterval, ParseOptions, parse_filter, read_list_metadata};
use std::fmt;
use std::time::Duration;

/// Far above the largest known list.
const MAX_LIST: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct List {
    pub name: &'static str,
    pub url: &'static str,
    /// Where people can read about the list and report problems.
    pub homepage: &'static str,
    pub licence: &'static str,
    /// Used unless a person turns it off.
    pub default: bool,
    /// Also used for people with one of these languages.
    pub languages: &'static [&'static str],
}

pub const LISTS: &[List] = &[
    List {
        name: "EasyList",
        url: "https://easylist.to/easylist/easylist.txt",
        homepage: "https://easylist.to/",
        licence: "GPL-3.0-or-later OR CC-BY-SA-3.0",
        default: true,
        languages: &[],
    },
    List {
        name: "EasyPrivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        homepage: "https://easylist.to/",
        licence: "GPL-3.0-or-later OR CC-BY-SA-3.0",
        default: true,
        languages: &[],
    },
    List {
        name: "EasyList Cookie",
        url: "https://secure.fanboy.co.nz/fanboy-cookiemonster_ubo.txt",
        homepage: "https://easylist.to/",
        licence: "CC-BY-3.0",
        default: false,
        languages: &[],
    },
    List {
        name: "Fanboy Notifications",
        url: "https://secure.fanboy.co.nz/fanboy-notifications.txt",
        homepage: "https://easylist.to/",
        licence: "CC-BY-3.0",
        default: false,
        languages: &[],
    },
    List {
        name: "uBlock filters",
        url: "https://ublockorigin.github.io/uAssets/filters/filters.min.txt",
        homepage: "https://github.com/uBlockOrigin/uAssets",
        licence: "GPL-3.0",
        default: false,
        languages: &[],
    },
    List {
        name: "uBlock Unbreak",
        url: "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt",
        homepage: "https://github.com/uBlockOrigin/uAssets",
        licence: "GPL-3.0",
        default: false,
        languages: &[],
    },
    List {
        name: "AdGuard Turkish",
        url: "https://filters.adtidy.org/extension/ublock/filters/13.txt",
        homepage: "https://github.com/AdguardTeam/AdGuardFilters",
        licence: "GPL-3.0",
        default: false,
        languages: &["tr"],
    },
    List {
        name: "AdGuard Chinese",
        url: "https://filters.adtidy.org/extension/ublock/filters/224.txt",
        homepage: "https://github.com/AdguardTeam/AdGuardFilters",
        licence: "GPL-3.0",
        default: false,
        languages: &["zh"],
    },
    List {
        name: "AdGuard Dutch",
        url: "https://filters.adtidy.org/extension/ublock/filters/8.txt",
        homepage: "https://github.com/AdguardTeam/AdGuardFilters",
        licence: "GPL-3.0",
        default: false,
        languages: &["nl"],
    },
    List {
        name: "AdGuard French",
        url: "https://filters.adtidy.org/extension/ublock/filters/16.txt",
        homepage: "https://github.com/AdguardTeam/AdGuardFilters",
        licence: "GPL-3.0",
        default: false,
        languages: &["fr"],
    },
    List {
        name: "AdGuard German",
        url: "https://filters.adtidy.org/extension/ublock/filters/6.txt",
        homepage: "https://github.com/AdguardTeam/AdGuardFilters",
        licence: "GPL-3.0",
        default: false,
        languages: &["de"],
    },
    List {
        name: "AdGuard Japanese",
        url: "https://filters.adtidy.org/extension/ublock/filters/7.txt",
        homepage: "https://github.com/AdguardTeam/AdGuardFilters",
        licence: "GPL-3.0",
        default: false,
        languages: &["ja"],
    },
    List {
        name: "AdGuard Russian",
        url: "https://filters.adtidy.org/extension/ublock/filters/1.txt",
        homepage: "https://github.com/AdguardTeam/AdGuardFilters",
        licence: "GPL-3.0",
        default: false,
        languages: &["ru", "uk"],
    },
    List {
        name: "AdGuard Spanish/Portuguese",
        url: "https://filters.adtidy.org/extension/ublock/filters/9.txt",
        homepage: "https://github.com/AdguardTeam/AdGuardFilters",
        licence: "GPL-3.0",
        default: false,
        languages: &["es", "pt"],
    },
    List {
        name: "EasyList Italy",
        url: "https://easylist-downloads.adblockplus.org/easylistitaly.txt",
        homepage: "https://easylist.to/",
        licence: "GPL-3.0-or-later OR CC-BY-SA-3.0",
        default: false,
        languages: &["it"],
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListError {
    /// An error page or something else.
    NotAList,
    TooLarge,
    /// Saved rules from another version, or a broken file. Load the lists again.
    DamagedData,
}

impl List {
    /// Whether this list is used when the person did not choose. `locale` is like `tr-TR`.
    pub fn is_default(&self, locale: &str) -> bool {
        let language = locale.split(['-', '_']).next().unwrap_or("");
        self.default || self.languages.contains(&language)
    }
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAList => f.write_str("this is not a filter list"),
            Self::TooLarge => f.write_str("the list is too large"),
            Self::DamagedData => f.write_str("the saved rules cannot be used"),
        }
    }
}

impl std::error::Error for ListError {}

/// For any text with rules, also those that a person writes.
pub(crate) fn check(text: &str) -> Result<(), ListError> {
    if text.len() > MAX_LIST {
        return Err(ListError::TooLarge);
    }
    if text.trim_start().starts_with('<') || text.contains('\0') {
        return Err(ListError::NotAList);
    }
    Ok(())
}

/// For a download. Without this, the login page of a hotel network could remove all rules.
pub fn check_download(text: &str) -> Result<(), ListError> {
    check(text)?;
    let start = text.trim_start_matches(['\u{feff}', ' ', '\r', '\n']);
    if !start.starts_with(['!', '[']) {
        return Err(ListError::NotAList);
    }
    Ok(())
}

/// Whether a line that a person wrote is a filter rule. Comments are not.
pub fn is_rule(line: &str) -> bool {
    !line.contains(char::is_control) && parse_filter(line, false, ParseOptions::default()).is_ok()
}

/// How long the authors want people to wait before the next download.
pub fn update_interval(text: &str) -> Duration {
    let hours = match read_list_metadata(text).expires {
        Some(ExpiresInterval::Hours(hours)) => u64::from(hours),
        Some(ExpiresInterval::Days(days)) => u64::from(days) * 24,
        None => 4 * 24,
    };
    Duration::from_secs(hours.clamp(12, 14 * 24) * 60 * 60)
}
