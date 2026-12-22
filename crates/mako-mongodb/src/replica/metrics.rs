//! Process counters follow each checked out transaction. Keep separate
//! lifetimes for the router and its local participant, which may join later
//! or never join. Dropping an unfinished activity accounts for an abort.
use bson::{doc, Document};
use std::sync::{Arc, Mutex, MutexGuard};

mod router;
#[cfg(test)]
mod tests;

#[derive(Default)]
struct Lifetime {
    started: i64,
    committed: i64,
    aborted: i64,
    active: i64,
    inactive: i64,
}

impl Lifetime {
    fn start(&mut self) {
        self.started += 1;
        self.active += 1;
    }

    fn document(&self) -> Document {
        doc! {
            "currentActive":self.active,
            "currentInactive":self.inactive,
            "currentOpen":self.active+self.inactive,
            "totalAborted":self.aborted,
            "totalCommitted":self.committed,
            "totalStarted":self.started,
        }
    }
}

#[derive(Default)]
struct Counters {
    member: Lifetime,
    routers: [router::Router; 2],
    last: Option<Document>,
    prepared: i64,
    prepared_commits: i64,
    prepared_aborts: i64,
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

    /// An already committed session has no open activity. Only the
    /// receiving router resolves the outcome, without enrolling members.
    pub(crate) fn recovered(&self, started: std::time::Instant) {
        if let Some(slot) = router::slot() {
            self.lock().routers[slot].recovered(started);
        }
    }

    pub(crate) fn snapshot(&self) -> Document {
        let s = self.lock();
        if let Some(index) = router::slot() {
            return s.routers[index].snapshot();
        }
        let mut report = s.member.document();
        report.extend(doc! {
            "retriedCommandsCount":s.commands,
            "retriedStatementsCount":s.statements,
            "transactionsCollectionWriteCount":s.collection_writes,
            "totalPrepared":s.prepared,
            "totalPreparedThenCommitted":s.prepared_commits,
            "totalPreparedThenAborted":s.prepared_aborts,
            "currentPrepared":s.prepared - s.prepared_commits - s.prepared_aborts,
        });
        if let Some(last) = &s.last {
            report.insert("lastCommittedTransaction", last);
        }
        report
    }

    pub(crate) fn start(&self) -> Activity {
        let router = router::slot().map(|slot| Box::new(router::Routing::new(slot)));
        let activity = Activity {
            metrics: self.clone(),
            phase: Phase::Active,
            member: router.is_none(),
            router,
            prepared: false,
        };
        activity.update(&mut self.lock(), Lifetime::start);
        activity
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
    member: bool,
    router: Option<Box<router::Routing>>,
    prepared: bool,
}

impl Activity {
    fn update(&self, counts: &mut Counters, change: impl Fn(&mut Lifetime)) {
        if let Some(router) = &self.router {
            change(&mut counts.routers[router.slot].lifetime);
        }
        if self.member {
            change(&mut counts.member);
        }
    }

    pub(crate) fn contact(&mut self, remote: bool) {
        let Some(route) = &mut self.router else {
            return;
        };
        let mut s = self.metrics.lock();
        if !self.member && !remote {
            s.member.start();
        }
        route.target(&mut s.routers[route.slot], &mut self.member, remote);
    }

    pub(crate) fn terminal(&mut self, commit: bool, local_write: bool, remote_write: bool) {
        if let Some(route) = &mut self.router {
            let writers = usize::from(local_write) + usize::from(remote_write);
            route.terminal(
                &mut self.metrics.lock().routers[route.slot],
                self.member,
                commit,
                writers,
            );
        }
    }

    pub(super) fn activate(&mut self) {
        debug_assert!(matches!(self.phase, Phase::Idle));
        self.update(&mut self.metrics.lock(), |s| {
            s.inactive -= 1;
            s.active += 1;
        });
        self.phase = Phase::Active;
    }

    pub(super) fn idle(&mut self) {
        debug_assert!(matches!(self.phase, Phase::Active));
        self.update(&mut self.metrics.lock(), |s| {
            s.active -= 1;
            s.inactive += 1;
        });
        self.phase = Phase::Idle;
    }

    pub(crate) fn prepared(&mut self) {
        debug_assert!(self.member && !self.prepared);
        self.metrics.lock().prepared += 1;
        self.prepared = true;
    }

    pub(crate) fn commit_prepared(mut self, report: Document) {
        self.activate();
        self.commit(true, report);
    }

    pub(crate) fn commit(mut self, changed: bool, report: Document) {
        debug_assert!(matches!(self.phase, Phase::Active));
        let mut s = self.metrics.lock();
        self.update(&mut s, |lifetime| {
            lifetime.active -= 1;
            lifetime.committed += 1;
        });
        if let Some(route) = &self.router {
            route.commit(&mut s.routers[route.slot]);
        }
        if self.member {
            s.prepared_commits += i64::from(self.prepared);
            s.collection_writes += i64::from(changed);
            s.last = Some(report);
        }
        self.phase = Phase::Committed;
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        if matches!(self.phase, Phase::Committed) {
            return;
        }
        let mut counts = self.metrics.lock();
        self.update(&mut counts, |s| {
            match self.phase {
                Phase::Active => s.active -= 1,
                Phase::Idle => s.inactive -= 1,
                Phase::Committed => unreachable!(),
            }
            s.aborted += 1;
        });
        counts.prepared_aborts += i64::from(self.prepared);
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
