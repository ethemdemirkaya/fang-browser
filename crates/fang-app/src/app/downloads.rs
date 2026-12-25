//! Downloads in the window: the button, the bubble under it, the page with all of them and
//! what the person can do with each.

use super::view::{Panel, rect};
use super::{Action, App, Event, Focus, Inner, Overlay};
use crate::downloads::{Info, News, Reason, Stage, Starter, Transfer, Wanted, shell};
use crate::loader::Loader;
use crate::place::Place;
use crate::strings::strings;
use crate::tabs::shown_address;
use fang_css::Color;
use fang_store::{Download, NewDownload, Time, fold, keys, now};
use fang_ui::{
    Button, DownloadsView, FOLDER, Hit, Look, PAUSE, PLAY, TextField, Type, icons, text_width,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const WIDTH: f32 = 380.0;
const PADDING: f32 = 16.0;
const TITLE: f32 = 46.0;
const FOOT: f32 = 50.0;
const ROW: f32 = 58.0;
/// More room for a question.
const ASK_ROW: f32 = 98.0;
/// Rows in the bubble. The page has all of them.
const RECENT: usize = 5;
const HEADER: f32 = 74.0;
const DAY_ROW: f32 = 44.0;
const CARD: f32 = 78.0;
const ASK_CARD: f32 = 118.0;
const CARD_GAP: f32 = 8.0;
const DAY: Time = 24 * 60 * 60 * 1000;
/// How often the progress is noted for the time after a crash.
const SAVE: Duration = Duration::from_secs(5);
const WARNING: Color = Color::rgb(0xf0b45a);

/// What can be done with one download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Pause,
    /// Also tries again.
    Resume,
    Cancel,
    Keep,
    Open,
    Show,
    CopyLink,
    Remove,
}

struct Entry {
    transfer: Arc<Transfer>,
    /// As it was at the last news.
    info: Info,
    /// Its number in the profile, as soon as it is there.
    row: Arc<OnceLock<i64>>,
    saved: Instant,
    /// Started or used since the start of the program. Others are only on the page.
    recent: bool,
    /// Local time of the start.
    local: Time,
    /// The file is not there any more.
    gone: bool,
}

/// All downloads, the newest first.
#[derive(Default)]
pub struct Downloads {
    list: Vec<Entry>,
    /// Empty for the folder of Windows.
    folder: String,
}

#[derive(Default)]
pub struct DownloadsPage {
    pub search: TextField,
    /// Local time when the page was opened.
    now: Time,
}

/// `12.3 MB`
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit < 2 || value >= 99.95 {
        return format!("{value:.0} {}", UNITS[unit]);
    }
    format!("{value:.1} {}", UNITS[unit]).replace('.', strings().decimal)
}

fn duration(seconds: f64) -> String {
    let seconds = seconds.ceil().min(360_000.0) as u64;
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds.div_ceil(60)),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

fn explain(reason: Reason) -> String {
    let text = strings();
    match reason {
        Reason::Network => text.failed_network.into(),
        Reason::Server(status) => text.failed_server.replace("{}", &status.to_string()),
        Reason::Insecure => text.failed_insecure.into(),
        Reason::Blocked => text.failed_blocked.into(),
        Reason::Full => text.failed_full.into(),
        Reason::Disk => text.failed_disk.into(),
    }
}

impl Entry {
    fn part(&self) -> Option<f32> {
        let total = self.info.total.filter(|total| *total > 0)?;
        Some((self.info.received as f64 / total as f64) as f32)
    }

    /// The line under the name.
    fn status(&self) -> String {
        let (text, info) = (strings(), &self.info);
        let amount = || match info.total {
            Some(total) => format!("{} / {}", size(info.received), size(total)),
            None => size(info.received),
        };
        match info.stage {
            Stage::Running if info.choosing && info.total == Some(info.received) => {
                text.waiting_for_place.into()
            }
            Stage::Running if info.received == 0 && info.path.as_os_str().is_empty() => {
                text.connecting.into()
            }
            Stage::Running => {
                let mut line = amount();
                if info.speed > 0.0 {
                    line += &format!(" · {}/s", size(info.speed as u64));
                    if let Some(total) = info.total {
                        let left = total.saturating_sub(info.received) as f64 / info.speed;
                        line += &format!(" · {}", text.time_left.replace("{}", &duration(left)));
                    }
                }
                line
            }
            Stage::Paused => format!("{} · {}", text.paused, amount()),
            Stage::Asks if info.is_insecure() => text.insecure_file.into(),
            Stage::Asks => text.dangerous_file.into(),
            Stage::Done if self.gone => text.file_gone.into(),
            Stage::Done => size(info.received),
            Stage::Failed(reason) => explain(reason),
            Stage::Canceled => text.canceled.into(),
        }
    }

