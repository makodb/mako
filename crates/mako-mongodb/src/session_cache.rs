//! Recent session activity is flushed independently from durable TTL expiration.
//! Cache and cursor locks are never held during storage work.
use crate::storage::Worker;
use crate::{
    error::{Error, Result},
    session::Id,
    storage::Store,
};
use bson::DateTime;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    marker::PhantomData,
    rc::Rc,
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, Mutex,
    },
};

#[derive(Clone)]
struct Recent {
    used: DateTime,
    user: Option<String>,
    // Keep a secondary's local cursor protected while the replicated TTL
    // row catches up. Only a new use or a running request needs a new write.
    relayed: bool,
}

#[cfg(target_os = "linux")]
pub(crate) const RELAY_BATCH: usize = 64;

#[derive(Default)]
struct State {
    recent: BTreeMap<Id, Recent>,
    ending: BTreeSet<Id>,
    running: BTreeMap<Id, Vec<Arc<AtomicI32>>>,
}

pub(crate) struct Cache {
    state: Mutex<State>,
    refresh: Mutex<()>,
    maximum: usize,
}

pub(crate) struct Refreshed {
    pub killed: BTreeSet<Id>,
    pub error: Option<Error>,
}

fn poisoned() -> Error {
    Error::new(1, "InternalError", "session cache is poisoned")
}

