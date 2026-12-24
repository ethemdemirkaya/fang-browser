use crate::downloads::DownloadState;
use crate::{MAX_URL, Result, Store, clean_title, clean_url};
use rusqlite::{Connection, OptionalExtension};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Window {
    /// Index of the tab that is shown.
    pub active: usize,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
    pub tabs: Vec<Tab>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tab {
    pub url: String,
    pub title: String,
    /// In CSS pixels from the top of the page.
    pub scroll: f64,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LastSession {
    /// True when Fang did not close normally, so the person may want to be asked.
    pub crashed: bool,
    pub windows: Vec<Window>,
}

/// Row in `settings` that exists while the browser runs.
const RUNNING: &str = "session.running";

impl Store {
    /// Call once at the start, before [`Self::save_session`]. Returns what was open last time
    /// and marks unfinished downloads as interrupted.
    pub fn begin_session(&mut self) -> Result<LastSession> {
        let windows = self.load_session()?;
        let change = self.db.transaction()?;
        let crashed = change
            .query_row("SELECT 1 FROM settings WHERE key = ?1", [RUNNING], |_| {
                Ok(())
            })
            .optional()?
            .is_some();
        change.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, '')",
            [RUNNING],
        )?;
        change.execute(
            "UPDATE downloads SET state = ?1 WHERE state = ?2",
            (DownloadState::Interrupted, DownloadState::Running),
        )?;
        change.commit()?;
        Ok(LastSession { crashed, windows })
    }

    /// Call when closing normally.
    pub fn end_session(&mut self) -> Result<()> {
        self.db
            .execute("DELETE FROM settings WHERE key = ?1", [RUNNING])?;
        Ok(())
    }

    /// Replaces the saved windows. Call it some seconds after the last change, not at every
    /// scroll step.
    pub fn save_session(&mut self, windows: &[Window]) -> Result<()> {
        let change = self.db.transaction()?;
        delete(&change)?;
        {
            let mut add_window = change.prepare(
                "INSERT INTO windows (active, x, y, width, height, maximized)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut add_tab = change.prepare(
                "INSERT INTO tabs (window, position, url, title, scroll, pinned)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for window in windows {
                let id = add_window.insert((
                    window.active as i64,
                    window.x,
                    window.y,
                    window.width,
                    window.height,
                    window.maximized,
                ))?;
                for (position, tab) in window.tabs.iter().enumerate() {
                    // The tab stays, so that `active` still points to the right one.
                    let url = if tab.url.len() <= MAX_URL {
                        clean_url(&tab.url)
                    } else {
                        "about:blank".into()
                    };
                    // SQLite cannot store NaN as a number.
                    let scroll = if tab.scroll.is_finite() {
                        tab.scroll
                    } else {
                        0.0
                    };
                    let title = clean_title(&tab.title);
                    add_tab.execute((id, position as i64, url, title, scroll, tab.pinned))?;
                }
            }
        }
        change.commit()?;
        Ok(())
    }

    fn load_session(&self) -> Result<Vec<Window>> {
        let mut windows = self.db.prepare(
            "SELECT id, active, x, y, width, height, maximized FROM windows ORDER BY id",
        )?;
        let mut tabs = self.db.prepare(
            "SELECT url, title, scroll, pinned FROM tabs WHERE window = ?1 ORDER BY position",
        )?;
        let mut result = Vec::new();
        let mut rows = windows.query([])?;
        while let Some(row) = rows.next()? {
            let tabs = tabs
                .query_map([row.get::<_, i64>(0)?], |row| {
                    Ok(Tab {
                        url: row.get(0)?,
                        title: row.get(1)?,
                        scroll: row.get(2)?,
                        pinned: row.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let active = usize::try_from(row.get::<_, i64>(1)?).unwrap_or(0);
            result.push(Window {
                active: active.min(tabs.len().saturating_sub(1)),
                x: row.get(2)?,
                y: row.get(3)?,
                width: row.get(4)?,
                height: row.get(5)?,
                maximized: row.get(6)?,
                tabs,
            });
        }
        Ok(result)
    }
}

/// The tabs go with their windows.
pub fn delete(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM windows", [])?;
    Ok(())
}
