//! Process counters follow the lifetime of the checked out transaction.
//! A statement that exits early drops its activity and accounts for an abort.
use bson::{doc, Document};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
struct Counters {
    last: Option<Document>,
    started: i64,
    committed: i64,
    aborted: i64,
    active: i64,
    inactive: i64,
    collection_writes: i64,
    commands: i64,
    statements: i64,
}

#[derive(Default, Clone)]
pub(crate) struct Metrics(Arc<Mutex<Counters>>);

impl Metrics {
    fn lock(&self) -> MutexGuard<'_, Counters> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn snapshot(&self) -> Document {
        let s = self.lock();
        let mut report = doc! {
            "retriedCommandsCount":s.commands,
            "retriedStatementsCount":s.statements,
            "transactionsCollectionWriteCount":s.collection_writes,
            "currentActive":s.active,
            "currentInactive":s.inactive,
            "currentOpen":s.active+s.inactive,
            "totalAborted":s.aborted,
            "totalCommitted":s.committed,
            "totalStarted":s.started,
            "totalPrepared":0_i64,
            "totalPreparedThenCommitted":0_i64,
            "totalPreparedThenAborted":0_i64,
            "currentPrepared":0_i64,
        };
        if let Some(last) = &s.last {
            report.insert("lastCommittedTransaction", last);
        }
        report
    }

    pub(crate) fn start(&self) -> Activity {
        let mut s = self.lock();
        s.started += 1;
        s.active += 1;
        Activity {
            metrics: self.clone(),
            phase: Phase::Active,
        }
    }

    pub(crate) fn write(&self) -> WriteStats<'_> {
        WriteStats {
            metrics: self,
            last_insert: None,
            replayed: 0,
            writes: 0,
        }
    }
}

enum Phase {
    Active,
    Idle,
    Committed,
}

pub(crate) struct Activity {
    metrics: Metrics,
    phase: Phase,
}

impl Activity {
    pub(super) fn activate(&mut self) {
        debug_assert!(matches!(self.phase, Phase::Idle));
        let mut s = self.metrics.lock();
        s.inactive -= 1;
        s.active += 1;
        self.phase = Phase::Active;
    }

    pub(super) fn idle(&mut self) {
        debug_assert!(matches!(self.phase, Phase::Active));
        let mut s = self.metrics.lock();
        s.active -= 1;
        s.inactive += 1;
        self.phase = Phase::Idle;
    }

    pub(crate) fn commit_prepared(mut self, report: Document) {
        self.activate();
        self.commit(true, report);
    }

    pub(crate) fn commit(mut self, changed: bool, report: Document) {
        debug_assert!(matches!(self.phase, Phase::Active));
        let mut s = self.metrics.lock();
        s.active -= 1;
        s.committed += 1;
        s.collection_writes += i64::from(changed);
        s.last = Some(report);
        self.phase = Phase::Committed;
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        let mut s = self.metrics.lock();
        match self.phase {
            Phase::Active => s.active -= 1,
            Phase::Idle => s.inactive -= 1,
            Phase::Committed => return,
        }
        s.aborted += 1;
    }
}

// MongoDB groups contiguous successful inserts to one namespace as a
// single session collection write. Replays count once per command and
// once per previously executed statement, even after a partial success.
pub(crate) struct WriteStats<'a> {
    metrics: &'a Metrics,
    last_insert: Option<usize>,
    replayed: i64,
    writes: i64,
}

impl WriteStats<'_> {
    pub(crate) fn begin(&mut self) -> Option<usize> {
        self.last_insert.take()
    }

    pub(crate) fn replay(&mut self) {
        self.replayed += 1;
    }

    pub(crate) fn saved(&mut self, insert: Option<usize>, previous: Option<usize>) {
        if insert.is_none() || insert != previous {
            self.writes += 1;
        }
        self.last_insert = insert;
    }
}

impl Drop for WriteStats<'_> {
    fn drop(&mut self) {
        let mut s = self.metrics.lock();
        s.collection_writes += self.writes;
        s.statements += self.replayed;
        s.commands += i64::from(self.replayed > 0);
    }
}
