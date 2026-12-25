//! User names and passwords of sites.

use crate::bytes::{Reader, join};
use crate::{Entry, Error, Id, Kind, Result, Secret, Site, Time, Vault};
use std::fmt;
use zeroize::Zeroizing;

/// An account without its password.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub id: Id,
    pub site: Site,
    /// Can be empty.
    pub user: String,
    pub created: Time,
    /// When the password was changed.
    pub changed: Time,
    pub used: Time,
}

/// User names are private too.
impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Login({})", self.id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoginSecret {
    pub password: Secret,
    /// From other password managers. It can contain anything.
    pub note: Secret,
}

/// Accounts for a page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fitting {
    /// Of exactly this origin, the last used one first.
    pub exact: Vec<Login>,
    /// Of other parts of the same domain.
    pub related: Vec<Login>,
}

/// What to do with a password that was sent to a site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Judgement {
    /// The person does not want passwords of this site to be saved.
    Never,
    /// It is saved like this already.
    Known(Id),
    New,
    /// The account is there, but with another password.
    Changed(Login),
}

impl Login {
    fn read(entry: &Entry) -> Option<Self> {
        let mut about = Reader(&entry.about);
        Some(Self {
            id: entry.id,
            site: Site::parse(&entry.site)?,
            user: about.text()?.to_owned(),
            created: about.time()?,
            changed: about.time()?,
            used: about.time()?,
        })
    }

    fn about(&self) -> Zeroizing<Vec<u8>> {
        let times = [self.created, self.changed, self.used].map(i64::to_le_bytes);
        let [created, changed, used] = &times;
        join(&[self.user.as_bytes(), created, changed, used])
    }
}

impl LoginSecret {
    fn bytes(&self) -> Zeroizing<Vec<u8>> {
        let (password, note) = (self.password.show(), self.note.show());
        join(&[password.as_bytes(), note.as_bytes()])
    }

    fn read(bytes: &[u8]) -> Option<Self> {
        let mut reader = Reader(bytes);
        Some(Self {
            password: reader.text()?.into(),
            note: reader.text()?.into(),
        })
    }
}

impl Vault {
    /// All accounts, sorted by site and user name.
    pub fn logins(&self) -> Vec<Login> {
        let mut all: Vec<_> = self.of(Kind::Password).filter_map(Login::read).collect();
        all.sort_by(|a, b| {
            let key = |login: &Login| (login.site.host().to_owned(), login.user.clone());
            key(a).cmp(&key(b))
        });
        all
    }

    pub fn login(&self, id: Id) -> Result<Login> {
        Login::read(&self.find(Kind::Password, id)?.0).ok_or(Error::Damaged)
    }

    /// What may be offered on a page of this site.
    pub fn fitting(&self, site: &Site) -> Fitting {
        let mut fitting = Fitting::default();
        for login in self.of(Kind::Password).filter_map(Login::read) {
            if login.site == *site {
                fitting.exact.push(login);
            } else if login.site.is_related(site) {
                fitting.related.push(login);
            }
        }
        for list in [&mut fitting.exact, &mut fitting.related] {
            list.sort_by_key(|login| std::cmp::Reverse(login.used));
        }
        fitting
    }

    /// The account and its password for a page of `site`. This checks once more that they belong
    /// together. `related` is for an account that the person has chosen from
    /// [`Fitting::related`].
    pub fn password_for(&self, id: Id, site: &Site, related: bool) -> Result<(Login, Secret)> {
        let login = self.login(id)?;
        let fits = login.site == *site || (related && login.site.is_related(site));
        if !fits {
            return Err(Error::NotAllowed);
        }
        let secret = self.login_secret(id)?;
        Ok((login, secret.password))
    }

    /// For showing, copying and exporting. Ask who is there first.
    pub fn login_secret(&self, id: Id) -> Result<LoginSecret> {
        let bytes = self.secret(Kind::Password, id)?;
        LoginSecret::read(&bytes).ok_or(Error::Damaged)
    }

    fn account(&self, site: &Site, user: &str) -> Option<Login> {
        let mut all = self.of(Kind::Password).filter_map(Login::read);
        all.find(|login| login.site == *site && login.user == user)
    }