impl Cache {
    pub fn new(maximum: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            refresh: Mutex::new(()),
            maximum,
        })
    }

    fn touch_locked(&self, state: &mut State, id: Id, now: DateTime) -> Result<()> {
        if !state.recent.contains_key(&id) && state.recent.len() >= self.maximum {
            return Err(Error::new(261, "TooManyLogicalSessions", format!("Unable to add session ID {id} into the cache because the number of active sessions is too high")));
        }
        let user = crate::authorization::access::owner()
            .filter(|u| &u.uid == id.uid())
            .map(|u| u.name.to_string());
        state.recent.insert(
            id,
            Recent {
                used: now,
                user,
                relayed: false,
            },
        );
        Ok(())
    }

    pub fn touch(&self, id: &Id, now: DateTime) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| poisoned())?;
        self.touch_locked(&mut state, id.parent(), now)
    }

    pub fn active_count(&self) -> Result<i64> {
        Ok(self.state.lock().map_err(|_| poisoned())?.recent.len() as i64)
    }

    pub fn recent_ids(&self, accept: impl Fn(&Id) -> bool) -> Result<Vec<Id>> {
        let state = self.state.lock().map_err(|_| poisoned())?;
        let mut ids = Vec::new();
        for (index, id) in state.recent.keys().enumerate() {
            if index % 256 == 0 {
                check_interrupt()?;
            }
            if accept(id) {
                ids.push(id.clone());
            }
        }
        Ok(ids)
    }

    pub fn activity(&self, id: &Id) -> Result<Option<(DateTime, Option<String>)>> {
        let state = self.state.lock().map_err(|_| poisoned())?;
        Ok(state.recent.get(id).map(|v| (v.used, v.user.clone())))
    }

    pub fn end(&self, ids: impl IntoIterator<Item = Id>) -> Result<()> {
        self.state
            .lock()
            .map_err(|_| poisoned())?
            .ending
            .extend(ids);
        Ok(())
    }

    fn begin(&self, id: &Id, interrupted: Arc<AtomicI32>) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| poisoned())?;
        let id = id.parent();
        self.touch_locked(&mut state, id.clone(), DateTime::now())?;
        state.running.entry(id).or_default().push(interrupted);
        Ok(())
    }

    fn finish(&self, id: &Id, interrupted: &Arc<AtomicI32>) {
        if let Ok(mut state) = self.state.lock() {
            let id = id.parent();
            if let Some(operations) = state.running.get_mut(&id) {
                operations.retain(|operation| !Arc::ptr_eq(operation, interrupted));
                if operations.is_empty() {
                    state.running.remove(&id);
                }
            }
        }
    }

    /// Mark the operations that exist now. A subsequent use of the same session
    /// gets its own token and remains usable; killing does not end the session.
    pub fn interrupt(&self, selected: impl Fn(&Id) -> bool) -> Result<()> {
        let state = self.state.lock().map_err(|_| poisoned())?;
        for (id, operations) in &state.running {
            if selected(id) {
                for operation in operations {
                    mark_interrupted(operation, 11601);
                }
            }
        }
        Ok(())
    }

    // A secondary cannot write the session catalog. An idle local cursor
    // must still release its view once neither local use nor the replicated
    // session record protects it. Leave running operations alone.
    pub(crate) fn expire_secondary(
        &self,
        store: &Store,
        worker: &mut Worker,
        until: DateTime,
        mut candidates: BTreeSet<Id>,
        check: impl Fn() -> Result<()>,
    ) -> Result<BTreeSet<Id>> {
        let _refresh = match self.refresh.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(BTreeSet::new()),
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(poisoned()),
        };
        {
            let mut state = self.state.lock().map_err(|_| poisoned())?;
            let State {
                recent, running, ..
            } = &mut *state;
            recent.retain(|id, activity| activity.used > until || running.contains_key(id));
            candidates.retain(|id| !recent.contains_key(id) && !running.contains_key(id));
        }
        let mut expired = BTreeSet::new();
        for id in candidates {
            check()?;
            if store
                .read_transaction(worker, |tx| {
                    tx.get("config", "system.sessions", &id.to_document().into())
                })?
                .is_none()
            {
                expired.insert(id);
            }
        }
        let state = self.state.lock().map_err(|_| poisoned())?;
        expired.retain(|id| !state.recent.contains_key(id) && !state.running.contains_key(id));
        Ok(expired)
    }

    /// An acknowledged secondary read can be the last use of a retryable
    /// session. The primary must learn about it before reaping its replies.
    #[cfg(target_os = "linux")]
    pub(crate) fn forward_secondary(
        &self,
        mut send: impl FnMut(Vec<bson::Document>) -> Result<()>,
    ) -> Result<()> {
        let pending: Vec<_> = {
            let state = self.state.lock().map_err(|_| poisoned())?;
            state
                .recent
                .iter()
                .filter(|(id, r)| !r.relayed && !state.running.contains_key(*id))
                .map(|(id, r)| (id, Some(r)))
                .chain(state.running.keys().map(|id| (id, state.recent.get(id))))
                .filter(|(id, _)| !state.ending.contains(*id))
                .map(|(id, r)| (id.clone(), r.cloned()))
                .collect()
        };
        for batch in pending.chunks(RELAY_BATCH) {
            send(
                batch
                    .iter()
                    .map(|(id, recent)| {
                        let user = recent.as_ref().and_then(|r| r.user.as_deref());
                        bson::doc! {"_id":id.to_document(), "user":user}
                    })
                    .collect(),
            )?;
            // Never acknowledge a concurrent touch or a failed batch.
            let mut state = self.state.lock().map_err(|_| poisoned())?;
            for (id, sent) in batch {
                if let (Some(sent), Some(current)) = (sent, state.recent.get_mut(id)) {
                    if current.used == sent.used {
                        current.relayed = true;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn refresh(
        &self,
        store: &Store,
        worker: &mut Worker,
        timeout_minutes: i32,
        now: DateTime,
        check: impl Fn() -> Result<()>,
        open_cursors: impl FnOnce() -> Result<BTreeSet<Id>>,
    ) -> Result<Refreshed> {
        let _refresh = loop {
            check()?;
            match self.refresh.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::Poisoned(_)) => return Err(poisoned()),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        };
        store.ensure_sessions_index(worker, timeout_minutes)?;
        let (recent, ending, running) = {
            let mut state = self.state.lock().map_err(|_| poisoned())?;
            (
                std::mem::take(&mut state.recent),
                std::mem::take(&mut state.ending),
                state.running.keys().cloned().collect::<BTreeSet<_>>(),
            )
        };
        let active: BTreeSet<_> = recent
            .iter()
            .filter(|(_, r)| !r.relayed)
            .map(|(id, _)| id.clone())
            .chain(running)
            .filter(|id| !ending.contains(id))
            .collect();
        let mut refresh_error = None;
        for id in &active {
            if let Err(error) = check() {
                refresh_error = Some(error);
                break;
            }
            let user = recent.get(id).and_then(|entry| entry.user.as_deref());
            if let Err(error) = store.transaction(worker, |tx| tx.refresh_session(id, now, user)) {
                refresh_error.get_or_insert(error);
            }
        }
        if refresh_error.is_some() {
            let mut state = self.state.lock().map_err(|_| poisoned())?;
            for (id, used) in &recent {
                if !ending.contains(id) {
                    state
                        .recent
                        .entry(id.clone())
                        .or_insert_with(|| used.clone());
                }
            }
        }
        let mut remove_error = None;
        for id in &ending {
            if let Err(error) = check() {
                remove_error = Some(error);
                break;
            }
            if let Err(error) = store.transaction(worker, |tx| {
                tx.delete("config", "system.sessions", &id.to_document().into())?;
                Ok(())
            }) {
                remove_error.get_or_insert(error);
            }
        }
        if let Some(error) = remove_error {
            self.state
                .lock()
                .map_err(|_| poisoned())?
                .ending
                .extend(ending);
            return Err(error);
        }
        let mut candidates = open_cursors()?;
        {
            let state = self.state.lock().map_err(|_| poisoned())?;
            candidates.retain(|id| !state.recent.contains_key(id));
        }
        let mut killed = ending;
        for id in candidates {
            if let Err(error) = check() {
                refresh_error.get_or_insert(error);
                break;
            }
            // A failure to inspect the collection must not expire live cursors.
            if let Ok(None) = store.transaction(worker, |tx| {
                tx.get("config", "system.sessions", &id.to_document().into())
            }) {
                killed.insert(id);
            }
        }
        if refresh_error.is_none() {
            // Keep the refresh mutex until the scan completes. No concurrent
            // flush can temporarily remove a recent use from both sources.
            let until = DateTime::from_millis(
                now.timestamp_millis()
                    .saturating_sub(i64::from(timeout_minutes) * 60_000),
            );
            refresh_error = store
                .reap_transactions(worker, until, check, |id| {
                    let state = self.state.lock().map_err(|_| poisoned())?;
                    Ok(state.recent.contains_key(id) || state.running.contains_key(id))
                })
                .err();
        }
        // Return the successful ending/expiration work even when refreshing
        // active records failed. Their restored cache entries protect them.
        Ok(Refreshed {
            killed,
            error: refresh_error,
        })
    }
}

struct Current {
    cache: Arc<Cache>,
    attached: Option<Id>,
    interrupted: Arc<AtomicI32>,
}
thread_local! { static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) }; }

/// Scope belongs to one synchronous command worker, including validation errors.
pub(crate) struct Scope {
    previous: Option<Current>,
    _thread: PhantomData<Rc<()>>,
}
impl Scope {
    pub fn new(cache: Arc<Cache>) -> Self {
        Self {
            previous: CURRENT.with(|slot| {
                slot.replace(Some(Current {
                    cache,
                    attached: None,
                    interrupted: crate::operation::current_token()
                        .unwrap_or_else(|| Arc::new(AtomicI32::new(0))),
                }))
            }),
            _thread: PhantomData,
        }
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|slot| {
            if let Some(current) = slot.replace(self.previous.take()) {
                if let Some(id) = current.attached {
                    current.cache.finish(&id, &current.interrupted);
                }
            }
        });
    }
}

