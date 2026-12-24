use crate::fold::fold_address;
use crate::history::search_text;
use crate::netscape::{self, Item};
use crate::{Error, Result, Store, Time, clean_title, clean_url, now};
use rusqlite::{Connection, OptionalExtension};

/// The folder shown under the address bar. The two top folders always exist and have no title,
/// because the interface names them in its own language.
pub const TOOLBAR: i64 = 1;
/// The folder for all other bookmarks.
pub const OTHER: i64 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub id: i64,
    pub title: String,
    /// `None` for a folder.
    pub url: Option<String>,
    pub added: Time,
}

impl Store {
    /// Adds a bookmark, or a folder without `url`, at the end of `folder`. Returns its id.
    pub fn add_bookmark(
        &mut self,
        folder: i64,
        title: &str,
        url: Option<&str>,
        time: Time,
    ) -> Result<i64> {
        check_folder(&self.db, folder)?;
        insert(&self.db, folder, title, url, time)
    }

    /// What is in a folder, in order.
    pub fn bookmarks(&self, folder: i64) -> Result<Vec<Bookmark>> {
        let mut query = self.db.prepare(
            "SELECT id, title, url, added FROM bookmarks WHERE parent = ?1 ORDER BY position, id",
        )?;
        let rows = query.query_map([folder], |row| {
            Ok(Bookmark {
                id: row.get(0)?,
                title: row.get(1)?,
                url: row.get(2)?,
                added: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The bookmark of a page, for the star in the address bar.
    pub fn find_bookmark(&self, url: &str) -> Result<Option<i64>> {
        Ok(self
            .db
            .query_row(
                "SELECT id FROM bookmarks WHERE url = ?1 ORDER BY id LIMIT 1",
                [clean_url(url)],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Changes title and address. The address of a folder cannot be set.
    pub fn edit_bookmark(&mut self, id: i64, title: &str, url: Option<&str>) -> Result<()> {
        check_own(id)?;
        let (title, url) = (clean_title(title), url.map(clean_url));
        let address = url.as_deref().map(fold_address).unwrap_or_default();
        let changed = self.db.execute(
            "UPDATE bookmarks SET title = ?2, url = ?3, address = ?4, search = ?5
             WHERE id = ?1 AND (url IS NULL) = (?3 IS NULL)",
            (id, &title, &url, &address, search_text(&title, &address)),
        )?;
        if changed == 0 {
            return Err(Error::Invalid("no such bookmark"));
        }
        Ok(())
    }

    /// Moves a bookmark or folder to place `index` in `folder`, counted without itself.
    pub fn move_bookmark(&mut self, id: i64, folder: i64, index: usize) -> Result<()> {
        check_own(id)?;
        check_folder(&self.db, folder)?;
        let inside: bool = self.db.query_row(
            "WITH RECURSIVE up (id) AS (
                VALUES (?1) UNION SELECT parent FROM bookmarks JOIN up USING (id)
             ) SELECT EXISTS (SELECT 1 FROM up WHERE id = ?2)",
            (folder, id),
            |row| row.get(0),
        )?;
        if inside {
            return Err(Error::Invalid("a folder cannot be moved into itself"));
        }
        let mut order: Vec<i64> = self.bookmarks(folder)?.iter().map(|b| b.id).collect();
        order.retain(|other| *other != id);
        order.insert(index.min(order.len()), id);
        let change = self.db.transaction()?;
        for (position, id) in order.iter().enumerate() {
            change.execute(
                "UPDATE bookmarks SET parent = ?2, position = ?3 WHERE id = ?1",
                (id, folder, position as i64),
            )?;
        }
        change.commit()?;
        Ok(())
    }

    /// Removes a bookmark, or a folder with everything in it.
    pub fn remove_bookmark(&mut self, id: i64) -> Result<()> {
        check_own(id)?;
        self.db
            .execute("DELETE FROM bookmarks WHERE id = ?1", [id])?;
        self.erase()
    }

    /// All bookmarks as an HTML file that every browser can import.
    pub fn export_bookmarks(&self) -> Result<String> {
        let mut out = String::from(netscape::HEAD);
        out.push_str("    <DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Bookmarks bar</H3>\n");
        self.export_folder(TOOLBAR, 1, &mut out)?;
        self.export_folder(OTHER, 0, &mut out)?;
        Ok(out)
    }

    fn export_folder(&self, folder: i64, depth: usize, out: &mut String) -> Result<()> {
        let indent = "    ".repeat(depth);
        if depth > 0 {
            out.push_str(&format!("{indent}<DL><p>\n"));
        }
        for bookmark in self.bookmarks(folder)? {
            netscape::write(&bookmark, depth + 1, out);
            // Each level uses stack, so what is absurdly deep is left out.
            if bookmark.url.is_none() && depth <= netscape::MAX_DEPTH + 1 {
                self.export_folder(bookmark.id, depth + 1, out)?;
            }
        }
        out.push_str(&format!("{indent}</DL><p>\n"));
        Ok(())
    }

    /// Adds the bookmarks from an exported HTML file and returns how many there were. The bar
    /// goes to [`TOOLBAR`], everything else to [`OTHER`]. All or nothing is imported.
    pub fn import_bookmarks(&mut self, html: &str) -> Result<usize> {
        let mut count = 0;
        let change = self.db.transaction()?;
        let mut folders = vec![OTHER];
        for item in netscape::parse(html) {
            let folder = folders.last().copied().unwrap_or(OTHER);
            match item {
                Item::Toolbar => folders.push(TOOLBAR),
                Item::Folder { title, added } => {
                    let time = added.unwrap_or_else(now);
                    folders.push(insert(&change, folder, &title, None, time)?);
                }
                Item::End => {
                    folders.pop();
                }
                Item::Link { title, url, added } => {
                    let time = added.unwrap_or_else(now);
                    insert(&change, folder, &title, Some(&url), time)?;
                    count += 1;
                }
            }
        }
        change.commit()?;
        Ok(count)
    }
}

fn insert(db: &Connection, folder: i64, title: &str, url: Option<&str>, time: Time) -> Result<i64> {
    let (title, url) = (clean_title(title), url.map(clean_url));
    let address = url.as_deref().map(fold_address).unwrap_or_default();
    db.execute(
        "INSERT INTO bookmarks (parent, position, title, url, address, search, added)
         VALUES (
            ?1,
            (SELECT ifnull(max(position), -1) + 1 FROM bookmarks WHERE parent = ?1),
            ?2, ?3, ?4, ?5, ?6
         )",
        (
            folder,
            &title,
            &url,
            &address,
            search_text(&title, &address),
            time,
        ),
    )?;
    Ok(db.last_insert_rowid())
}

fn check_own(id: i64) -> Result<()> {
    match id {
        TOOLBAR | OTHER => Err(Error::Invalid("the top folders cannot be changed")),
        _ => Ok(()),
    }
}

fn check_folder(db: &Connection, id: i64) -> Result<()> {
    let folder = db
        .query_row(
            "SELECT url IS NULL FROM bookmarks WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    match folder {
        Some(true) => Ok(()),
        _ => Err(Error::Invalid("no such folder")),
    }
}
