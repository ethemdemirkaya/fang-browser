//! Keeps connections open between requests.

use crate::error::{Error, Result};
use crate::request::Cancel;
use crate::site::Site;
use crate::stream::{POLL, Stream};
use std::collections::HashMap;
use std::io::BufReader;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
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
}

impl Key {
    pub fn new(url: &Url, top: Site) -> Self {
        Self {
            secure: url.scheme() == "https",
            host: url.host_str().unwrap_or("").into(),
            port: url.port_or_known_default().unwrap_or(443),
            top,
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

pub(crate) struct Pool {
    limits: PoolLimits,
    state: Mutex<State>,
    freed: Condvar,
}

#[derive(Default)]
struct State {
    /// Oldest first.
    idle: Vec<(Key, Connection, Instant)>,
    active: HashMap<Key, usize>,
}

impl Pool {
    pub fn new(limits: PoolLimits) -> Self {
        Self {
            limits,
            state: Mutex::default(),
            freed: Condvar::new(),
        }
    }

    /// Waits for permission to use one connection. The slot holds an open one if there
    /// is one, unless `fresh` asks for a new one.
    pub fn slot(
        &self,
        key: &Key,
        fresh: bool,
        cancel: &Cancel,
        deadline: Instant,
    ) -> Result<Slot<'_>> {
        let mut state = self.state();
        loop {
            cancel.check()?;
            state.drop_old(self.limits.idle_time);
            let here = state.active.get(key).copied().unwrap_or(0);
            let all: usize = state.active.values().sum();
            if here < self.limits.per_origin && all < self.limits.active {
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
            let Some(at) = state.idle.iter().rposition(|(other, ..)| other == key) else {
                break;
            };
            let (_, mut found, _) = state.idle.remove(at);
            connection = found.get_mut().is_quiet().then_some(found);
        }
        drop(state);
        Ok(Slot {
            pool: self,
            key: key.clone(),
            connection,
        })
    }

    pub fn close_idle(&self) {
        self.state().idle = Vec::new();
    }

    pub fn idle(&self) -> usize {
        let mut state = self.state();
        state.drop_old(self.limits.idle_time);
        state.idle.len()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn drop_old(&mut self, limit: Duration) {
        self.idle.retain(|(_, _, since)| since.elapsed() < limit);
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
        let mut state = self.pool.state();
        if self.pool.limits.idle == 0 {
            return;
        }
        if state.idle.len() >= self.pool.limits.idle {
            state.idle.remove(0);
        }
        state
            .idle
            .push((self.key.clone(), connection, Instant::now()));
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
