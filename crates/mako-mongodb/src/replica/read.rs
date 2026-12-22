//! Admit reads against a durable applied position. A caller's cluster time
//! may explain a causal dependency on another voter. It never makes data
//! visible locally and cannot advance the timestamp used by a later writer.
use super::*;

const POLL: Duration = Duration::from_millis(20);

#[derive(Default)]
pub(super) struct Readers {
    lock: Mutex<()>,
    changed: Condvar,
}

impl Readers {
    pub(super) fn wake(&self) {
        // Serialize with the final condition check before parking. This lock
        // has no dependency on the catalog, topology or a session checkout.
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.changed.notify_all();
    }
}

fn not_primary() -> Error {
    Error::new(
        10107,
        "NotWritablePrimary",
        "cannot satisfy linearizable read concern on non-primary node",
    )
}

impl Node {
    /// An idle shard can lag a causal read on the other shard. Verify
    /// the applied position over the configured connection, then use
    /// a real journal entry to catch up. Gossip alone is insufficient.
    fn catch_up_shard(
        &self,
        store: &Store,
        worker: Option<&mut Worker>,
        request: Timestamp,
    ) -> Result<()> {
        let (Some(peer), Some(worker)) = (&self.shard_peer, worker) else {
            return Ok(());
        };
        if self.last() >= request
            || request > self.logical_time()
            || !self.writable_primary()
            || !peer.applied(self, None).is_ok_and(|at| at >= request)
        {
            // Ordinary read admission still enforces the bound and deadline.
            return Ok(());
        }
        crate::operation::check_wait()?;
        store.transaction(worker, |tx| {
            self.check_writable_term()?;
            if self.last() < request {
                tx.oplog_note(&doc! {"msg":"causal shard read"});
            }
            Ok(())
        })
    }

    /// Wait before checking out a retryable statement or acquiring document
    /// locks. Transactions admit their own first statement.
    pub(crate) fn admit_write_time(
        &self,
        store: &Store,
        worker: &mut Worker,
        name: &str,
        command: &Document,
    ) -> Result<()> {
        let Some(bound) = crate::read_metadata::write_time_bound(command, name) else {
            return Ok(());
        };
        if !self.initialized() {
            return Err(uninitialized());
        }
        crate::read_metadata::default_concern(&crate::request_fields::Fields::borrowed(bound))?;
        self.admit_read(store, Some(worker), command, bound)
    }

    pub(crate) fn admit_read(
        &self,
        store: &Store,
        worker: Option<&mut Worker>,
        command: &Document,
        concern: &Document,
    ) -> Result<()> {
        let deadline = crate::read_metadata::deadline(command)?;
        crate::operation::set_deadline(deadline);
        let op = concern.get_document("afterOpTime").ok();
        if concern.get_str("level") == Ok("linearizable") {
            if op.is_some() {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "afterOpTime not compatible with linearizable read concern",
                ));
            }
            // A fresh quorum round after invocation orders this read after
            // previously acknowledged writes, including across elections.
            self.check_writable_term().map_err(|_| not_primary())?;
            if let Some(group) = store.group() {
                let term = self.log_term() as u64;
                loop {
                    crate::operation::check_wait()?;
                    crate::read_metadata::check_deadline(deadline)?;
                    let limit = Duration::from_millis(250);
                    let timeout = deadline.map_or(limit, |end| {
                        end.saturating_duration_since(Instant::now()).min(limit)
                    });
                    match group.read_barrier(term, timeout) {
                        Ok(()) => break,
                        Err(raft_host::HostError::Timeout) => (),
                        Err(_) => return Err(not_primary()),
                    }
                }
                self.check_writable_term().map_err(|_| not_primary())?;
            }
            return Ok(());
        }
        let (request, term) = if let Some(op) = op {
            let term = op
                .get("t")
                .map(crate::key::numeric_integer)
                .transpose()?
                .flatten()
                .unwrap_or(-1);
            (
                op.get_timestamp("ts")
                    .map_err(|_| Error::bad_value("missing operation time"))?,
                term,
            )
        } else if let Some((field, request)) = ["afterClusterTime", "atClusterTime"]
            .into_iter()
            .find_map(|k| Some((k, concern.get_timestamp(k).ok()?)))
        {
            if request > self.logical_time() {
                let known = command
                    .get_document("$clusterTime")
                    .ok()
                    .and_then(|meta| meta.get_timestamp("clusterTime").ok());
                if known.is_none_or(|time| time < request) {
                    self.check_time(field, request)?;
                }
            }
            if field == "afterClusterTime" {
                self.catch_up_shard(store, worker, request)?;
            }
            (request, -1)
        } else {
            return Ok(());
        };
        let mut guard = self.readers.lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            crate::operation::check_wait()?;
            crate::read_metadata::check_deadline(deadline)?;
            let current = self.log_term();
            let applied = if term == -1 || term == current {
                self.last() >= request
            } else {
                current > term
            };
            if applied {
                return Ok(());
            }
            let timeout = deadline.map_or(POLL, |end| {
                end.saturating_duration_since(Instant::now()).min(POLL)
            });
            (guard, _) = self
                .readers
                .changed
                .wait_timeout(guard, timeout)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
}
