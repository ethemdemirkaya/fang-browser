//! Open tabs and where they have been. Knows nothing about windows or drawing.

use crate::app::TabIcon;
use crate::page::{Loaded, Loading, Problem, Step};
use crate::place::Place;
use crate::post::Post;
use crate::storage::TabArea;
use fang_net::{Url, parse_address};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_CLOSED: usize = 25;
/// Steps that one page may add to the history of its tab, and all steps in it.
const MAX_OWN: usize = 50;
pub const MAX_STEPS: usize = 100;
/// Bytes that scripts can keep with them.
const MAX_STATES: usize = 2 << 20;
/// So often scripts may leave their page without the person, in this time.
const MAX_MOVES: usize = 10;
/// Pages set their title soon after they changed their address.
const TITLE_TIME: Duration = Duration::from_secs(1);
const MOVES_TIME: Duration = Duration::from_secs(10);
const ZOOM_STEPS: [u32; 15] = [
    25, 33, 50, 67, 75, 80, 90, 100, 110, 125, 150, 200, 300, 400, 500,
];

/// The next larger or smaller zoom in percent.
pub fn zoom_step(percent: u32, closer: bool) -> u32 {
    let next = if closer {
        ZOOM_STEPS.iter().find(|step| **step > percent)
    } else {
        ZOOM_STEPS.iter().rev().find(|step| **step < percent)
    };
    next.copied().unwrap_or(percent)
}

/// A visited address.
#[derive(Clone)]
struct Entry {
    url: Url,
    /// Where to scroll to when it is shown again.
    scroll: f32,
    sent: Sent,
    /// The page with the form.
    from: Option<Url>,
    /// There is a password in the address.
    secret: bool,
    /// What a script keeps with it.
    state: Option<Arc<str>>,
    /// The request that the page came from. Steps with the same one are the same page.
    document: Option<u64>,
    /// The page added the next step without the person, so the way back does not stop here.
    skip: bool,
}

/// What was sent to get a page.
#[derive(Clone, Default)]
enum Sent {
    /// Only its address.
    #[default]
    Nothing,
    Form(Arc<Post>),
    /// A form that is not kept any more.
    Forgotten,
}

impl Entry {
    fn new(url: Url) -> Self {
        Self {
            url,
            scroll: 0.0,
            sent: Sent::Nothing,
            from: None,
            secret: false,
            state: None,
            document: None,
            skip: false,
        }
    }

    /// Passwords and large forms do not stay in memory once their page is left.
    fn leave(&mut self) {
        if matches!(&self.sent, Sent::Form(post) if post.is_heavy()) {
            self.sent = Sent::Forgotten;
        }
    }
}

/// What happens to files at an address.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Files {
    /// They are saved as the settings say.
    #[default]
    Save,
    /// The person is asked for each of them.
    Ask,
    Refuse,
}

#[derive(Default)]
pub struct Tab {
    /// Stays the same when tabs move. 0 before the tab is in a window.
    pub id: u64,
    /// Visited addresses. Empty for a new tab.
    history: Vec<Entry>,
    at: usize,
    /// The page with the link that led here. Servers and shields treat such visits
    /// differently from typed addresses.
    pub from: Option<Url>,
    /// The running download, if any. Without it, the download stops.
    pub request: Option<Loading>,
    /// The page has to be loaded when the tab is shown, as in tabs from an earlier session.
    waiting: bool,
    /// Whether the download counts as a visit, and then whether the address was typed.
    pub visit: Option<bool>,
    pub loaded: Option<Box<Loaded>>,
    /// The request that `loaded` came from.
    pub shown: Option<u64>,
    pub scroll: f32,
    /// Where to scroll as soon as enough of the page has arrived.
    pub target: Option<f32>,
    pub pinned: bool,
    /// Which drawing an empty tab shows, if they take turns.
    pub drawing: Option<usize>,
    pub icon: Option<TabIcon>,
    /// Title from the last time, until the page is loaded.
    old_title: Box<str>,
    /// The person has just decided to send the form of this address.
    may_send: bool,
    /// What happens if the next address turns out to be a file.
    pub files: Files,
    /// The page that already offered a file without the person.
    offered: Option<u64>,
    /// `sessionStorage` of all sites here.
    pub area: Arc<TabArea>,
    /// The page changed its address after it was loaded.
    stepped: bool,
    /// A new step that is not in the list of visits yet, and the title before it.
    stepped_to: Option<(Url, String, Instant)>,
    /// When scripts took the tab somewhere else without the person.
    moves: Vec<Instant>,
    /// Counts up each time a tab is shown.
    used: u64,
    /// Since when nobody has seen the tab or loaded something in it. `None` while it is shown.
    pub hidden_since: Option<Instant>,
    /// RAM in bytes that the tab gave back when it went to sleep.
    pub saved: Option<u64>,
}