pub(crate) fn attach(id: &Id) -> Result<()> {
    CURRENT.with(|slot| {
        let mut current = slot.borrow_mut();
        if let Some(current) = current
            .as_mut()
            .filter(|current| current.attached.is_none())
        {
            current.cache.begin(id, Arc::clone(&current.interrupted))?;
            current.attached = Some(id.clone());
            crate::operation::attach_session(id)?;
        }
        Ok(())
    })
}

pub(crate) fn mark_interrupted(token: &AtomicI32, code: i32) {
    let _ = token.compare_exchange(0, code, Ordering::AcqRel, Ordering::Acquire);
}

pub(crate) fn current_token() -> Result<Arc<AtomicI32>> {
    CURRENT
        .with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|current| Arc::clone(&current.interrupted))
        })
        .ok_or_else(|| Error::new(1, "InternalError", "missing command scope"))
}

thread_local! { static CLEANING_UP: Cell<bool> = const {Cell::new(false)}; }

/// Allow a cancelled maintenance operation to retire a pending index build
/// or append its last local diagnostic. Preserve the original cancellation
/// token and deadline for the rest of the command.
pub(crate) fn maintenance_cleanup<T>(cleanup: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            CLEANING_UP.set(self.0);
        }
    }
    let _restore = Restore(CLEANING_UP.replace(true));
    cleanup()
}

