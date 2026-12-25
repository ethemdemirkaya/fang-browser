//! The browser's own pages, such as `fang://history`.
//!
//! They are drawn by the interface and are not web pages: nothing in them is HTML, and their
//! addresses only choose which one to show. No address can make them do something, and only the
//! address bar and the menus lead to them. Links, redirects and other programs cannot.

use fang_net::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    History,
    Bookmarks,
    Downloads,
    Passwords,
    Settings,
}

impl Place {
    const ALL: [(Self, &str); 5] = [
        (Self::History, "fang://history"),
        (Self::Bookmarks, "fang://bookmarks"),
        (Self::Downloads, "fang://downloads"),
        (Self::Passwords, "fang://passwords"),
        (Self::Settings, "fang://settings"),
    ];

    pub fn url(self) -> Url {
        let found = Self::ALL.iter().find(|(place, _)| *place == self);
        let address = found.map_or("", |(_, address)| address);
        Url::parse(address).expect("the addresses above are valid")
    }

    /// The page that an address of a tab stands for.
    pub fn of(url: &Url) -> Option<Self> {
        Self::typed(url.as_str())
    }

    /// The page that a person asks for.
    pub fn typed(text: &str) -> Option<Self> {
        let text = text.strip_suffix('/').unwrap_or(text);
        let mut all = Self::ALL.iter();
        all.find(|(_, address)| address.eq_ignore_ascii_case(text))
            .map(|(place, _)| *place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_exactly_one_address_per_page() {
        for (place, address) in Place::ALL {
            assert_eq!(place.url().as_str(), address);
            assert_eq!(Place::of(&place.url()), Some(place));
        }
        for other in [
            "fang://history?clear=1",
            "fang://history#x",
            "fang://history/all",
            "https://history",
            "https://a.test/fang://history",
            "fang:history",
        ] {
            assert_eq!(Place::typed(other), None, "{other}");
        }
    }
}