impl Tab {
    fn new(url: Option<Url>) -> Self {
        let mut tab = Self::default();
        if let Some(url) = url {
            tab.go(url);
        }
        tab
    }

    /// A tab from an earlier session. It loads nothing until it is shown.
    pub fn restored(url: Option<Url>, title: &str, scroll: f32, pinned: bool) -> Self {
        let mut tab = Self::new(url);
        if let Some(entry) = tab.history.first_mut() {
            entry.scroll = scroll;
        }
        tab.old_title = title.into();
        tab.pinned = pinned;
        tab.waiting = true;
        tab
    }

    /// The same addresses in a tab that is not loaded, without what sites keep in this one.
    fn copy(&mut self) -> Self {
        self.keep_scroll();
        let mut history = self.history.clone();
        history.iter_mut().for_each(Entry::leave);
        Self {
            history,
            at: self.at,
            pinned: self.pinned,
            waiting: true,
            old_title: self.title().unwrap_or_default().into(),
            ..Self::default()
        }
    }

    pub fn url(&self) -> Option<&Url> {
        self.history.get(self.at).map(|entry| &entry.url)
    }

    /// Whether what is loaded belongs to the current address.
    fn is_current(&self) -> bool {
        let entry = self.history.get(self.at);
        self.loaded.as_ref().is_some_and(|loaded| {
            entry.is_some_and(|entry| match (entry.document, self.shown) {
                (Some(own), Some(shown)) => own == shown,
                _ => entry.url == loaded.url,
            })
        })
    }

    /// How far the page is scrolled, or will be once it is loaded.
    pub fn place(&self) -> f32 {
        if self.is_current() {
            return self.target.unwrap_or(self.scroll);
        }
        self.history.get(self.at).map_or(0.0, |entry| entry.scroll)
    }

    /// Notes the position for the next time this address is shown.
    pub fn keep_scroll(&mut self) {
        let place = self.place();
        if let Some(entry) = self.history.get_mut(self.at) {
            entry.scroll = place;
        }
    }

    /// How many steps the person goes back or forward with one click.
    pub fn next(&self, forward: bool) -> Option<i32> {
        if forward {
            return (self.at + 1 < self.history.len()).then_some(1);
        }
        let before = self.history.get(..self.at)?;
        let at = before.iter().rposition(|entry| !entry.skip)?;
        Some(at as i32 - self.at as i32)
    }

    pub fn can_travel(&self, forward: bool) -> bool {
        self.next(forward).is_some()
    }

    /// Goes some steps back or forward. Returns whether the page there still has to be loaded,
    /// or `None` if there is no such step.
    pub fn travel(&mut self, by: i32) -> Option<bool> {
        let at = self.at.checked_add_signed(by.try_into().ok()?)?;
        if at >= self.history.len() || by == 0 {
            return None;
        }
        self.keep_scroll();
        self.leave();
        self.from = None;
        self.old_title = "".into();
        self.at = at;
        let entry = &self.history[at];
        let is_free = (self.request.as_ref()).is_none_or(|own| Some(own.id) == self.shown);
        let page = self.loaded.as_mut();
        match page.filter(|page| page.problem.is_none()) {
            Some(page) if is_free && self.shown.is_some() && entry.document == self.shown => {
                page.travel(entry.url.clone(), entry.state.as_deref());
                self.stepped = true;
                self.target = Some(entry.scroll);
                Some(false)
            }
            _ => Some(true),
        }
    }

    /// Steps in the history, and what a script kept with this one.
    pub fn steps(&self) -> (u32, Option<Arc<str>>) {
        let entry = self.history.get(self.at);
        let state = entry.and_then(|entry| entry.state.clone());
        (self.history.len() as u32, state)
    }

    /// The page shown here changed its address.
    fn follow_step(&mut self, step: Step, touched: bool, title: &str) {
        let Some(entry) = self.history.get_mut(self.at) else {
            return;
        };
        if entry.document.is_none() || entry.document != self.shown {
            // The tab is already on its way to something else.
            return;
        }
        let secret = entry.secret && entry.url.query() == step.url.query();
        if step.replace {
            (entry.url, entry.state, entry.secret) = (step.url, step.state, secret);
        } else {
            entry.skip = !touched;
            if touched && !secret {
                let new = (step.url.clone(), title.to_owned(), Instant::now());
                self.stepped_to = Some(new);
            }
            self.push(Entry {
                state: step.state,
                document: self.shown,
                secret,
                ..Entry::new(step.url)
            });
            self.limit_steps();
        }
    }

    fn limit_steps(&mut self) {
        let own = |entry: &Entry| entry.document == self.shown;
        if self.history.iter().filter(|entry| own(entry)).count() > MAX_OWN
            && let Some(at) = self.history.iter().position(own)
        {
            self.forget_step(at);
        }
        while self.history.len() > MAX_STEPS && self.at > 0 {
            self.forget_step(0);
        }
        let mut left = MAX_STATES;
        for entry in self.history.iter_mut().rev() {
            let size = entry.state.as_ref().map_or(0, |state| state.len());
            match left.checked_sub(size) {
                Some(rest) => left = rest,
                None => entry.state = None,
            }
        }
    }

