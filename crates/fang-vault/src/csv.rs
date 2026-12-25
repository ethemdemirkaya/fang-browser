//! Passwords as a table, in the format of Chrome, Brave and Edge:
//! `name,url,username,password,note`. Other browsers use other orders and more columns, but the
//! same names, so the first line decides.

use crate::{LoginSecret, Result, Secret, Site, Time, Vault};
use zeroize::Zeroizing;

const HEAD: &str = "name,url,username,password,note\r\n";

/// The file is not a table of passwords. This never says what was in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CsvError;

/// What came of an import.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Import {
    pub added: usize,
    /// They were there already.
    pub same: usize,
    /// Saved with another password, which was kept.
    pub kept: usize,
    /// No web address or no password.
    pub skipped: usize,
}

/// One line of a file. Without an address of the web it is `None`.
pub type Row = Option<(Site, String, LoginSecret)>;

/// Reads a whole file before anything is saved.
pub fn parse(text: &str) -> std::result::Result<Vec<Row>, CsvError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = Lines(text);
    let head = lines.next().ok_or(CsvError)??;
    let column = |names: &[&str]| {
        head.iter().position(|cell| {
            let cell = cell.trim().to_ascii_lowercase();
            names.contains(&cell.as_str())
        })
    };
    let url = column(&["url", "login_uri", "website"]).ok_or(CsvError)?;
    let user = column(&["username", "login_username", "user"]).ok_or(CsvError)?;
    let password = column(&["password", "login_password"]).ok_or(CsvError)?;
    let note = column(&["note", "notes"]);
    let mut rows = Vec::new();
    for line in lines {
        let line = line?;
        let cell = |at: usize| line.get(at).map_or("", |cell| cell.as_str());
        if line.len() == 1 && cell(0).is_empty() {
            continue;
        }
        let secret = LoginSecret {
            password: cell(password).into(),
            note: note.map_or("", cell).into(),
        };
        let site = Site::parse(cell(url)).filter(|_| !secret.password.is_empty());
        rows.push(site.map(|site| (site, cell(user).to_owned(), secret)));
    }
    Ok(rows)
}

/// Saves what is not there yet. Nothing that is saved already changes.
pub fn import(vault: &mut Vault, rows: &[Row], now: Time) -> Result<Import> {
    let mut known = std::collections::HashMap::new();
    for login in vault.logins() {
        known.insert((login.site.to_string(), login.user), login.id);
    }
    let mut import = Import::default();
    for row in rows {
        let Some((site, user, secret)) = row else {
            import.skipped += 1;
            continue;
        };
        let place = (site.to_string(), user.clone());
        match known.get(&place) {
            Some(id) if vault.login_secret(*id)?.password == secret.password => import.same += 1,
            Some(_) => import.kept += 1,
            None => {
                let id = vault.add_login(site, user, secret, now)?;
                known.insert(place, id);
                import.added += 1;
            }
        }
    }
    Ok(import)
}

/// All passwords in plain text. Ask who is there first, and warn.
pub fn export(vault: &Vault) -> Result<Secret> {
    let mut rows = Vec::new();
    for login in vault.logins() {
        let secret = vault.login_secret(login.id)?;
        rows.push((login, secret));
    }
    let size = rows.iter().map(|(login, secret)| {
        let texts = [&login.user, secret.password.show(), secret.note.show()];
        let texts: usize = texts.iter().map(|text| 2 * text.len() + 3).sum();
        2 * login.site.address().len() + texts + 10
    });
    // Reserved at once, so that no old copies stay in memory.
    let mut text = String::with_capacity(HEAD.len() + size.sum::<usize>());
    text.push_str(HEAD);
    for (login, secret) in &rows {
        let cells = [
            login.site.host(),
            login.site.address(),
            &login.user,
            secret.password.show(),
            secret.note.show(),
        ];
        for (index, cell) in cells.into_iter().enumerate() {
            if index > 0 {
                text.push(',');
            }
            push_cell(&mut text, cell);
        }
        text.push_str("\r\n");
    }
    Ok(text.into())
}

fn push_cell(text: &mut String, cell: &str) {
    let special = |c| matches!(c, ',' | '"' | '\r' | '\n');
    if !cell.contains(special) && cell.trim() == cell {
        text.push_str(cell);
        return;
    }
    text.push('"');
    for part in cell.chars() {
        if part == '"' {
            text.push('"');
        }
        text.push(part);
    }
    text.push('"');
}

type Cell = Zeroizing<String>;

/// The lines of a table. A quoted cell can contain commas and line breaks.
struct Lines<'a>(&'a str);

impl Iterator for Lines<'_> {
    type Item = std::result::Result<Vec<Cell>, CsvError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let mut line = Vec::new();
        loop {
            let Some((cell, rest)) = cell(self.0) else {
                self.0 = "";
                return Some(Err(CsvError));
            };
            line.push(cell);
            if let Some(rest) = rest.strip_prefix(',') {
                self.0 = rest;
                continue;
            }
            let rest = rest.strip_prefix('\r').unwrap_or(rest);
            self.0 = rest.strip_prefix('\n').unwrap_or(rest);
            return Some(Ok(line));
        }
    }
}

/// One cell, and what follows it: a comma, a line break or nothing.
fn cell(text: &str) -> Option<(Cell, &str)> {
    let Some(quoted) = text.strip_prefix('"') else {
        let end = text.find([',', '\r', '\n']).unwrap_or(text.len());
        return Some((Zeroizing::new(text[..end].to_owned()), &text[end..]));
    };
    let mut end = 0;
    loop {
        end += quoted[end..].find('"')?;
        // Two quotes are one quote of the text.
        if quoted[end + 1..].starts_with('"') {
            end += 2;
            continue;
        }
        let mut cell = Zeroizing::new(String::with_capacity(end));
        let mut parts = quoted[..end].split("\"\"");
        cell.push_str(parts.next()?);
        for part in parts {
            cell.push('"');
            cell.push_str(part);
        }
        let rest = &quoted[end + 1..];
        let fits = rest.is_empty() || rest.starts_with([',', '\r', '\n']);
        return fits.then_some((cell, rest));
    }
}