    /// Compares what was sent to a site with what is saved.
    ///
    /// Without a user name, `old` tells which account it is: the password that was changed.
    pub fn judge(
        &self,
        site: &Site,
        user: &str,
        password: &Secret,
        old: &Secret,
    ) -> Result<Judgement> {
        if self.is_never(site) {
            return Ok(Judgement::Never);
        }
        if !user.is_empty() {
            return Ok(match self.account(site, user) {
                None => Judgement::New,
                Some(login) if self.login_secret(login.id)?.password == *password => {
                    Judgement::Known(login.id)
                }
                Some(login) => Judgement::Changed(login),
            });
        }
        let exact = self.fitting(site).exact;
        let mut with_old = None;
        for login in &exact {
            let saved = self.login_secret(login.id)?.password;
            if saved == *password {
                return Ok(Judgement::Known(login.id));
            }
            if !old.is_empty() && saved == *old {
                with_old = Some(login.clone());
            }
        }
        // With several accounts and no hint, nobody can know.
        let only = (exact.len() == 1).then(|| exact[0].clone());
        Ok(with_old.or(only).map_or(Judgement::New, Judgement::Changed))
    }

    /// Saves an account. One with the same user name gets the new password and keeps its note.
    pub fn save_login(
        &mut self,
        site: &Site,
        user: &str,
        password: &Secret,
        now: Time,
    ) -> Result<Id> {
        if let Some(login) = self.account(site, user) {
            self.edit_login(login.id, user, password, now)?;
            return Ok(login.id);
        }
        let secret = LoginSecret {
            password: password.clone(),
            note: Secret::default(),
        };
        self.add_login(site, user, &secret, now)
    }

    /// Adds an account that the person typed in. Fails with [`Error::NotAllowed`] if the site
    /// has one with this name.
    pub fn new_login(
        &mut self,
        site: &Site,
        user: &str,
        password: &Secret,
        now: Time,
    ) -> Result<Id> {
        match self.account(site, user) {
            Some(_) => Err(Error::NotAllowed),
            None => self.save_login(site, user, password, now),
        }
    }

    pub(crate) fn add_login(
        &mut self,
        site: &Site,
        user: &str,
        secret: &LoginSecret,
        now: Time,
    ) -> Result<Id> {
        let login = Login {
            id: 0,
            site: site.clone(),
            user: user.to_owned(),
            created: now,
            changed: now,
            used: now,
        };
        let address = site.to_string();
        self.put(
            None,
            Kind::Password,
            &address,
            login.about(),
            &secret.bytes(),
        )
    }

    /// Changes user name and password. Fails with [`Error::NotAllowed`] if the site has another
    /// account with this name.
    pub fn edit_login(&mut self, id: Id, user: &str, password: &Secret, now: Time) -> Result<()> {
        let mut login = self.login(id)?;
        let twin = self.account(&login.site, user);
        if twin.is_some_and(|twin| twin.id != id) {
            return Err(Error::NotAllowed);
        }
        let mut secret = self.login_secret(id)?;
        if secret.password != *password {
            login.changed = now;
            secret.password = password.clone();
        }
        user.clone_into(&mut login.user);
        let address = login.site.to_string();
        let (about, bytes) = (login.about(), secret.bytes());
        self.put(Some(id), Kind::Password, &address, about, &bytes)?;
        Ok(())
    }

    /// Notes that an account was used, for the order of the offers.
    pub fn use_login(&mut self, id: Id, now: Time) -> Result<()> {
        let mut login = self.login(id)?;
        login.used = now;
        self.set_about(Kind::Password, id, login.about())
    }

    /// Never asks again for this site.
    pub fn set_never(&mut self, site: &Site) -> Result<()> {
        if !self.is_never(site) {
            let nothing = Zeroizing::default();
            self.put(None, Kind::Never, &site.to_string(), nothing, &[])?;
        }
        Ok(())
    }

    pub fn is_never(&self, site: &Site) -> bool {
        self.never().any(|(_, never)| never == *site)
    }

    /// The sites whose passwords are not saved. [`Vault::remove`] allows them again.
    pub fn never(&self) -> impl Iterator<Item = (Id, Site)> {
        let entries = self.of(Kind::Never);
        entries.filter_map(|entry| Some((entry.id, Site::parse(&entry.site)?)))
    }
}