    /// A step of the page itself that counts as a visit, as soon as its title is known.
    pub fn take_stepped(&mut self) -> Option<(Url, String)> {
        let title = &self.loaded.as_ref()?.title;
        let is_known =
            |(_, old, at): &mut (Url, String, Instant)| old != title || at.elapsed() > TITLE_TIME;
        let (url, ..) = self.stepped_to.take_if(is_known)?;
        Some((url, title.clone()))
    }

    pub fn go(&mut self, url: Url) {
        let entry = self.history.get_mut(self.at);
        if let Some(entry) = entry.filter(|entry| entry.url == url)
            && matches!(entry.sent, Sent::Nothing)
        {
            entry.state = None;
            return;
        }
        self.push(Entry::new(url));
    }

    fn push(&mut self, entry: Entry) {
        self.keep_scroll();
        self.leave();
        self.history.truncate(self.at + 1);
        self.history.push(entry);
        self.at = self.history.len() - 1;
        self.old_title = "".into();
    }

    fn leave(&mut self) {
        self.may_send = false;
        if let Some(entry) = self.history.get_mut(self.at) {
            entry.leave();
        }
    }

    // Forms.

    /// Goes to the answer to a form. `post` is missing if everything is in the address, and
    /// `secret` says that there is a password in it.
    pub fn submit(&mut self, url: Url, post: Option<Post>, secret: bool) {
        if let Some(post) = post {
            self.push(Entry {
                sent: Sent::Form(Arc::new(post)),
                from: self.from.clone(),
                ..Entry::new(url)
            });
            self.may_send = true;
        } else {
            self.go(url);
            if let Some(entry) = self.history.get_mut(self.at) {
                entry.secret = secret;
            }
        }
    }

    /// Whether scripts may take the tab somewhere else without the person now. Pages could
    /// otherwise send each other around without end.
    pub fn may_move(&mut self) -> bool {
        let now = Instant::now();
        self.moves.retain(|at| now - *at < MOVES_TIME);
        let can = self.moves.len() < MAX_MOVES;
        if can {
            self.moves.push(now);
        }
        can
    }

    /// A script takes the tab somewhere without the person. One file per page may be offered
    /// this way, and never without a question.
    pub fn limit_files(&mut self, visible: bool) {
        self.files = Files::Refuse;
        if visible && self.offered != self.shown {
            self.offered = self.shown;
            self.files = Files::Ask;
        }
    }

    /// The page before this one does not stay in the history. `at` is where it was.
    pub fn forget_step(&mut self, at: usize) {
        if at < self.at {
            self.history.remove(at);
            self.at -= 1;
        }
    }

    /// Where the tab is in its history.
    pub fn step(&self) -> usize {
        self.at
    }

    /// Whether loading this address sends a form again.
    pub fn would_send(&self) -> bool {
        let entry = self.history.get(self.at);
        entry.is_some_and(|entry| matches!(entry.sent, Sent::Form(_)))
    }

    /// Whether the person has to decide before this address is loaded.
    pub fn must_ask(&self) -> bool {
        let entry = self.history.get(self.at);
        entry.is_some_and(|entry| match entry.sent {
            Sent::Nothing => false,
            Sent::Form(_) => !self.may_send,
            Sent::Forgotten => true,
        })
    }

    /// The person wants the form to be sent once more. If it is forgotten, only the address
    /// is loaded.
    pub fn allow_sending(&mut self) {
        if let Some(entry) = self.history.get_mut(self.at) {
            match entry.sent {
                Sent::Form(_) => {
                    self.may_send = true;
                    self.from.clone_from(&entry.from);
                }
                _ => entry.sent = Sent::Nothing,
            }
        }
    }

    /// Asks the person, in place of the page.
    pub fn show_question(&mut self, url: Url) {
        let problem = Problem::Resend(self.would_send());
        self.shown = None;
        self.loaded = Some(Box::new(Loaded::problem(url, problem)));
    }

    /// What to send for the current address, which works only once, and whether there is a
    /// password in the address.
    pub fn take_post(&mut self) -> (Option<Arc<Post>>, bool) {
        let may_send = std::mem::take(&mut self.may_send);
        match self.history.get(self.at) {
            Some(Entry {
                sent: Sent::Form(post),
                secret,
                ..
            }) if may_send => (Some(post.clone()), *secret),
            entry => (None, entry.is_some_and(|entry| entry.secret)),
        }
    }

    /// Whether there is a password in the address, so that it is not written anywhere.
    pub fn is_secret(&self) -> bool {
        self.history.get(self.at).is_some_and(|entry| entry.secret)
    }

