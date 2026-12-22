//! A schedule and its cumulative entry count belong to a single named point.
//! Parse replacements before locking. A selected action survives replacement.
use super::{integer, invalid, poisoned};
use crate::error::Result;
use bson::{Bson, Document};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub(super) struct Point<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

struct State<T> {
    count: i64,
    active: Option<Activation<T>>,
}

struct Activation<T> {
    action: T,
    remaining: Option<i64>,
    skip: i64,
}

impl<T> Default for Point<T> {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                count: 0,
                active: None,
            }),
            changed: Condvar::new(),
        }
    }
}

impl<T> Point<T> {
    pub(super) fn configure(
        &self,
        command: &Document,
        parse: fn(&Document) -> Result<T>,
    ) -> Result<i64> {
        let replacement = match command.get("mode") {
            Some(Bson::String(mode)) if mode == "off" => None,
            mode => {
                let (remaining, skip) = match mode {
                    Some(Bson::String(name)) if name == "alwaysOn" => (None, 0),
                    Some(Bson::Document(spec)) if spec.len() == 1 => {
                        let (key, value) = spec.iter().next().unwrap();
                        match (key.as_str(), integer(value)?) {
                            (Some("times"), n) if n > 0 => (Some(n), 0),
                            (Some("skip"), n) if n >= 0 => (None, n),
                            _ => return Err(invalid("invalid times or skip mode")),
                        }
                    }
                    _ => return Err(invalid("unsupported activation mode")),
                };
                Some(Activation {
                    action: parse(command)?,
                    remaining,
                    skip,
                })
            }
        };
        let mut state = self.state.lock().map_err(|_| poisoned())?;
        state.active = replacement;
        Ok(state.count)
    }

    pub(super) fn select<R>(&self, choose: impl FnOnce(&T) -> Option<R>) -> Result<Option<R>> {
        let mut state = self.state.lock().map_err(|_| poisoned())?;
        let Some(active) = &mut state.active else {
            return Ok(None);
        };
        let Some(action) = choose(&active.action) else {
            return Ok(None);
        };
        if active.skip > 0 {
            active.skip -= 1;
            return Ok(None);
        }
        if let Some(left) = &mut active.remaining {
            *left -= 1;
            if *left == 0 {
                state.active = None;
            }
        }
        state.count = state.count.saturating_add(1);
        self.changed.notify_all();
        Ok(Some(action))
    }
}

pub(crate) trait Counter {
    fn reached(&self, count: i64) -> bool;
    fn wait(&self, count: i64, delay: Duration) -> Result<bool>;
}

impl<T> Counter for Point<T> {
    fn reached(&self, count: i64) -> bool {
        self.state.lock().is_ok_and(|state| state.count >= count)
    }

    fn wait(&self, count: i64, delay: Duration) -> Result<bool> {
        let state = self.state.lock().map_err(|_| poisoned())?;
        let (state, _) = self
            .changed
            .wait_timeout_while(state, delay, |s| s.count < count)
            .map_err(|_| poisoned())?;
        Ok(state.count >= count)
    }
}