pub(crate) fn check_interrupt() -> Result<()> {
    if CLEANING_UP.get() {
        return Ok(());
    }
    crate::operation::checked_interrupt()?;
    check_cancellation()
}

pub(crate) fn check_cancellation() -> Result<()> {
    let code = CURRENT.with(|slot| {
        slot.borrow().as_ref().map_or_else(
            || crate::operation::current_token().map_or(0, |token| token.load(Ordering::Acquire)),
            |current| current.interrupted.load(Ordering::Acquire),
        )
    });
    match code {
        0 => Ok(()),
        237 => Err(Error::new(237, "CursorKilled", "operation was interrupted")),
        11600 => Err(Error::new(
            11600,
            "InterruptedAtShutdown",
            "interrupted at shutdown",
        )),
        _ => Err(Error::new(code, "Interrupted", "operation was interrupted")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{doc, Bson, Uuid};

    fn id(value: u8) -> Id {
        Id::parse_at(
            &Bson::Document(doc! {"id":Uuid::from_bytes([value;16])}),
            "test",
        )
        .unwrap()
    }
    fn now(value: i64) -> DateTime {
        DateTime::from_millis(value)
    }
    fn refresh(
        cache: &Cache,
        store: &Store,
        worker: &mut Worker,
        time: i64,
        cursors: &[Id],
    ) -> Refreshed {
        cache
            .refresh(
                store,
                worker,
                30,
                now(time),
                || Ok(()),
                || Ok(cursors.iter().cloned().collect()),
            )
            .unwrap()
    }
    fn record(store: &Store, worker: &mut Worker, id: &Id) -> Option<bson::Document> {
        store
            .transaction(worker, |tx| {
                tx.get("config", "system.sessions", &id.to_document().into())
            })
            .unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn secondary_forwards_new_and_running_uses_and_retries_only_unacknowledged_batches() {
        let cache = Cache::new(RELAY_BATCH + 3);
        for n in 0..=RELAY_BATCH {
            cache.touch(&id(n as u8), now(1)).unwrap();
        }
        let ended = id(200);
        cache.touch(&ended, now(2)).unwrap();
        cache.end([ended]).unwrap();
        let running = id(201);
        let token = Arc::new(AtomicI32::new(0));
        cache.begin(&running, Arc::clone(&token)).unwrap();

        let mut sent = Vec::new();
        let result = cache.forward_secondary(|batch| {
            sent.push(batch.len());
            if sent.len() == 1 {
                assert_eq!(batch[0], doc! {"_id":id(0).to_document(), "user":null});
                cache.touch(&id(0), now(3))?;
                Ok(())
            } else {
                Err(poisoned())
            }
        });
        assert!(result.is_err());
        assert_eq!(sent, [RELAY_BATCH, 2]);

        let pending = || {
            let mut ids = Vec::new();
            cache
                .forward_secondary(|batch| {
                    for record in batch {
                        ids.push(Id::parse_at(&record["_id"], "_id")?);
                    }
                    Ok(())
                })
                .unwrap();
            ids
        };
        assert_eq!(pending(), [id(0), id(RELAY_BATCH as u8), running.clone()]);
        assert_eq!(pending(), std::slice::from_ref(&running));
        cache.finish(&running, &token);
        assert!(pending().is_empty());
        assert_eq!(cache.activity(&id(0)).unwrap().unwrap().0, now(3));
    }

    #[test]
    fn secondary_cursor_expiry_respects_new_uses_and_replicated_parent_records() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(10);
        let live = id(1);
        let old = id(2);
        let replicated = id(3);
        let revived = id(4);
        let running = id(5);
        cache.touch(&live, now(11)).unwrap();
        cache.touch(&old, now(9)).unwrap();
        cache.begin(&running, Arc::new(AtomicI32::new(0))).unwrap();
        cache.touch(&running, now(1)).unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.refresh_session(&replicated, now(12), None)
            })
            .unwrap();
        let candidates = BTreeSet::from([
            live.clone(),
            old.clone(),
            replicated.clone(),
            revived.clone(),
            running,
        ]);
        let expired = cache
            .expire_secondary(&store, &mut worker, now(10), candidates, || {
                cache.touch(&revived, now(13))
            })
            .unwrap();
        assert_eq!(expired, BTreeSet::from([old]));
        assert!(record(&store, &mut worker, &live).is_none());
        assert_eq!(
            record(&store, &mut worker, &replicated)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(12))
        );
    }

    #[test]
    fn killing_marks_existing_operations_without_poisoning_session_reuse() {
        let cache = Cache::new(4);
        let a = id(1);
        let b = id(2);
        let outer = Scope::new(Arc::clone(&cache));
        attach(&a).unwrap();
        let nested = Scope::new(Arc::clone(&cache));
        attach(&b).unwrap();
        cache.interrupt(|id| id == &a).unwrap();
        check_interrupt().unwrap();
        drop(nested);
        assert_eq!(check_interrupt().unwrap_err().code, 11601);
        let reused = Scope::new(Arc::clone(&cache));
        attach(&a).unwrap();
        check_interrupt().unwrap();
        assert_eq!(cache.state.lock().unwrap().running[&a].len(), 2);
        cache.interrupt(|_| true).unwrap();
        assert_eq!(check_interrupt().unwrap_err().code, 11601);
        drop(reused);
        drop(outer);
        check_interrupt().unwrap();
        let state = cache.state.lock().unwrap();
        assert!(state.running.is_empty());
        assert!(state.ending.is_empty());
        assert_eq!(state.recent.len(), 2);
    }

    #[test]
    fn cancellation_rolls_back_uncommitted_writes_and_interrupts_storage_waiters() {
        use std::sync::mpsc::channel;
        use std::time::Duration;
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let cache = Cache::new(4);
        let a = id(1);
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("interrupt", "rows", &doc! {"_id":1})
            })
            .unwrap();
        let (staged, wait_staged) = channel();
        let (resume, wait_resume) = channel();
        std::thread::scope(|threads| {
            let store = &store;
            let cache = &cache;
            let a = &a;
            let operation = threads.spawn(move || {
                let _scope = Scope::new(Arc::clone(cache));
                attach(a).unwrap();
                let mut worker = store.attach_worker().unwrap();
                store.transaction(&mut worker, |tx| {
                    tx.insert("interrupt", "rows", &doc! {"_id":2})?;
                    staged.send(()).unwrap();
                    wait_resume.recv().unwrap();
                    Ok(())
                })
            });
            wait_staged.recv_timeout(Duration::from_secs(5)).unwrap();
            cache.interrupt(|id| id == a).unwrap();
            resume.send(()).unwrap();
            assert_eq!(operation.join().unwrap().unwrap_err().code, 11601);
        });
        let rows = store
            .transaction(&mut worker, |tx| tx.scan("interrupt", "rows", None, 10))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1.get_i32("_id"), Ok(1));
        let (locked, wait_locked) = channel();
        let (release, wait_release) = channel();
        let (waiting, wait_waiting) = channel();
        let (result, wait_result) = channel();
        std::thread::scope(|threads| {
            let store = &store;
            let cache = &cache;
            let a = &a;
            threads.spawn(move || {
                let mut worker = store.attach_worker().unwrap();
                store
                    .transaction(&mut worker, |_| {
                        locked.send(()).unwrap();
                        wait_release.recv().unwrap();
                        Ok(())
                    })
                    .unwrap();
            });
            wait_locked.recv_timeout(Duration::from_secs(5)).unwrap();
            threads.spawn(move || {
                let _scope = Scope::new(Arc::clone(cache));
                attach(a).unwrap();
                let mut worker = store.attach_worker().unwrap();
                waiting.send(()).unwrap();
                let error = store.transaction(&mut worker, |_| Ok(())).unwrap_err();
                result.send(error.code).unwrap();
            });
            wait_waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            cache.interrupt(|_| true).unwrap();
            let result = wait_result.recv_timeout(Duration::from_secs(5));
            release.send(()).unwrap();
            assert_eq!(result.unwrap(), 11601);
        });
    }

    #[test]
    fn persistence_uses_flush_time_preserves_fields_and_end_waits_for_refresh() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(2);
        let a = id(1);
        cache.touch(&a, now(5)).unwrap();
        assert!(record(&store, &mut worker, &a).is_none());
        assert!(refresh(&cache, &store, &mut worker, 100, &[])
            .error
            .is_none());
        assert_eq!(
            record(&store, &mut worker, &a)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(100))
        );
        store.transaction(&mut worker,|tx| {
            tx.delete("config","system.sessions",&a.to_document().into())?;
            tx.insert("config","system.sessions",&doc! {"_id":a.to_document(),"lastUse":now(100),"user":{"name":"preserved"},"custom":7})?;
            Ok(())
        }).unwrap();
        cache.touch(&a, now(200)).unwrap();
        refresh(&cache, &store, &mut worker, 500, &[]);
        let row = record(&store, &mut worker, &a).unwrap();
        assert_eq!(row.get_i32("custom"), Ok(7));
        assert_eq!(
            row.get_document("user").unwrap().get_str("name"),
            Ok("preserved")
        );
        assert_eq!(row.get_datetime("lastUse"), Ok(&now(500)));
        cache.end([a.clone()]).unwrap();
        cache.touch(&a, now(700)).unwrap(); // activity does not undo an ending marker
        assert!(record(&store, &mut worker, &a).is_some());
        assert_eq!(
            refresh(&cache, &store, &mut worker, 800, std::slice::from_ref(&a)).killed,
            BTreeSet::from([a.clone()])
        );
        assert!(record(&store, &mut worker, &a).is_none());
        cache.touch(&a, now(900)).unwrap();
        refresh(&cache, &store, &mut worker, 1000, &[]);
        drop(worker);
        drop(store);
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        assert_eq!(
            record(&store, &mut worker, &a)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(1000))
        );
    }

    #[test]
    fn capacity_is_recent_cache_size_and_running_commands_survive_cache_flushes() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(1);
        let a = id(1);
        let b = id(2);
        let scope = Scope::new(Arc::clone(&cache));
        attach(&a).unwrap();
        attach(&a).unwrap();
        assert_eq!(
            cache.state.lock().unwrap().running.get(&a).map(Vec::len),
            Some(1)
        );
        cache.touch(&a, now(0)).unwrap();
        assert_eq!(cache.touch(&b, now(0)).unwrap_err().code, 261);
        refresh(&cache, &store, &mut worker, 100, &[]);
        assert!(cache.state.lock().unwrap().recent.is_empty());
        cache.touch(&b, now(200)).unwrap();
        refresh(&cache, &store, &mut worker, 300, &[]);
        assert_eq!(
            record(&store, &mut worker, &a)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(300))
        );
        drop(scope);
        assert!(cache.state.lock().unwrap().running.is_empty());
        refresh(&cache, &store, &mut worker, 400, &[]);
        assert_eq!(
            record(&store, &mut worker, &a)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(300))
        );
    }

    #[test]
    fn missing_records_expire_cursors_except_sessions_revived_during_refresh() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(4);
        let a = id(1);
        let b = id(2);
        let result = cache
            .refresh(
                &store,
                &mut worker,
                30,
                now(1),
                || Ok(()),
                || {
                    cache.touch(&a, now(2))?;
                    Ok(BTreeSet::from([a.clone(), b.clone()]))
                },
            )
            .unwrap();
        assert_eq!(result.killed, BTreeSet::from([b]));
        refresh(&cache, &store, &mut worker, 3, &[]);
        assert_eq!(
            record(&store, &mut worker, &a)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(3))
        );
        let mut child = a.to_document();
        child.insert("txnUUID", Uuid::from_bytes([9; 16]));
        cache
            .touch(&Id::parse_at(&child.into(), "test").unwrap(), now(4))
            .unwrap();
        assert_eq!(
            cache
                .state
                .lock()
                .unwrap()
                .recent
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            vec![a]
        );
    }

    #[test]
    fn interrupted_flush_restores_pending_work_and_can_retry() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(4);
        let a = id(1);
        let b = id(2);
        let ended = id(3);
        for id in [&a, &b, &ended] {
            cache.touch(id, now(1)).unwrap();
        }
        refresh(&cache, &store, &mut worker, 10, &[]);
        for id in [&a, &b, &ended] {
            cache.touch(id, now(20)).unwrap();
        }
        cache.end([ended.clone()]).unwrap();
        let checks = std::cell::Cell::new(0);
        let result = cache.refresh(
            &store,
            &mut worker,
            30,
            now(30),
            || {
                checks.set(checks.get() + 1);
                if checks.get() >= 3 {
                    Err(Error::new(11600, "InterruptedAtShutdown", "interrupted"))
                } else {
                    Ok(())
                }
            },
            || panic!("interrupted deletion must not reach cursor inspection"),
        );
        assert_eq!(result.err().unwrap().code, 11600);
        assert_eq!(
            record(&store, &mut worker, &a)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(30))
        );
        assert_eq!(
            record(&store, &mut worker, &b)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(10))
        );
        assert!(record(&store, &mut worker, &ended).is_some());
        {
            let state = cache.state.lock().unwrap();
            assert_eq!(
                state.recent.keys().cloned().collect::<BTreeSet<_>>(),
                BTreeSet::from([a.clone(), b.clone()])
            );
            assert_eq!(state.ending, BTreeSet::from([ended.clone()]));
        }
        let result = refresh(
            &cache,
            &store,
            &mut worker,
            40,
            std::slice::from_ref(&ended),
        );
        assert!(result.error.is_none());
        assert_eq!(result.killed, BTreeSet::from([ended.clone()]));
        assert!(record(&store, &mut worker, &ended).is_none());
        for id in [&a, &b] {
            assert_eq!(
                record(&store, &mut worker, id)
                    .unwrap()
                    .get_datetime("lastUse"),
                Ok(&now(40))
            );
        }
        // Cancellation is checked even while a different flush owns the lock.
        let _guard = cache.refresh.lock().unwrap();
        let result = cache.refresh(
            &store,
            &mut worker,
            30,
            now(50),
            || Err(Error::new(50, "MaxTimeMSExpired", "expired")),
            || Ok(BTreeSet::new()),
        );
        assert_eq!(result.err().unwrap().code, 50);
    }

    #[test]
    fn ttl_removal_expires_idle_sessions_but_recent_activity_survives() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(4);
        let idle = id(1);
        let active = id(2);
        for id in [&idle, &active] {
            cache.touch(id, now(1)).unwrap();
        }
        refresh(&cache, &store, &mut worker, 100, &[]);
        let mut pass = crate::storage::ttl::Pass::new();
        while store
            .ttl_batch(&mut worker, &mut pass, now(1_800_100))
            .unwrap()
        {}
        assert!(record(&store, &mut worker, &idle).is_none());
        assert!(record(&store, &mut worker, &active).is_none());
        cache.touch(&active, now(1_800_101)).unwrap();
        let result = refresh(
            &cache,
            &store,
            &mut worker,
            1_800_102,
            &[idle.clone(), active.clone()],
        );
        assert!(result.error.is_none());
        assert_eq!(result.killed, BTreeSet::from([idle]));
        assert_eq!(
            record(&store, &mut worker, &active)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(1_800_102))
        );
    }

    #[test]
    fn partial_flush_failure_restores_activity_without_resurrecting_ended_sessions() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let cache = Cache::new(4);
        let a = id(1);
        let b = id(2);
        store.ensure_sessions_index(&mut worker, 30).unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.refresh_session(&a, now(1), None)?;
                tx.refresh_session(&b, now(2), None)?;
                Ok(())
            })
            .unwrap();
        let index = crate::index_spec::normalize(
            &doc! {"name":"unique_lastUse","key":{"lastUse":1},"unique":true},
        )
        .unwrap();
        store
            .create_indexes(&mut worker, "config", "system.sessions", &[index])
            .unwrap();
        for id in [&a, &b] {
            cache.touch(id, now(10)).unwrap();
        }
        let result = refresh(&cache, &store, &mut worker, 100, &[a.clone(), b.clone()]);
        assert_eq!(result.error.unwrap().code, 11000);
        assert!(result.killed.is_empty());
        assert_eq!(cache.state.lock().unwrap().recent.len(), 2);
        cache.end([a.clone()]).unwrap();
        let result = refresh(&cache, &store, &mut worker, 100, &[a.clone(), b.clone()]);
        assert_eq!(result.error.unwrap().code, 11000);
        assert_eq!(result.killed, BTreeSet::from([a.clone()]));
        assert!(!cache.state.lock().unwrap().recent.contains_key(&a));
        assert!(record(&store, &mut worker, &a).is_none());
        assert!(
            refresh(&cache, &store, &mut worker, 100, std::slice::from_ref(&b))
                .error
                .is_none()
        );
        assert_eq!(
            record(&store, &mut worker, &b)
                .unwrap()
                .get_datetime("lastUse"),
            Ok(&now(100))
        );
    }
}