    /// The address for the session file.
    pub fn saved_address(&self) -> String {
        let Some(url) = self.url() else {
            return String::new();
        };
        let mut url = url.clone();
        if self.is_secret() {
            url.set_query(None);
        }
        url.into()
    }

    /// The title for the session file. A page can repeat there what was entered.
    pub fn saved_title(&self) -> &str {
        if self.is_secret() {
            return "";
        }
        self.title().unwrap_or_default()
    }

    /// Shows a page that has arrived, or the first part of it.
    pub fn show(&mut self, loaded: Box<Loaded>) {
        self.keep_scroll();
        self.target = self.history.get(self.at).map(|entry| entry.scroll);
        self.shown = self.request.as_ref().map(|request| request.id);
        self.loaded = Some(loaded);
        self.stepped = false;
        // Its other steps were made by the same page, which is back now.
        let old = self.history.get(self.at).and_then(|entry| entry.document);
        for (at, entry) in self.history.iter_mut().enumerate() {
            if at == self.at || old.is_some() && entry.document == old {
                entry.document = self.shown;
            }
        }
    }

    /// Takes over news from the page process. Returns whether the page has just become
    /// complete.
    pub fn update(&mut self) -> bool {
        let Some(loaded) = &mut self.loaded else {
            return false;
        };
        loaded.update();
        let request = self.request.as_ref().map(|request| request.id);
        let is_loading = request.is_some() && request == self.shown;
        if is_loading && !self.stepped {
            self.note_address();
        }
        self.follow_steps();
        let Some(loaded) = self.loaded.as_ref().filter(|_| is_loading) else {
            return false;
        };
        if loaded.complete {
            self.request = None;
            self.old_title = "".into();
        }
        loaded.complete
    }

    /// Takes over the steps that the page has made. This has to come before its other wishes.
    pub fn follow_steps(&mut self) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        let (steps, title) = (loaded.take_steps(), loaded.title.clone());
        let mut touched = loaded.touched;
        if !steps.is_empty() && !self.stepped {
            self.note_address();
        }
        if touched {
            for entry in &mut self.history {
                entry.skip &= entry.document != self.shown;
            }
        }
        for step in steps {
            self.stepped = true;
            let is_new = !step.replace;
            self.follow_step(step, touched, &title);
            touched &= !is_new;
        }
        if let Some(loaded) = &mut self.loaded {
            loaded.touched = touched;
        }
    }

    /// Takes over the address that was loaded in the end.
    fn note_address(&mut self) {
        let Some(loaded) = &self.loaded else { return };
        // Going back must not land on an address that only redirects.
        if let Some(entry) = self.history.get_mut(self.at) {
            if !loaded.posted {
                // Most forms lead to a page of their own, which can be loaded again.
                entry.sent = Sent::Nothing;
            }
            entry.secret &= entry.url.query() == loaded.document.query();
            if entry.url.origin() != loaded.document.origin() {
                entry.state = None;
            }
            entry.url = loaded.document.clone();
        }
    }

    /// The new address was a file, so the tab goes back to what it still shows. Returns `false`
    /// if there is nothing.
    pub fn step_out(&mut self) -> bool {
        self.visit = None;
        self.may_send = false;
        let shown = self.loaded.as_ref().map(|loaded| &loaded.url);
        let shows = |entry: &Entry| Some(&entry.url) == shown;
        if self.history.get(self.at).is_some_and(shows) {
            return true;
        }
        let near = self.at.checked_sub(1);
        let near = near.filter(|at| shown.is_none() || shows(&self.history[*at]));
        let other = || self.history.iter().rposition(shows);
        let found = near.or_else(other);
        if self.at + 1 == self.history.len() {
            self.history.pop();
        }
        self.at = found.unwrap_or(0).min(self.history.len().saturating_sub(1));
        // Pages of the browser itself and others that are not in memory come back.
        self.waiting = shown.is_none() && !self.history.is_empty();
        !self.history.is_empty()
    }

    /// Whether a page is shown, and not a problem or nothing.
    pub fn has_page(&self) -> bool {
        self.loaded
            .as_ref()
            .is_some_and(|loaded| loaded.problem.is_none())
    }

    /// Whether the page still has to be loaded.
    pub fn is_waiting(&self) -> bool {
        self.waiting && self.url().is_some()
    }

    /// RAM in bytes of the page process.
    pub fn memory(&self) -> Option<u64> {
        self.loaded.as_ref()?.memory()
    }

    /// Ends the page process. Address, title, icon and the way back stay, and the page is
    /// loaded at the same place when the tab is shown.
    pub fn sleep(&mut self) {
        self.keep_scroll();
        self.saved = self.memory();
        self.old_title = self.title().unwrap_or_default().into();
        self.loaded = None;
        self.shown = None;
        self.waiting = true;
    }

    /// Notes that the current address is being loaded.
    pub fn start(&mut self, request: Option<Loading>, visit: Option<bool>) {
        self.keep_scroll();
        self.waiting = false;
        self.saved = None;
        self.hidden_since = self.hidden_since.map(|_| Instant::now());
        self.request = request;
        self.visit = visit;
    }

    /// Forgets where the tab was before.
    pub fn forget_history(&mut self) {
        self.keep_scroll();
        self.history = self.history.drain(..).skip(self.at).take(1).collect();
        self.at = 0;
    }

    /// The title, or else the address. `None` for a new tab.
    pub fn title(&self) -> Option<&str> {
        let url = self.url()?;
        match &self.loaded {
            Some(loaded) if loaded.url == *url && !loaded.title.is_empty() => Some(&loaded.title),
            _ if !self.old_title.is_empty() => Some(&self.old_title),
            _ => Some(url.as_str()),
        }
    }
}

