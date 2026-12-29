//! A single checkout serializes statements for one session across connections.
//! Keep an in-memory high water mark even when a write fails or has no match.
//! Durable history advances only with an actual mutation.
use super::*;
use crate::router::{endpoint, Endpoint};
use crate::session::Id;
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Registry {
    entries: Mutex<BTreeMap<Id, Arc<Mutex<Participant>>>>,
}

pub(crate) struct Participant {
    highest: Option<i64>,
    term: i64,
    state: State,
    touched: Instant,
}

enum State {
    Retryable,
    Open(Open),
    // Listener identity is process-local. A decision loaded from storage
    // cannot have been made by one of this process's router instances.
    Committed(Option<Commit>),
    Aborted,
    CoordinatorFailed,
}

struct Commit {
    listener: Endpoint,
    // Keep only the chosen shard name after releasing the private snapshot.
    // An empty token represents a read-only transaction.
    writer: Option<Box<str>>,
}

pub(crate) struct Open {
    pub(crate) activity: metrics::Activity,
    pub(crate) pending: Box<crate::storage::batch::Pending>,
    pub(crate) route: Option<Box<crate::router::peer::TransactionRoute>>,
    pub(crate) level: String,
    pub(crate) provenance: &'static str,
    deadline: Instant,
    api: crate::command::ApiParameters,
}

#[derive(Clone, Copy)]
pub(crate) struct Attempt<'a> {
    pub(crate) id: &'a Id,
    pub(crate) number: i64,
    pub(crate) term: i64,
}

fn poisoned() -> Error {
    Error::new(1, "InternalError", "transaction participant is poisoned")
}

impl Registry {
    pub(crate) fn get(&self, id: &Id) -> Result<Arc<Mutex<Participant>>> {
        let mut entries = self.entries.lock().map_err(|_| poisoned())?;
        Ok(Arc::clone(entries.entry(id.clone()).or_insert_with(|| {
            Arc::new(Mutex::new(Participant {
                highest: None,
                term: 0,
                state: State::Retryable,
                touched: Instant::now(),
            }))
        })))
    }

    pub(crate) fn reap(&self) -> Result<()> {
        let entries = self.entries.lock().map_err(|_| poisoned())?;
        for p in entries.values() {
            if let Ok(mut p) = p.try_lock() {
                p.expire();
            }
        }
        Ok(())
    }

    pub(crate) fn interrupt(&self, selected: impl Fn(&Id) -> bool) -> Result<()> {
        let affected = self
            .entries
            .lock()
            .map_err(|_| poisoned())?
            .iter()
            .filter(|(id, _)| selected(id))
            .map(|(_, entry)| Arc::clone(entry))
            .collect::<Vec<_>>();
        for entry in affected {
            let mut participant = Participant::checkout(&entry)?;
            if matches!(participant.state, State::Open(_)) {
                participant.state = State::Aborted;
            }
        }
        Ok(())
    }

    pub(crate) fn expire(&self, timeout: Duration) -> Result<()> {
        self.entries
            .lock()
            .map_err(|_| poisoned())?
            .retain(|_, entry| {
                Arc::strong_count(entry) > 1
                    || entry.try_lock().map_or(true, |p| {
                        matches!(p.state, State::Open(_)) || p.touched.elapsed() < timeout
                    })
            });
        Ok(())
    }

    pub(crate) fn contains(&self, id: &Id) -> Result<bool> {
        Ok(self
            .entries
            .lock()
            .map_err(|_| poisoned())?
            .contains_key(id))
    }
}