    /// What is offered for it, the most useful first.
    fn actions(&self) -> Vec<Act> {
        let mut acts = Vec::new();
        let again = self.info.can_retry();
        match self.info.stage {
            Stage::Running => {
                acts.extend((again && !self.is_complete()).then_some(Act::Pause));
                acts.push(Act::Cancel);
            }
            Stage::Paused => {
                acts.extend(again.then_some(Act::Resume));
                acts.push(Act::Cancel);
            }
            Stage::Asks => acts.extend([Act::Cancel, Act::Keep]),
            Stage::Done if self.gone => {}
            Stage::Done => acts.push(Act::Show),
            Stage::Failed(_) | Stage::Canceled => acts.extend(again.then_some(Act::Resume)),
        }
        acts
    }

    fn is_complete(&self) -> bool {
        self.info.total == Some(self.info.received)
    }

    /// Whether a click on the name opens it.
    fn opens(&self) -> bool {
        self.info.stage == Stage::Done && !self.gone
    }

    fn fits(&self, search: &str) -> bool {
        let search = fold(search.trim());
        fold(&self.info.name()).contains(&search) || fold(self.info.url.as_str()).contains(&search)
    }

    fn row_height(&self) -> f32 {
        match self.info.stage {
            Stage::Asks => ASK_ROW,
            _ => ROW,
        }
    }

    fn card_height(&self) -> f32 {
        match self.info.stage {
            Stage::Asks => ASK_CARD,
            _ => CARD,
        }
    }
}

impl App {
    /// The list from earlier sessions.
    pub fn restore_downloads(&mut self, saved: Vec<Download>, folder: String) {
        self.downloads.folder = folder;
        let starter = self.starter();
        for download in saved {
            let row = Arc::new(OnceLock::from(download.id));
            let Some(transfer) = Transfer::restored(starter.clone(), download, Loader::shared())
            else {
                continue;
            };
            let info = transfer.now();
            self.downloads.list.push(Entry {
                info,
                transfer,
                row,
                saved: Instant::now(),
                recent: false,
                local: 0,
                gone: false,
            });
        }
    }

    /// The folder as it is in the settings.
    pub fn folder_setting(&self) -> &str {
        &self.downloads.folder
    }

    /// Another window has changed the folder.
    pub fn follow_folder(&mut self, folder: String) {
        self.downloads.folder = folder;
    }

    pub fn download_folder(&self) -> PathBuf {
        match self.downloads.folder.as_str() {
            "" => shell::standard_folder(),
            folder => folder.into(),
        }
    }

    pub fn starter(&self) -> Starter {
        let send = self.send.clone();
        Starter {
            folder: self.download_folder(),
            ask: self.settings.ask_place,
            send: Arc::new(move |news| send(Event::Download(news))),
        }
    }

    /// Saves what a link or picture of the current page leads to. Only for something that the
    /// person has just done: one click is one file. `ask`: lets the person choose the place.
    pub fn save_link(
        &mut self,
        url: fang_net::Url,
        name: Option<String>,
        picture: bool,
        ask: bool,
    ) {
        let loaded = self.tabs.current().loaded.as_ref();
        let mut source = loaded.map(|loaded| loaded.url.clone());
        if self.tabs.current().is_secret()
            && let Some(source) = &mut source
        {
            source.set_query(None);
        }
        let wanted = Wanted {
            url,
            source,
            name,
            picture,
            log: loaded.map(|loaded| loaded.log.clone()),
        };
        let mut starter = self.starter();
        starter.ask |= ask;
        Transfer::start(starter, wanted, Loader::shared());
    }