/// The tabs of a window. There is always at least one, and pinned tabs come first.
pub struct Tabs {
    list: Vec<Tab>,
    /// The latest value of [`Tab::id`].
    ids: u64,
    active: usize,
    /// Closed tabs and where they were, the latest last.
    closed: Vec<(usize, Tab)>,
    /// The latest value of [`Tab::used`].
    used: u64,
    /// Tabs by last use while Ctrl+Tab is held, and which one is shown.
    cycle: Option<(Vec<usize>, usize)>,
}

impl Tabs {
    pub fn new(url: Option<Url>) -> Self {
        Self::restored(vec![Tab::new(url)], 0)
    }

    /// Starts with these tabs, or with an empty one.
    pub fn restored(mut list: Vec<Tab>, active: usize) -> Self {
        if list.is_empty() {
            list.push(Tab::default());
        }
        let active = active.min(list.len() - 1);
        list[active].used = 1;
        list.sort_by_key(|tab| !tab.pinned);
        for (id, tab) in (1..).zip(&mut list) {
            tab.id = id;
            tab.hidden_since = (tab.used == 0).then(Instant::now);
        }
        Self {
            ids: list.len() as u64,
            active: list.iter().position(|tab| tab.used == 1).unwrap_or(0),
            list,
            closed: Vec::new(),
            used: 1,
            cycle: None,
        }
    }

    /// Adds tabs at the end, without showing them.
    pub fn add(&mut self, tabs: Vec<Tab>) {
        for tab in tabs {
            let at = if tab.pinned {
                self.pinned()
            } else {
                self.list.len()
            };
            self.insert(at, tab);
        }
    }