impl Participant {
    pub(crate) fn checkout(entry: &Mutex<Self>) -> Result<MutexGuard<'_, Self>> {
        loop {
            crate::session_cache::check_interrupt()?;
            match entry.try_lock() {
                Ok(mut guard) => {
                    guard.touched = Instant::now();
                    return Ok(guard);
                }
                Err(std::sync::TryLockError::Poisoned(_)) => return Err(poisoned()),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(1))
                }
            }
        }
    }

    fn expire(&mut self) {
        if matches!(&self.state,State::Open(active) if Instant::now()>=active.deadline) {
            self.state = State::Aborted;
        }
    }

    fn load(&mut self, store: &Store, worker: &mut Worker, attempt: Attempt<'_>) -> Result<()> {
        // A different primary may have advanced or expired this session
        // while this member was a secondary. The last locally checked out
        // number is only authoritative within the same primary term.
        if self.highest.is_none() || (store.group().is_some() && self.term != attempt.term) {
            let saved = store.read_transaction(worker, |tx| tx.last_transaction(attempt.id))?;
            self.highest = saved.map(|(number, _)| number);
            self.term = attempt.term;
            self.state = match saved {
                Some((_, true)) => State::Committed(None),
                _ => State::Retryable,
            };
        }
        self.expire();
        Ok(())
    }

    pub(crate) fn start_write(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        attempt: Attempt<'_>,
    ) -> Result<()> {
        store
            .replica
            .get()
            .expect("replica set member")
            .check_writable_term()?;
        let Attempt { id, number, .. } = attempt;
        self.load(store, worker, attempt)?;
        if let Some(old) = self.highest.filter(|old| *old > number) {
            let kind = if matches!(self.state, State::Retryable) {
                "retryable write"
            } else {
                "transaction"
            };
            return Err(Error::new(225,"TransactionTooOld",format!("Retryable write with txnNumber {number} is prohibited on session {id} because a newer {kind} with txnNumber {old} has already started on this session.")));
        }
        if self.highest == Some(number) && !matches!(self.state, State::Retryable) {
            return Err(Error::new(
                217,
                "IncompleteTransactionHistory",
                "Cannot retry a retryable write that has been converted into a transaction",
            ));
        }
        self.highest = Some(number);
        self.state = State::Retryable;
        Ok(())
    }

    /// While checked out, the default result of a dropped command is abort.
    /// Only a successful statement hands its snapshot back to the session.
    /// A repeated commit is the one successful transition with no snapshot.
    pub(crate) fn transaction(
        &mut self,
        store: &Store,
        worker: &mut Worker,
        attempt: Attempt<'_>,
        name: &str,
        command: &Document,
        start: bool,
    ) -> Result<Option<Open>> {
        // Stepdown snapshots the registry before waiting for participants.
        // A late checkout must not begin a transaction in a different term.
        let node = store.replica.get().expect("replica set member");
        node.check_writable_term()?;
        let Attempt { id, number, .. } = attempt;
        let recovery = (name == "commitTransaction"
            && endpoint().routed()
            && command.get_document("recoveryToken").is_ok_and(|token| {
                token
                    .get_str("recoveryShardId")
                    .is_ok_and(|id| !id.is_empty())
            }))
        .then(Instant::now);
        self.load(store, worker, attempt)?;
        let active = self.highest.unwrap_or(-1);
        if number < active {
            let newer = if matches!(self.state, State::Retryable) {
                format!("retryable write with txnNumber {active}")
            } else {
                format!("transaction with txnNumberAndRetryCounter {{ txnNumber: {active}, txnRetryCounter: 0 }}")
            };
            return Err(Error::new(225,"TransactionTooOld",format!("Cannot start transaction with {{ txnNumber: {number} }} on session {id} because a newer {newer} has already started on this session.")));
        }
        let api = crate::command::ApiParameters::from_validated(command);
        if let State::Open(current) = &self.state {
            if api != current.api {
                return Err(Error::new(347,"APIMismatchError",format!("API parameter mismatch: {name} used params {api}, the transaction's first command used {}",current.api)));
            }
        }
        if start {
            if active == number {
                return Err(Error::new(117,"ConflictingOperationInProgress","Only servers in a sharded cluster can start a new transaction at the active transaction number"));
            }
            let (level, provenance) = node.transaction_read(command, name)?;
            self.highest = Some(number);
            self.state = State::Aborted;
            let mut pending = store.begin_batch(worker)?;
            pending.number = Some(number);
            return Ok(Some(Open {
                activity: node.metrics.start(),
                pending,
                route: None,
                level,
                provenance,
                deadline: Instant::now() + node.limits.lifetime(),
                api,
            }));
        }
        if active != number || matches!(self.state, State::Retryable) {
            return Err(Error::new(251,"NoSuchTransaction",format!("Given transaction number {number} on session {id} using txnRetryCounter 0 does not match any in-progress transactions. The active transaction number is {active}")));
        }
        match self.state {
            State::Committed(ref receipt) if name == "commitTransaction" => {
                let original = receipt.as_ref().map(|c| c.listener);
                if let Some(started) = recovery.filter(|_| original != Some(endpoint())) {
                    node.metrics.recovered(started);
                }
                Ok(None)
            }
            State::Committed(_) => Err(Error::new(
                256,
                "TransactionCommitted",
                format!("Transaction with {{ txnNumber: {number} }} has been committed."),
            )),
            State::CoordinatorFailed => Err(Error::new(
                251,
                "NoSuchTransaction",
                format!("Transaction with {{ txnNumber: {number}, txnRetryCounter: 0 }} has been aborted because an earlier command in this transaction failed."),
            )),
            State::Aborted => Err(Error::new(
                251,
                "NoSuchTransaction",
                format!("Transaction with {{ txnNumber: {number} }} has been aborted."),
            )),
            State::Open(_) => {
                let State::Open(mut open) = std::mem::replace(&mut self.state, State::Aborted) else {
                    unreachable!()
                };
                open.activity.activate();
                Ok(Some(open))
            }
            State::Retryable => unreachable!(),
        }
    }

    pub(crate) fn retain(&mut self, mut open: Open) {
        open.activity.idle();
        self.state = State::Open(open);
    }

    /// A prepare is admitted only for an existing member transaction.
    /// Its private view must never be re-created from the prepare request.
    pub(crate) fn prepare(&mut self, number: i64) -> Result<Open> {
        self.expire();
        if self.highest != Some(number)
            || !matches!(&self.state, State::Open(open) if open.route.is_none() && open.level == "snapshot")
        {
            return Err(Error::new(
                251,
                "NoSuchTransaction",
                "Missing snapshot participant",
            ));
        }
        let State::Open(open) = std::mem::replace(&mut self.state, State::Aborted) else {
            unreachable!()
        };
        Ok(open)
    }

    pub(crate) fn resolve(&mut self, number: i64, commit: bool) {
        if self.highest == Some(number) {
            if commit {
                self.committed(None);
            } else {
                self.state = State::Aborted;
            }
        }
    }

    pub(crate) fn committed(&mut self, writer: Option<&str>) {
        self.state = State::Committed(Some(Commit {
            listener: endpoint(),
            writer: writer.map(Box::from),
        }));
    }

    pub(crate) fn commit_token(&self) -> Document {
        // Only mutations persist a local transaction record. On a fresh
        // router the local config shard can therefore recover this decision.
        // Never reflect a token supplied by the caller.
        let writer = match &self.state {
            State::Committed(None) => Some("config"),
            State::Committed(Some(commit)) => commit.writer.as_deref(),
            _ => unreachable!("recovery token requires a committed transaction"),
        };
        writer.map_or_else(Document::new, |id| doc! {"recoveryShardId":id})
    }

    pub(crate) fn coordinator_failed(&mut self) {
        self.state = State::CoordinatorFailed;
    }
}