    pub fn download_news(&mut self, news: News) {
        match news {
            News::New { transfer, request } => self.new_download(transfer, request),
            News::Changed(id) => {
                let mut list = self.downloads.list.iter_mut();
                let Some(entry) = list.find(|entry| entry.transfer.id == id) else {
                    return;
                };
                let old = std::mem::replace(&mut entry.info, entry.transfer.now());
                let other = old.stage != entry.info.stage || old.path != entry.info.path;
                if other || entry.saved.elapsed() >= SAVE {
                    self.save_download(id);
                }
            }
        }
        let page = matches!(self.inner, Some(Inner::Downloads(_)));
        if page || matches!(self.overlay, Overlay::Downloads) {
            // The mouse may be over something else now.
            self.over = self.find_over();
            self.redraw();
        } else {
            self.redraw_top();
        }
    }

    fn new_download(&mut self, transfer: Arc<Transfer>, request: Option<u64>) {
        let info = transfer.now();
        let id = transfer.id;
        let index = match request {
            Some(request) => self.tabs.by_request(request),
            None => Some(self.tabs.active()),
        };
        let (choosing, name) = (info.choosing, info.name());
        let entry = Entry {
            transfer: transfer.clone(),
            row: self.note_download(&info),
            info,
            saved: Instant::now(),
            recent: true,
            local: 0,
            gone: false,
        };
        self.downloads.list.insert(0, entry);
        let shown = index == Some(self.tabs.active());
        if request.is_some()
            && let Some(index) = index
        {
            self.leave_file(index);
        }
        let idle = matches!(self.overlay, Overlay::None) && self.focus == Focus::Page;
        if choosing {
            self.ask_for_place(id, &name);
        } else if shown && idle {
            self.overlay = Overlay::Downloads;
            self.redraw();
        }
        self.read_downloads();
    }

    /// Writes a new download into the profile. This is the only place that does: later changes
    /// are only written for downloads that got a number here.
    fn note_download(&self, info: &Info) -> Arc<OnceLock<i64>> {
        let row = Arc::new(OnceLock::new());
        let (saved, number) = (info.saved(0), row.clone());
        self.worker.run(move |store| {
            let id = store.add_download(&NewDownload {
                url: &saved.url,
                path: &saved.path,
                total: saved.total,
                started: saved.started,
                validator: &saved.validator,
                source: &saved.source,
                once: saved.once,
            })?;
            let _ = number.set(id);
            Ok(())
        });
        row
    }