    pub fn list(&self) -> &[Tab] {
        &self.list
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn current(&self) -> &Tab {
        &self.list[self.active]
    }

    pub fn current_mut(&mut self) -> &mut Tab {
        &mut self.list[self.active]
    }

    pub fn by_request(&self, request: u64) -> Option<usize> {
        self.list
            .iter()
            .position(|tab| tab.request.as_ref().is_some_and(|own| own.id == request))
    }

    /// The tab that shows the answer to this request.
    pub fn by_page(&self, request: u64) -> Option<usize> {
        self.list.iter().position(|tab| tab.shown == Some(request))
    }

    fn pinned(&self) -> usize {
        self.list.iter().take_while(|tab| tab.pinned).count()
    }

    /// Notes that the active tab was used just now.
    fn touch(&mut self) {
        self.used += 1;
        self.list[self.active].used = self.used;
        self.list[self.active].hidden_since = None;
    }

    fn insert(&mut self, at: usize, mut tab: Tab) {
        self.end_cycle();
        self.ids += 1;
        tab.id = self.ids;
        tab.hidden_since = Some(Instant::now());
        self.list.insert(at, tab);
        if at <= self.active && self.list.len() > 1 {
            self.active += 1;
        }
    }

    /// Opens a tab and returns its position. Links open next to the current tab.
    pub fn open(&mut self, url: Option<Url>, background: bool) -> usize {
        let at = if background {
            (self.active + 1).max(self.pinned())
        } else {
            self.list.len()
        };
        self.insert(at, Tab::new(url));
        if !background {
            self.select(at);
        }
        at
    }

    /// Opens a copy next to the tab.
    pub fn duplicate(&mut self, index: usize) {
        if let Some(tab) = self.list.get_mut(index) {
            let mut copy = tab.copy();
            copy.area = Arc::new(tab.area.copy());
            self.insert(index + 1, copy);
            self.select(index + 1);
        }
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut Tab> {
        self.list.get_mut(index)
    }

    fn show(&mut self, index: usize) {
        if index < self.list.len() && index != self.active {
            // Pixels and layout can be made again quickly, so hidden tabs do not keep them.
            let old = &mut self.list[self.active];
            old.hidden_since = Some(Instant::now());
            if let Some(loaded) = &mut old.loaded {
                loaded.rest();
            }
            self.active = index;
            self.list[index].hidden_since = None;
        }
    }

    pub fn select(&mut self, index: usize) {
        self.end_cycle();
        self.show(index);
        self.touch();
    }

    /// Shows the next tab in the strip.
    pub fn step(&mut self, forward: bool) {
        let count = self.list.len();
        let step = if forward { 1 } else { count - 1 };
        self.select((self.active + step) % count);
    }

    /// Shows the tab that was used before this one. Further calls go further back, until
    /// [`Self::end_cycle`].
    pub fn step_recent(&mut self, forward: bool) {
        let (order, at) = self.cycle.take().unwrap_or_else(|| {
            let mut order: Vec<_> = (0..self.list.len()).collect();
            order.sort_by_key(|index| std::cmp::Reverse(self.list[*index].used));
            (order, 0)
        });
        let step = if forward { 1 } else { order.len() - 1 };
        let at = (at + step) % order.len();
        self.show(order[at]);
        self.cycle = Some((order, at));
    }

    /// The keys for [`Self::step_recent`] were released: the shown tab is now the latest.
    pub fn end_cycle(&mut self) {
        if self.cycle.take().is_some() {
            self.touch();
        }
    }

    /// Moves a tab. It cannot leave the pinned tabs or get between them.
    pub fn move_to(&mut self, from: usize, to: usize) {
        if from >= self.list.len() {
            return;
        }
        self.end_cycle();
        let pinned = self.pinned();
        let to = if self.list[from].pinned {
            to.min(pinned - 1)
        } else {
            to.clamp(pinned, self.list.len() - 1)
        };
        self.shift(from, to);
    }

    fn shift(&mut self, from: usize, to: usize) {
        let tab = self.list.remove(from);
        self.list.insert(to, tab);
        self.active = match self.active {
            active if active == from => to,
            active if from < active && active <= to => active - 1,
            active if to <= active && active < from => active + 1,
            active => active,
        };
    }

    pub fn toggle_pin(&mut self, index: usize) {
        self.end_cycle();
        let pinned = self.pinned();
        if let Some(tab) = self.list.get_mut(index) {
            tab.pinned = !tab.pinned;
            // It becomes the last pinned tab, or the first one after them.
            let to = if tab.pinned { pinned } else { pinned - 1 };
            self.shift(index, to);
        }
    }

    /// Closes a tab. Returns `false` if it was the last one, which then stays.
    pub fn close(&mut self, index: usize) -> bool {
        if self.list.len() == 1 {
            return false;
        }
        if index >= self.list.len() {
            return true;
        }
        self.end_cycle();
        let mut tab = self.list.remove(index);
        if tab.url().is_some() {
            if self.closed.len() == MAX_CLOSED {
                self.closed.remove(0);
            }
            self.closed.push((index, tab.copy()));
        }
        if index < self.active || self.active == self.list.len() {
            self.active -= 1;
        }
        self.touch();
        true
    }

    /// The tabs that "close others" or "close to the right" would close. Pinned tabs stay.
    pub fn others(&self, index: usize, only_right: bool) -> Vec<usize> {
        let mut found: Vec<_> = (0..self.list.len()).collect();
        found.retain(|other| {
            !self.list[*other].pinned && *other != index && (*other > index || !only_right)
        });
        found
    }

    /// Closes several tabs and shows `keep`.
    pub fn close_all(&mut self, tabs: &[usize], keep: usize) {
        self.select(keep);
        for index in tabs.iter().rev() {
            self.close(*index);
        }
    }

    pub fn can_reopen(&self) -> bool {
        !self.closed.is_empty()
    }

    /// Brings back the tab that was closed last. It still has to load.
    pub fn reopen(&mut self) -> bool {
        let Some((index, tab)) = self.closed.pop() else {
            return false;
        };
        let pinned = self.pinned();
        let at = if tab.pinned {
            index.min(pinned)
        } else {
            index.clamp(pinned, self.list.len())
        };
        self.insert(at, tab);
        self.select(at);
        true
    }

    /// Forgets closed tabs and what the open ones showed before.
    pub fn forget_history(&mut self) {
        self.closed.clear();
        for tab in &mut self.list {
            tab.forget_history();
        }
    }
}

/// The address that a person typed. `None` if the text is rather meant as a search.
pub fn typed_address(text: &str) -> Option<Url> {
    let text = text.trim();
    if let Some(place) = Place::typed(text) {
        return Some(place.url());
    }
    let lower = text.to_ascii_lowercase();
    let full = lower.starts_with("http://") || lower.starts_with("https://");
    if !text.contains(char::is_whitespace) && (full || looks_like_host(&lower)) {
        // Development servers on this computer rarely have certificates.
        let local = !full && is_local(&lower);
        let address = if local {
            Url::parse(&format!("http://{text}"))
        } else {
            parse_address(text)
        };
        if let Ok(url) = address {
            return Some(url);
        }
    }
    None
}

fn host(text: &str) -> &str {
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let host = &text[..end];
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

fn is_local(text: &str) -> bool {
    let host = host(text);
    host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1" || host == "[::1]"
}

fn looks_like_host(text: &str) -> bool {
    if is_local(text) {
        return true;
    }
    let host = host(text);
    if host.contains(['@', ':']) {
        return false;
    }
    let parts: Vec<_> = host.split('.').collect();
    let last = parts.last().copied().unwrap_or("");
    let numeric = parts.iter().all(|part| part.parse::<u8>().is_ok());
    // "3.14" is a number, "1.2.3.4" is an address.
    let ending = !last.is_empty() && !last.bytes().all(|b| b.is_ascii_digit());
    parts.iter().all(|part| !part.is_empty())
        && parts.len() > 1
        && (ending || (numeric && parts.len() == 4))
}

/// Whether an address may be loaded from the network, bookmarked and remembered.
pub fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// The address as shown when it is not being edited.
pub fn shown_address(url: &Url) -> &str {
    let text = url.as_str();
    let text = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(text);
    match text.strip_suffix('/') {
        Some(host) if !host.contains('/') => host,
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn tells_addresses_from_searches() {
        let check = |text, want| assert_eq!(typed_address(text).unwrap().as_str(), want, "{text}");
        check("example.com", "https://example.com/");
        check(" http://a.b/c?d ", "http://a.b/c?d");
        check("localhost:8080/x", "http://localhost:8080/x");
        check(" Fang://History/ ", "fang://history");
        check("127.0.0.1", "http://127.0.0.1/");
        check("1.2.3.4", "https://1.2.3.4/");
        check("işık.com", "https://xn--ik-hpa7p.com/");
        for search in [
            "3.14",
            "rust",
            "what is example.com",
            "a..b",
            "javascript:alert(1)",
            "a@b.com",
            "hi.",
            "file:///C:/x",
            "fang://nothing",
            "  ",
        ] {
            assert_eq!(typed_address(search), None, "{search}");
        }
    }

    #[test]
    fn shortens_addresses() {
        let check = |text, want| assert_eq!(shown_address(&url(text)), want);
        check("https://example.com/", "example.com");
        check("https://example.com/a/", "example.com/a/");
        check("http://example.com/?q=1", "example.com/?q=1");
    }

    #[test]
    fn remembers_where_a_tab_has_been() {
        let mut tab = Tab::new(None);
        assert!(!tab.can_travel(false) && tab.travel(-1).is_none() && tab.travel(1).is_none());
        for page in [
            "https://a.test",
            "https://b.test",
            "https://b.test",
            "https://c.test",
        ] {
            tab.go(url(page));
        }
        assert_eq!((tab.travel(-1), tab.travel(-1)), (Some(true), Some(true)));
        assert_eq!(tab.url(), Some(&url("https://a.test")));
        assert!(!tab.can_travel(false));
        tab.go(url("https://d.test"));
        assert!(!tab.can_travel(true) && tab.can_travel(false));
    }

    fn tabs(names: &str) -> Tabs {
        let open = |name: char| Tab::new(Some(url(&format!("https://{name}.test"))));
        Tabs::restored(names.chars().map(open).collect(), 0)
    }

    /// The first letter of every host. The active tab is a capital, `|` ends the pinned ones.
    fn names(tabs: &Tabs) -> String {
        let mut text = String::new();
        for (index, tab) in tabs.list().iter().enumerate() {
            let name = tab.url().map_or("-", |url| &url.host_str().unwrap()[..1]);
            text += &if index == tabs.active() {
                name.to_uppercase()
            } else {
                name.to_owned()
            };
            if index + 1 == tabs.pinned() {
                text.push('|');
            }
        }
        text
    }

    #[test]
    fn keeps_the_right_tab_active() {
        let mut tabs = tabs("abc");
        tabs.select(1);
        tabs.close(0);
        assert_eq!(names(&tabs), "Bc");
        tabs.step(true);
        tabs.close(1);
        assert_eq!(names(&tabs), "B");
        assert!(!tabs.close(0));
        assert!(tabs.reopen());
        assert_eq!(names(&tabs), "bC");
        tabs.select(0);
        assert_eq!(tabs.open(None, true), 1);
        assert_eq!(names(&tabs), "B-c");
        tabs.step(false);
        assert_eq!(names(&tabs), "b-C");
        assert!(tabs.reopen() && !tabs.reopen());
        assert_eq!(names(&tabs), "Ab-c");
    }

    #[test]
    fn moves_and_pins_tabs() {
        let mut tabs = tabs("abcd");
        tabs.move_to(0, 2);
        assert_eq!(names(&tabs), "bcAd");
        tabs.move_to(3, 0);
        assert_eq!(names(&tabs), "dbcA");
        tabs.toggle_pin(3);
        tabs.toggle_pin(3);
        assert_eq!(names(&tabs), "Ac|db");
        tabs.move_to(0, 9);
        assert_eq!(names(&tabs), "cA|db");
        tabs.move_to(3, 0);
        assert_eq!(names(&tabs), "cA|bd");
        // Links from a pinned tab open after the pinned ones.
        tabs.select(0);
        tabs.open(None, true);
        assert_eq!(names(&tabs), "Ca|-bd");
        tabs.toggle_pin(0);
        assert_eq!(names(&tabs), "a|C-bd");
    }

    #[test]
    fn closes_groups_but_not_pinned_tabs() {
        let mut tabs = tabs("abcde");
        tabs.toggle_pin(0);
        assert_eq!(tabs.others(2, true), [3, 4]);
        assert_eq!(tabs.others(2, false), [1, 3, 4]);
        tabs.close_all(&[1, 3, 4], 2);
        assert_eq!(names(&tabs), "a|C");
        while tabs.reopen() {}
        assert_eq!(names(&tabs).to_lowercase(), "a|bcde");
    }

    #[test]
    fn goes_through_tabs_by_last_use() {
        let mut tabs = tabs("abcd");
        for index in [3, 1, 2] {
            tabs.select(index);
        }
        tabs.step_recent(true);
        assert_eq!(names(&tabs), "aBcd");
        tabs.step_recent(true);
        assert_eq!(names(&tabs), "abcD");
        tabs.end_cycle();
        tabs.step_recent(true);
        assert_eq!(names(&tabs), "abCd");
        tabs.step_recent(false);
        assert_eq!(names(&tabs), "abcD");
        tabs.step_recent(false);
        assert_eq!(names(&tabs), "Abcd");
        tabs.close(0);
        tabs.step_recent(true);
        assert_eq!(names(&tabs), "bcD");
    }

    #[test]
    fn duplicates_with_the_way_back() {
        let mut tabs = tabs("a");
        tabs.current_mut().go(url("https://b.test"));
        tabs.duplicate(0);
        assert_eq!(names(&tabs), "bB");
        assert!(tabs.current().is_waiting() && tabs.current_mut().travel(-1) == Some(true));
        assert_eq!(names(&tabs), "bA");
        tabs.forget_history();
        assert!(!tabs.current().can_travel(true));
        assert_eq!(names(&tabs), "bA");
    }

    #[test]
    fn restored_tabs_wait() {
        let tab = Tab::restored(Some(url("https://a.test")), "Işık", 70.0, false);
        let pinned = Tab::restored(Some(url("https://b.test")), "", 0.0, true);
        let mut tabs = Tabs::restored(vec![tab, pinned], 0);
        assert_eq!(names(&tabs), "b|A");
        let tab = tabs.current_mut();
        assert!(tab.is_waiting());
        assert_eq!((tab.title(), tab.place()), (Some("Işık"), 70.0));
        // The position is not lost by leaving before the page was loaded.
        tab.go(url("https://c.test"));
        assert_eq!(tab.place(), 0.0);
        tab.travel(-1);
        assert_eq!(tab.place(), 70.0);
        assert_eq!(names(&Tabs::restored(Vec::new(), 5)), "-");
    }

    #[test]
    fn knows_which_tabs_are_hidden() {
        let hidden = |tabs: &Tabs| -> Vec<bool> {
            let tabs = tabs.list().iter();
            tabs.map(|tab| tab.hidden_since.is_some()).collect()
        };
        let mut tabs = tabs("abc");
        assert_eq!(hidden(&tabs), [false, true, true]);
        let before = tabs.list()[1].hidden_since;
        tabs.select(2);
        assert_eq!(hidden(&tabs), [true, true, false]);
        assert_eq!(tabs.list()[1].hidden_since, before);
        tabs.step_recent(true);
        assert_eq!(hidden(&tabs), [false, true, true]);
        tabs.open(None, true);
        assert_eq!(hidden(&tabs), [false, true, true, true]);
        tabs.close(0);
        assert_eq!(hidden(&tabs), [false, true, true]);
        // Loading something counts as being used, but not as being seen.
        let tab = tabs.get_mut(1).unwrap();
        let before = tab.hidden_since;
        tab.start(None, None);
        assert!(tab.hidden_since >= before && tab.hidden_since.is_some());
        tabs.current_mut().start(None, None);
        assert_eq!(hidden(&tabs), [false, true, true]);
    }

    #[test]
    fn zooms_in_steps() {
        assert_eq!(zoom_step(100, true), 110);
        assert_eq!(zoom_step(100, false), 90);
        assert_eq!(zoom_step(107, true), 110);
        assert_eq!((zoom_step(25, false), zoom_step(500, true)), (25, 500));
    }
}
