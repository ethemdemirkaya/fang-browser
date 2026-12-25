//! Keeps connections open between requests.

use crate::error::{Error, Result};
use crate::h2;
use crate::request::Cancel;
use crate::site::Site;
use crate::stream::{POLL, Stream};
use std::collections::{HashMap, VecDeque};
use std::io::BufReader;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use url::Url;

/// Connections of different top-level sites are never shared. A server could use a
/// shared connection to follow a person from site to site.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub top: Site,
    /// Number of the [`crate::route::Route`].
    pub route: u32,
}

impl Key {
    pub fn new(url: &Url, top: Site, route: u32) -> Self {
        Self {
            secure: url.scheme() == "https",
            host: url.host_str().unwrap_or("").into(),
            port: url.port_or_known_default().unwrap_or(443),
            top,
            route,
        }
    }
}

pub(crate) type Connection = BufReader<Stream>;

#[derive(Clone, Debug)]
pub struct PoolLimits {
    /// Connections in use at the same time for one origin.
    pub per_origin: usize,
    /// Connections in use at the same time.
    pub active: usize,
    /// Open connections that wait for the next request.
    pub idle: usize,
    pub idle_time: Duration,
}

impl Default for PoolLimits {
    fn default() -> Self {
        Self {
            per_origin: 6,
            active: 32,
            idle: 12,
            idle_time: Duration::from_secs(30),
        }
    }
}

/// Remembered hosts without HTTP/2. Forgetting one only costs a little time.
const MAX_OLD: usize = 200;
const MAX_SHARED: usize = 16;

pub(crate) struct Pool {
    limits: PoolLimits,
    state: Mutex<State>,
    freed: Condvar,
}

#[derive(Default)]
struct State {
    /// Oldest first.
    idle: Vec<Idle>,
    active: HashMap<Key, usize>,
    /// HTTP/2 connections, oldest first. Each serves many requests at the same time.
    shared: Vec<(Key, Arc<h2::Connection>)>,
    /// Secure hosts that are known to speak only HTTP/1.1.
    old: VecDeque<Key>,
}

struct Idle {
    key: Key,
    connection: Connection,
    since: Instant,
    /// It was opened early and has not served any request yet.
    unused: bool,
}

/// How a request can go on.
pub(crate) enum Turn<'a> {
    Shared(Arc<h2::Connection>),
    Slot(Slot<'a>),
}

impl Pool {
    pub fn new(limits: PoolLimits) -> Self {
        Self {
            limits,
            state: Mutex::default(),
            freed: Condvar::new(),
        }
    }

    /// Waits for a connection, or for permission to open one. The slot holds an open one
    /// if there is one, unless `fresh` asks for a new one.
    pub fn turn(
        &self,
        key: &Key,
        fresh: bool,
        cancel: &Cancel,
        deadline: Instant,
    ) -> Result<Turn<'_>> {
        let mut state = self.state();
        loop {
            cancel.check()?;
            state.drop_old(self.limits.idle_time);
            if let Some((_, found)) = state.shared.iter().find(|(other, _)| other == key) {
                return Ok(Turn::Shared(found.clone()));
            }
            // The first connection shows if one is enough. Until then others wait.
            let limit = if key.secure && !state.old.contains(key) {
                1
            } else {
                self.limits.per_origin
            };
            let here = state.active.get(key).copied().unwrap_or(0);
            let all: usize = state.active.values().sum();
            if here < limit && all < self.limits.active {
                break;
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            state = self
                .freed
                .wait_timeout(state, POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *state.active.entry(key.clone()).or_default() += 1;
        let mut connection = None;
        while !fresh && connection.is_none() {
            let Some(at) = state.idle.iter().rposition(|idle| idle.key == *key) else {
                break;
            };
            let mut found = state.idle.remove(at).connection;
            connection = found.get_mut().is_quiet().then_some(found);
        }
        drop(state);
        Ok(Turn::Slot(Slot {
            pool: self,
            key: key.clone(),
            connection,
        }))
    }

    pub fn share(&self, key: &Key, connection: Arc<h2::Connection>) {
        let mut state = self.state();
        if state.shared.len() >= MAX_SHARED {
            // It still finishes the requests that it has.
            state.shared.remove(0).1.close();
        }
        state.shared.push((key.clone(), connection));
        drop(state);
        self.freed.notify_all();
    }

    pub fn mark_old(&self, key: &Key) {
        let mut state = self.state();
        if !state.old.contains(key) {
            if state.old.len() == MAX_OLD {
                state.old.pop_front();
            }
            state.old.push_back(key.clone());
        }
        drop(state);
        self.freed.notify_all();
    }

    pub fn close_idle(&self) {
        let mut state = self.state();
        state.idle = Vec::new();
        state.shared.retain(|(_, connection)| {
            let idle = connection.is_idle();
            if idle {
                connection.close();
            }
            !idle
        });
    }

    pub fn idle(&self) -> usize {
        let mut state = self.state();
        state.drop_old(self.limits.idle_time);
        let shared = state.shared.iter().filter(|(_, shared)| shared.is_idle());
        state.idle.len() + shared.count()
    }

    /// Whether a request could use an open connection, or one is being opened.
    pub fn has(&self, key: &Key) -> bool {
        let mut state = self.state();
        state.drop_old(self.limits.idle_time);
        state.active.contains_key(key)
            || state.idle.iter().any(|idle| idle.key == *key)
            || state.shared.iter().any(|(other, _)| other == key)
    }

    /// Closes connections that were opened early for nothing.
    pub fn close_unused(&self, key: &Key) {
        let mut state = self.state();
        state.idle.retain(|idle| !idle.unused || idle.key != *key);
        state.shared.retain(|(other, connection)| {
            let unused = other == key && connection.is_unused();
            if unused {
                connection.close();
            }
            !unused
        });
    }

    pub fn idle_time(&self) -> Duration {
        self.limits.idle_time
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn drop_old(&mut self, limit: Duration) {
        self.idle.retain(|idle| idle.since.elapsed() < limit);
        self.shared.retain(|(_, connection)| connection.is_open());
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // Their threads would wait for the idle time otherwise.
        for (_, connection) in &self.state().shared {
            connection.close();
        }
    }
}

/// Permission to use one connection. Dropping it lets the next request run.
pub(crate) struct Slot<'a> {
    pool: &'a Pool,
    key: Key,
    pub connection: Option<Connection>,
}

impl Slot<'_> {
    /// Keeps a connection whose answer was read to the end.
    pub fn keep(self, connection: Connection) {
        self.put(connection, false);
    }

    /// Keeps a connection that was opened early.
    pub fn keep_unused(self, connection: Connection) {
        self.put(connection, true);
    }

    fn put(self, connection: Connection, unused: bool) {
        let mut state = self.pool.state();
        if self.pool.limits.idle == 0 {
            return;
        }
        if state.idle.len() >= self.pool.limits.idle {
            state.idle.remove(0);
        }
        state.idle.push(Idle {
            key: self.key.clone(),
            connection,
            since: Instant::now(),
            unused,
        });
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        if let Some(count) = state.active.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                state.active.remove(&self.key);
            }
        }
        drop(state);
        self.pool.freed.notify_all();
    }
}