    /// The address of a tab turned out to be a file. The tab stays where it was, or closes if
    /// it was opened only for this.
    fn leave_file(&mut self, index: usize) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        if let Some(request) = tab.request.take() {
            request.let_go();
        }
        let opened_for_it = tab.from.is_some();
        if !tab.step_out() && opened_for_it && self.tabs.list().len() > 1 {
            self.tabs.close(index);
            self.shown_tab_changed();
        } else {
            self.sync();
        }
        self.changed();
    }

    fn save_download(&mut self, id: u64) {
        let mut list = self.downloads.list.iter_mut();
        let Some(entry) = list.find(|entry| entry.transfer.id == id) else {
            return;
        };
        entry.saved = Instant::now();
        let (row, saved) = (entry.row.clone(), entry.info.saved(0));
        self.worker.run(move |store| match row.get() {
            Some(id) => store.update_download(&Download { id: *id, ..saved }),
            None => Ok(()),
        });
    }

    /// Looks up what only the disk and the database know.
    pub fn read_downloads(&mut self) {
        let list = self.downloads.list.iter();
        let files: Vec<_> = list
            .map(|entry| {
                let done = entry.info.stage == Stage::Done;
                let path = done.then(|| entry.info.path.clone());
                (entry.transfer.id, entry.info.started, path)
            })
            .collect();
        self.worker.ask(
            move |store| {
                let mut found = Vec::new();
                for (id, started, path) in files {
                    let gone = path.is_some_and(|path| !path.exists());
                    found.push((id, store.local_time(started)?, gone));
                }
                Ok((found, store.local_time(now())?))
            },
            |app, (found, now)| {
                for (id, local, gone) in found {
                    let mut list = app.downloads.list.iter_mut();
                    if let Some(entry) = list.find(|entry| entry.transfer.id == id) {
                        (entry.local, entry.gone) = (local, gone);
                    }
                }
                if let Some(Inner::Downloads(page)) = &mut app.inner {
                    page.now = now;
                }
                app.scroll_by(0.0);
            },
        );
    }

    pub fn is_saved(&self, id: u64) -> bool {
        let mut list = self.downloads.list.iter();
        list.any(|entry| entry.transfer.id == id && entry.opens())
    }

    /// Opens the dialog of Windows on its own thread.
    fn ask_for_place(&mut self, id: u64, name: &str) {
        let Some(window) = &self.window else { return };
        let dialog = rfd::FileDialog::new()
            .set_parent(window)
            .set_directory(self.download_folder())
            .set_file_name(name);
        let send = self.send.clone();
        std::thread::spawn(move || {
            let place = dialog.save_file();
            let answer = move |app: &mut Self| app.place_chosen(id, place);
            send(Event::Answer(Box::new(answer)));
        });
    }

    pub fn place_chosen(&mut self, id: u64, place: Option<PathBuf>) {
        let mut list = self.downloads.list.iter_mut();
        if let Some(entry) = list.find(|entry| entry.transfer.id == id) {
            let wanted = place.is_some();
            entry.transfer.choose(place);
            entry.info = entry.transfer.now();
            if !wanted {
                // It was never wanted, so it is not in the list either.
                self.remove_download(id);
            }
        }
        self.redraw();
    }

    pub fn choose_folder_for_downloads(&mut self) {
        let Some(window) = &self.window else { return };
        let dialog = rfd::FileDialog::new()
            .set_parent(window)
            .set_directory(self.download_folder());
        let send = self.send.clone();
        std::thread::spawn(move || {
            if let Some(folder) = dialog.pick_folder() {
                let answer = move |app: &mut Self| app.set_download_folder(&folder);
                send(Event::Answer(Box::new(answer)));
            }
        });
    }

    pub fn set_download_folder(&mut self, folder: &Path) {
        // Other names cannot be kept as text.
        if let Some(folder) = folder.to_str() {
            self.downloads.folder = folder.to_owned();
            let folder = folder.to_owned();
            self.worker
                .run_setting(move |store| store.set_setting(&keys::DOWNLOAD_FOLDER, &folder));
        }
    }

    pub fn do_download(&mut self, id: u64, act: Act) {
        let mut list = self.downloads.list.iter_mut();
        let Some(entry) = list.find(|entry| entry.transfer.id == id) else {
            return;
        };
        let transfer = entry.transfer.clone();
        entry.recent |= !matches!(act, Act::CopyLink | Act::Remove);
        match act {
            Act::Pause => transfer.pause(),
            Act::Resume => transfer.resume(Loader::shared()),
            Act::Cancel => transfer.cancel(),
            Act::Keep => transfer.keep(),
            Act::Open if entry.opens() => shell::open(&entry.info.path),
            Act::Open => {}
            Act::Show => shell::show(&entry.info.path),
            Act::CopyLink => {
                let address = entry.info.url.to_string();
                self.copy_text(&address);
                return;
            }
            Act::Remove => return self.remove_download(id),
        }
        entry.info = transfer.now();
        self.save_download(id);
        self.redraw();
    }

    /// Takes it off the list. A complete file stays, the rest of others is deleted.
    fn remove_download(&mut self, id: u64) {
        let mut list = self.downloads.list.iter();
        let Some(index) = list.position(|entry| entry.transfer.id == id) else {
            return;
        };
        let entry = self.downloads.list.remove(index);
        entry.transfer.cancel();
        let row = entry.row;
        self.worker.run(move |store| match row.get() {
            Some(id) => store.remove_download(*id),
            None => Ok(()),
        });
        self.scroll_by(0.0);
    }

    /// Empties the list, except for what is not finished yet.
    pub fn clear_downloads(&mut self, since: Time) {
        let list = self.downloads.list.iter();
        let old = list.filter(|entry| {
            let finished = matches!(
                entry.info.stage,
                Stage::Done | Stage::Failed(_) | Stage::Canceled
            );
            finished && entry.info.started >= since
        });
        let old: Vec<_> = old.map(|entry| entry.transfer.id).collect();
        old.into_iter().for_each(|id| self.remove_download(id));
    }

    /// The program ends. What is not finished can go on after the next start.
    pub fn finish_downloads(&mut self) {
        let ids: Vec<_> = self.downloads.list.iter().map(|e| e.transfer.id).collect();
        for entry in &mut self.downloads.list {
            entry.transfer.stop();
            entry.info = entry.transfer.now();
        }
        ids.into_iter().for_each(|id| self.save_download(id));
    }

    /// Whether nobody could continue a download after the end of the program, because the list
    /// is forgotten.
    pub fn forgets_downloads(&self) -> bool {
        self.private || self.temporary || self.settings.clear_on_exit
    }

    /// How many downloads the end of the program would delete.
    pub fn lost_downloads(&self) -> usize {
        if !self.forgets_downloads() {
            return 0;
        }
        let unfinished = |entry: &&Entry| {
            matches!(
                entry.info.stage,
                Stage::Running | Stage::Paused | Stage::Asks
            )
        };
        self.downloads.list.iter().filter(unfinished).count()
    }

    /// Leaves only complete files behind.
    pub fn drop_downloads(&mut self) {
        // A file can get its name in the last moment. All threads have to be done before
        // anything is deleted, because the name of a canceled file may belong to another now.
        for entry in &self.downloads.list {
            entry.transfer.settle_now();
        }
        for entry in &self.downloads.list {
            let info = entry.transfer.now();
            if info.stage != Stage::Done && !info.path.as_os_str().is_empty() {
                crate::downloads::file::discard(&info.path);
            }
        }
    }

    pub fn open_downloads(&mut self) {
        self.overlay = Overlay::Downloads;
        self.read_downloads();
        self.redraw();
    }

    pub fn downloads_view(&self) -> Option<DownloadsView> {
        let list = &self.downloads.list;
        if !list.iter().any(|entry| entry.recent) {
            return None;
        }
        let running = || {
            list.iter()
                .filter(|entry| entry.info.stage == Stage::Running)
        };
        // A file without a known size counts as half of what is there already.
        let sizes = running().map(|entry| {
            let received = entry.info.received as f64;
            (
                received,
                entry.info.total.map_or(received * 2.0, |all| all as f64),
            )
        });
        let (done, all) = sizes.fold((0.0, 0.0), |sum, next| (sum.0 + next.0, sum.1 + next.1));
        let progress = if all > 0.0 { (done / all) as f32 } else { 0.0 };
        let alert = |entry: &Entry| {
            entry.recent && matches!(entry.info.stage, Stage::Asks | Stage::Failed(_))
        };
        Some(DownloadsView {
            progress: running().next().map(|_| progress),
            alert: list.iter().any(alert),
            open: matches!(self.overlay, Overlay::Downloads),
        })
    }

    /// Buttons at the right end of a row. Returns where they start.
    fn download_icons(&self, entry: &Entry, (end, y): (f32, f32), panel: &mut Panel) -> f32 {
        let mut x = end;
        let acts = entry.actions();
        for act in acts
            .iter()
            .rev()
            .filter(|_| entry.info.stage != Stage::Asks)
        {
            let icon = match act {
                Act::Pause => PAUSE,
                Act::Resume if entry.info.stage == Stage::Paused => PLAY,
                Act::Resume => icons::RELOAD,
                Act::Show => FOLDER,
                _ => icons::STOP,
            };
            x -= 30.0;
            let action = Action::Download(entry.transfer.id, *act);
            panel.icon(rect(x, y, 26.0, 26.0), icon, 0, action);
        }
        x
    }

    /// The two answers for a file that can do harm. Deleting is the easy one.
    fn download_question(&self, entry: &Entry, (x, y): (f32, f32), panel: &mut Panel) {
        let (text, id) = (strings(), entry.transfer.id);
        let width = self.button_width(text.discard);
        let area = rect(x, y, width, 30.0);
        panel.button(
            area,
            text.discard,
            Button::Primary,
            Action::Download(id, Act::Cancel),
        );
        let area = rect(x + width + 8.0, y, self.button_width(text.keep), 30.0);
        panel.button(
            area,
            text.keep,
            Button::Plain,
            Action::Download(id, Act::Keep),
        );
    }

    fn download_status<'a>(
        &self,
        entry: &'a Entry,
        area: fang_layout::Rect,
        panel: &mut Panel<'a>,
    ) {
        let status = entry.status();
        if matches!(entry.info.stage, Stage::Asks | Stage::Failed(_)) {
            let (kind, color) = (Type::Small, WARNING);
            let text = status.into();
            panel.add(area, Look::Colored { text, kind, color }, None);
        } else {
            panel.dim(area, status);
        }
    }

    pub fn downloads_bubble<'a>(&'a self, panel: &mut Panel<'a>) {
        let text = strings();
        let recent = self.downloads.list.iter().filter(|entry| entry.recent);
        let mut recent: Vec<_> = recent.take(RECENT).collect();
        let height = |rows: &[&Entry]| {
            TITLE + rows.iter().map(|entry| entry.row_height()).sum::<f32>() + FOOT
        };
        let (left, top) = self.menu_place(Hit::Downloads);
        let room = self.size.1 - top - 8.0;
        while recent.len() > 1 && height(&recent) > room {
            recent.pop();
        }
        let width = WIDTH.min(self.size.0 - 16.0);
        let x = (left + 28.0 - width).max(8.0);
        panel.add(rect(x, top, width, height(&recent)), Look::Box, None);
        let area = rect(x + PADDING, top + 8.0, width - 60.0, 30.0);
        panel.text(area, text.recent_downloads, Type::Heading);
        let close = rect(x + width - 38.0, top + 10.0, 26.0, 26.0);
        panel.icon(close, icons::STOP, 0, Action::Cancel);
        let mut y = top + TITLE;
        for entry in recent {
            let tall = entry.row_height();
            let action = Action::Download(entry.transfer.id, Act::Open);
            let area = rect(x + 6.0, y, width - 12.0, tall - 2.0);
            panel.add(area, Look::Row, entry.opens().then_some(action));
            let end = x + width - 12.0;
            let end = self.download_icons(entry, (end, y + 14.0), panel);
            let (left, room) = (x + PADDING, end - x - PADDING - 8.0);
            let name = Look::File(entry.info.name().into());
            panel.add(rect(left, y + 6.0, room, 20.0), name, None);
            self.download_status(entry, rect(left, y + 28.0, room, 16.0), panel);
            if matches!(entry.info.stage, Stage::Running | Stage::Paused)
                && let Some(part) = entry.part()
            {
                let bar = rect(left, y + 48.0, room, 3.0);
                panel.add(bar, Look::Progress(part), None);
            }
            if entry.info.stage == Stage::Asks {
                self.download_question(entry, (left, y + 54.0), panel);
            }
            y += tall;
        }
        panel.add(rect(x, y, width, 1.0), Look::Line, None);
        let area = rect(x + 6.0, y + 7.0, width - 12.0, FOOT - 14.0);
        let action = Action::Show(Place::Downloads);
        panel.add(area, Look::Row, Some(action));
        let area = rect(x + PADDING, y + 7.0, width - 2.0 * PADDING, FOOT - 14.0);
        panel.text(area, text.all_downloads, Type::Normal);
    }

    /// The downloads that fit the search, with their place and whether a day starts there.
    fn download_cards<'a>(
        &'a self,
        page: &DownloadsPage,
    ) -> impl Iterator<Item = (f32, bool, &'a Entry)> {
        let (mut y, mut day) = (HEADER, None);
        let search = page.search.text().to_owned();
        let list = self.downloads.list.iter();
        list.filter(move |entry| entry.fits(&search))
            .map(move |entry| {
                let first = day.replace(entry.local.div_euclid(DAY)) != day;
                if first {
                    y += DAY_ROW;
                }
                let place = y;
                y += entry.card_height() + CARD_GAP;
                (place, first, entry)
            })
    }

    pub fn downloads_height(&self, page: &DownloadsPage) -> f32 {
        let last = self.download_cards(page).last();
        last.map_or(HEADER, |(y, _, entry)| y + entry.card_height()) + 24.0
    }

    pub fn downloads_panel<'a>(&'a self, page: &'a DownloadsPage, panel: &mut Panel<'a>) {
        let text = strings();
        let (x, width) = self.column();
        let view = self.viewport().height;
        let scroll = self.tabs.current().scroll;
        let mut empty = true;
        for (y, first, entry) in self.download_cards(page) {
            empty = false;
            let (y, tall) = (y - scroll, entry.card_height());
            if y > view + DAY_ROW {
                break;
            }
            if first && y > HEADER - DAY_ROW {
                let area = rect(x, y - DAY_ROW + 8.0, width, DAY_ROW - 8.0);
                let name = super::history::day_name(entry.local, page.now, text);
                panel.text(area, name, Type::Heading);
            }
            if y + tall < HEADER {
                continue;
            }
            panel.add(rect(x, y, width, tall), Look::Card, None);
            let id = entry.transfer.id;
            let area = rect(x + width - 38.0, y + 10.0, 26.0, 26.0);
            if entry.info.stage != Stage::Asks {
                let act = match entry.info.stage {
                    Stage::Running | Stage::Paused => Act::Cancel,
                    _ => Act::Remove,
                };
                panel.icon(area, icons::STOP, 0, Action::Download(id, act));
            }
            // The cross is there already.
            let acts = entry.actions().into_iter();
            let mut end = area.x - 8.0;
            for act in acts.filter(|act| !matches!(act, Act::Cancel | Act::Keep)) {
                let label = match act {
                    Act::Pause => text.pause,
                    Act::Show => text.show_in_folder,
                    _ if entry.info.stage == Stage::Paused => text.resume,
                    _ => text.retry,
                };
                let wide = self.button_width(label);
                end -= wide;
                let area = rect(end, y + 9.0, wide, 28.0);
                panel.button(area, label, Button::Plain, Action::Download(id, act));
            }
            let (left, room) = (x + PADDING, end - x - PADDING - 12.0);
            let name = entry.info.name();
            let wide = text_width(&self.fonts, Type::Normal, &name).min(room) + 1.0;
            let area = rect(left, y + 10.0, wide, 24.0);
            if entry.opens() {
                let row = rect(left - 6.0, y + 10.0, wide + 12.0, 26.0);
                let action = Action::Download(id, Act::Open);
                panel.add(row, Look::Row, Some(action));
            }
            panel.add(area, Look::File(name.into()), None);
            let room = width - 2.0 * PADDING;
            let area = rect(left, y + 34.0, room, 16.0);
            panel.dim(area, shown_address(&entry.info.url));
            self.download_status(entry, rect(left, y + 52.0, room, 16.0), panel);
            if matches!(entry.info.stage, Stage::Running | Stage::Paused)
                && let Some(part) = entry.part()
            {
                let bar = rect(left, y + tall - 7.0, room, 3.0);
                panel.add(bar, Look::Progress(part), None);
            }
            if entry.info.stage == Stage::Asks {
                self.download_question(entry, (left, y + 76.0), panel);
            }
        }
        if empty {
            let note = if page.search.text().trim().is_empty() {
                text.no_downloads
            } else {
                text.nothing_found
            };
            panel.dim(rect(x + 12.0, HEADER + 8.0, width, 36.0), note);
        }

        self.inner_header(text.downloads, HEADER - 6.0, panel);
        let button = self.button_width(text.clear_list);
        let mut end = x + width - button;
        let area = rect(end, 20.0, button, 32.0);
        panel.button(area, text.clear_list, Button::Plain, Action::ClearList);
        let left = x + text_width(&self.fonts, Type::Title, text.downloads) + 24.0;
        let button = self.button_width(text.open_folder);
        if end - button - 160.0 > left {
            end -= button + 8.0;
            let area = rect(end, 20.0, button, 32.0);
            panel.button(
                area,
                text.open_folder,
                Button::Plain,
                Action::OpenDownloadFolder,
            );
        }
        let area = rect(left, 20.0, end - left - 12.0, 32.0);
        panel.field(
            area,
            &page.search,
            text.search_downloads,
            Focus::Search,
            self.focus,
        );
    }

    #[cfg(test)]
    pub fn download_infos(&self) -> Vec<(u64, Info)> {
        let list = self.downloads.list.iter();
        list.map(|entry| (entry.transfer.id, entry.transfer.now()))
            .collect()
    }

    #[cfg(test)]
    pub fn download_lines(&self) -> Vec<String> {
        let list = self.downloads.list.iter();
        list.map(|entry| format!("{}: {}", entry.info.name(), entry.status()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_sizes_and_times() {
        let point = strings().decimal;
        for (bytes, wanted) in [
            (0, "0 B".to_owned()),
            (999, "999 B".to_owned()),
            (1000, "1 KB".to_owned()),
            (1_572_864, format!("1{point}5 MB")),
            (1_047_000_000, "998 MB".to_owned()),
            (1_073_741_824, format!("1{point}0 GB")),
            (u64::MAX, "16777216 TB".to_owned()),
        ] {
            assert_eq!(size(bytes), wanted);
        }
        for (seconds, wanted) in [(0.2, "1 s"), (61.0, "2 min"), (3700.0, "1 h 1 min")] {
            assert_eq!(duration(seconds), wanted);
        }
        assert_eq!(duration(f64::INFINITY), "100 h 0 min");
    }
}
