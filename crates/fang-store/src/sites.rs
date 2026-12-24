use crate::{Error, Result, Store, Time, keys};
use rusqlite::{Connection, OptionalExtension};
use url::Url;

/// What a site can ask for (COR-11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Camera,
    Microphone,
    Location,
    Notifications,
    Popups,
    Usb,
    Bluetooth,
    Serial,
    Hid,
}

impl Permission {
    /// The stored name; do not change it.
    fn name(self) -> &'static str {
        match self {
            Self::Camera => "permission.camera",
            Self::Microphone => "permission.microphone",
            Self::Location => "permission.location",
            Self::Notifications => "permission.notifications",
            Self::Popups => "permission.popups",
            Self::Usb => "permission.usb",
            Self::Bluetooth => "permission.bluetooth",
            Self::Serial => "permission.serial",
            Self::Hid => "permission.hid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Ask,
    Allow,
    Block,
}

const ZOOM: &str = "zoom";
const SHIELDS: &str = "shields";
const AWAKE: &str = "awake";

/// Permissions belong to scheme, host and port: `http://bank.example` must not get what was
/// given to `https://bank.example`.
fn origin(url: &str) -> Result<String> {
    let origin = Url::parse(url).map(|url| url.origin());
    match origin {
        Ok(origin) if origin.is_tuple() => Ok(origin.ascii_serialization()),
        _ => Err(Error::Invalid("the address has no site")),
    }
}

/// Zoom is only a matter of taste, so the host is enough.
fn host(url: &str) -> Result<String> {
    let url = Url::parse(url).ok();
    url.and_then(|url| url.host_str().map(str::to_owned))
        .ok_or(Error::Invalid("the address has no site"))
}

/// Copies the choices per site for a private window, but no permissions: a private window asks
/// again.
pub fn copy(from: &Connection, to: &Connection) -> Result<()> {
    to.execute("DELETE FROM sites", [])?;
    let mut all =
        from.prepare("SELECT site, name, value, changed FROM sites WHERE name IN (?1, ?2, ?3)")?;
    let mut rows = all.query([ZOOM, SHIELDS, AWAKE])?;
    while let Some(row) = rows.next()? {
        let values: (String, String, String, Time) = row.try_into()?;
        to.execute(
            "INSERT INTO sites (site, name, value, changed) VALUES (?1, ?2, ?3, ?4)",
            values,
        )?;
    }
    Ok(())
}

impl Store {
    pub fn permission(&self, url: &str, permission: Permission) -> Result<Decision> {
        let value = self.site_value(&origin(url)?, permission.name())?;
        Ok(match value.as_deref() {
            Some("allow") => Decision::Allow,
            Some("block") => Decision::Block,
            _ => Decision::Ask,
        })
    }

    pub fn set_permission(
        &mut self,
        url: &str,
        permission: Permission,
        decision: Decision,
        now: Time,
    ) -> Result<()> {
        let value = match decision {
            Decision::Ask => None,
            Decision::Allow => Some("allow"),
            Decision::Block => Some("block"),
        };
        self.set_site_value(&origin(url)?, permission.name(), value, now)
    }

    /// Any other setting of a site, for example `shields`.
    pub fn site_setting(&self, url: &str, name: &str) -> Result<Option<String>> {
        self.site_value(&origin(url)?, &format!("setting.{name}"))
    }

    /// `None` removes the setting.
    pub fn set_site_setting(
        &mut self,
        url: &str,
        name: &str,
        value: Option<&str>,
        now: Time,
    ) -> Result<()> {
        self.set_site_value(&origin(url)?, &format!("setting.{name}"), value, now)
    }

    /// Zoom in percent, from the site or else from [`keys::ZOOM`].
    pub fn zoom(&self, url: &str) -> Result<u32> {
        let own = match host(url) {
            Ok(host) => self.site_value(&host, ZOOM)?,
            Err(_) => None,
        };
        let percent = match own.and_then(|text| text.parse().ok()) {
            Some(percent) => percent,
            None => self.setting(&keys::ZOOM)?,
        };
        Ok(percent.clamp(25, 500) as u32)
    }

    /// `None` goes back to the zoom from the settings.
    pub fn set_zoom(&mut self, url: &str, percent: Option<u32>, now: Time) -> Result<()> {
        let value = percent.map(|percent| percent.clamp(25, 500).to_string());
        self.set_site_value(&host(url)?, ZOOM, value.as_deref(), now)
    }

    /// What the shields do differently on a registrable domain. `None` removes it.
    pub fn set_shields(&mut self, site: &str, rules: Option<&str>, now: Time) -> Result<()> {
        self.set_site_value(site, SHIELDS, rules, now)
    }

    /// Whether tabs of the site stay awake, however long nobody looks at them (RAM-03).
    pub fn set_awake(&mut self, url: &str, on: bool, now: Time) -> Result<()> {
        self.set_site_value(&host(url)?, AWAKE, on.then_some("true"), now)
    }

    /// Sites with their own settings, as `(site, name, value)`, for the settings page.
    pub fn sites(&self) -> Result<Vec<(String, String, String)>> {
        let mut query = self
            .db
            .prepare("SELECT site, name, value FROM sites ORDER BY site, name")?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn site_value(&self, site: &str, name: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT value FROM sites WHERE site = ?1 AND name = ?2",
                [site, name],
                |row| row.get(0),
            )
            .optional()?)
    }

    fn set_site_value(
        &mut self,
        site: &str,
        name: &str,
        value: Option<&str>,
        now: Time,
    ) -> Result<()> {
        if let Some(value) = value {
            self.db.execute(
                "INSERT OR REPLACE INTO sites (site, name, value, changed)
                 VALUES (?1, ?2, ?3, ?4)",
                (site, name, value, now),
            )?;
            return Ok(());
        }
        // The row also says that the site was visited.
        let gone = self.db.execute(
            "DELETE FROM sites WHERE site = ?1 AND name = ?2",
            [site, name],
        )?;
        if gone > 0 { self.erase() } else { Ok(()) }
    }
}
