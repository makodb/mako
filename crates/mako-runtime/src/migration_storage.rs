//! Engine-neutral storage effects for the sharding actor. The actor owns range
//! policy; its range guard authorizes every mutation before the OCC + 2PC driver.
use crate::{
    migration::Schema,
    storage::{engine, CommitPermit, Store},
    wire::{Error, ErrorCode, Result, TableKey},
};
use mako_storage_api as api;
use sto_core::clock::distributed::CommitTime;
use sto_core::protocol::{
    commit::{self, Effects},
    journal::{self, Member, Outcome, Record, Transaction, TransactionId},
};
const _: () = assert!(mako_sharding::wire::COPY_FRAME_BYTES + 256 < crate::wire::MAX_BYTES);
use std::{
    io::Read,
    ops::Bound,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

pub(crate) struct Row {
    pub coordinate: Vec<u8>,
    pub key: Vec<u8>,
    pub value: Vec<u8>,
}
pub(crate) struct Worker {
    worker: api::Worker,
    store: Arc<Store>,
    schema: Arc<Schema>,
    incarnation: u64,
    attempt: u64,
}
impl Worker {
    pub fn new(store: Arc<Store>, schema: Arc<Schema>) -> Result<Self> {
        let mut nonce = [0; 8];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut nonce))
            .map_err(|e| Error::new(ErrorCode::Fatal, e.to_string()))?;
        Ok(Self {
            worker: store.database.worker().map_err(engine)?,
            store,
            schema,
            incarnation: u64::from_ne_bytes(nonce).max(1),
            attempt: 0,
        })
    }
    pub fn scan(
        &mut self,
        catalog: u64,
        lo: &[u8],
        hi: Option<&[u8]>,
        after: Option<(&[u8], &[u8])>,
    ) -> Result<Option<Row>> {
        self.store.health()?;
        crate::migration_ranges::scan(&self.store, catalog, lo, hi)?;
        let permit = self.store.log.admit()?;
        if crate::migration_metadata::row_authority()
            .is_some_and(|term| permit.authority() != Some(term))
        {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "migration row authority changed",
            ));
        }
        if hi.is_some_and(|hi| hi <= lo) {
            return Err(Error::new(ErrorCode::Invalid, "empty migration range"));
        }
        let warehouse = self.schema.spec(catalog)?.warehouse;
        let (after_coordinate, after_key) = after.unwrap_or_default();
        let raw = if warehouse {
            None
        } else {
            Some(
                shard_host_core::scan_arguments(
                    u32::from(hi.is_some()),
                    u32::from(after.is_some()),
                    lo,
                    hi.unwrap_or_default(),
                    after_coordinate,
                    after_key,
                )
                .map_err(|_| Error::new(ErrorCode::Invalid, "invalid migration scan bounds"))?,
            )
        };
        for (key, table) in self
            .store
            .tables()
            .into_iter()
            .filter(|(key, _)| key.table == catalog)
        {
            let coordinate = key.warehouse.to_be_bytes();
            let (lower, upper) = if warehouse {
                let lower = match shard_host_core::fixed_scan(
                    &coordinate,
                    lo,
                    hi.unwrap_or_default(),
                    hi.is_some(),
                    after_coordinate,
                    after.is_some(),
                ) {
                    shard_host_core::FixedScan::Skip => continue,
                    shard_host_core::FixedScan::Stop => break,
                    shard_host_core::FixedScan::AllKeys => Bound::Unbounded,
                    shard_host_core::FixedScan::AfterKey => Bound::Excluded(after_key),
                };
                (lower, Bound::Unbounded)
            } else {
                match raw.as_ref().expect("raw scan decision") {
                    shard_host_core::ScanStart::Exhausted => return Ok(None),
                    shard_host_core::ScanStart::Rows { lower, upper } => {
                        let lower = match lower {
                            shard_host_core::ScanLower::Included(k) => Bound::Included(*k),
                            shard_host_core::ScanLower::Excluded(k) => Bound::Excluded(*k),
                        };
                        (lower, upper.map_or(Bound::Unbounded, Bound::Excluded))
                    }
                }
            };
            let mut participant = self.worker.begin_participant(0).map_err(engine)?;
            let rows = participant
                .scan(&table.tree, lower, upper, false, 1)
                .map_err(engine)?;
            participant.lock().map_err(engine)?;
            participant.validate().map_err(engine)?;
            participant.finish(true).map_err(engine)?;
            permit.check()?;
            if let Some(row) = rows.rows.into_iter().next() {
                return Ok(Some(Row {
                    coordinate: if warehouse {
                        coordinate.to_vec()
                    } else {
                        row.key.clone()
                    },
                    key: row.key,
                    value: row.value,
                }));
            }
        }
        permit.check()?;
        Ok(None)
    }
    pub fn put(&mut self, table: u64, coordinate: &[u8], key: &[u8], value: &[u8]) -> Result<()> {
        self.write(table, coordinate, key, Some(value))
    }
    pub fn remove(&mut self, table: u64, coordinate: &[u8], key: &[u8]) -> Result<()> {
        self.write(table, coordinate, key, None)
    }
    fn write(
        &mut self,
        table: u64,
        coordinate: &[u8],
        key: &[u8],
        value: Option<&[u8]>,
    ) -> Result<()> {
        self.store.health()?;
        crate::migration_ranges::point(&self.store, table, coordinate)?;
        let warehouse = if self.schema.spec(table)?.warehouse {
            u32::from_be_bytes(
                coordinate
                    .try_into()
                    .map_err(|_| Error::new(ErrorCode::Invalid, "invalid warehouse coordinate"))?,
            )
        } else {
            if coordinate != key {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "raw coordinate differs from key",
                ));
            }
            0
        };
        let table = self.store.table(TableKey { table, warehouse })?;
        let mut permit = self.store.log.admit()?;
        if crate::migration_metadata::row_authority()
            .is_some_and(|term| permit.authority() != Some(term))
        {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "migration row authority changed",
            ));
        }
        self.attempt = self.attempt.checked_add(1).ok_or_else(|| {
            Error::new(ErrorCode::Capacity, "migration transaction IDs exhausted")
        })?;
        let term = self.store.term.load(Ordering::Acquire);
        let mut participant = self.worker.begin_participant(term).map_err(engine)?;
        let changed = participant
            .mutate(
                &table.tree,
                table.log_id,
                if value.is_some() {
                    api::Mutation::Put
                } else {
                    api::Mutation::Remove
                },
                key,
                value.unwrap_or_default(),
                false,
            )
            .map_err(engine)?;
        if !changed && value.is_none() {
            participant
                .mutate(
                    &table.tree,
                    table.log_id,
                    api::Mutation::Put,
                    key,
                    &[],
                    false,
                )
                .map_err(engine)?;
            participant
                .mutate(
                    &table.tree,
                    table.log_id,
                    api::Mutation::Remove,
                    key,
                    &[],
                    false,
                )
                .map_err(engine)?;
        }
        commit_participant(
            participant,
            &self.store,
            term,
            TransactionId {
                coordinator: self.store.owner,
                worker: u32::MAX,
                incarnation: self.incarnation,
                attempt: self.attempt,
                token: [0; 2],
            },
            &mut *permit,
        )
        .map(|_| ())
    }
}

pub(crate) fn commit_participant(
    participant: api::Participant<'_>,
    store: &Arc<Store>,
    term: u32,
    id: TransactionId,
    permit: &mut dyn CommitPermit,
) -> Result<CommitTime> {
    let mut effects = One {
        participant: Some(participant),
        store,
        term,
        id,
        permit,
        transaction: None,
        voted: false,
        unprepared: false,
        phase: "lock",
    };
    let cause = match commit::coordinate(&mut effects) {
        Ok(completion) if completion.acknowledged && completion.outcome == Outcome::Commit => {
            return Ok(completion.transaction.commit_time);
        }
        Ok(completion) if completion.acknowledged && completion.outcome == Outcome::Abort => {
            // A lost Prepare reply is no longer ambiguous after a saved
            // Abort and successful cleanup. The row callback must know this.
            return Err(completion
                .failure
                .filter(|error| error.code != ErrorCode::Unknown)
                .unwrap_or_else(aborted));
        }
        Ok(completion) => completion
            .delivery_failure
            .expect("unacknowledged completion"),
        Err(error) if error.code == ErrorCode::Unknown => error,
        Err(error) => return Err(error),
    };
    let kind = match id.worker {
        u32::MAX => "migration row",
        n if n == u32::MAX - 1 => "participant metadata",
        _ => "coordinator metadata",
    };
    eprintln!(
        "resolving {kind} {id:?} term={:?} phase={}: {cause}",
        effects.permit.authority(),
        effects.phase
    );
    match effects.resolve() {
        Ok(Some(time)) => Ok(time),
        Ok(None) => Err(aborted()),
        Err(failure) => {
            if let Some(participant) = effects.participant.take() {
                participant.retain();
            }
            let error = Error::new(
                ErrorCode::Unknown,
                format!("internal storage outcome requires recovery: {kind} {id:?} {}: {cause}, {failure}", effects.phase),
            );
            store.fence(error.clone());
            Err(error)
        }
    }
}

fn aborted() -> Error {
    Error::new(ErrorCode::Conflict, "internal transaction aborted")
}

struct One<'a, 'worker> {
    participant: Option<api::Participant<'worker>>,
    store: &'a Arc<Store>,
    term: u32,
    id: TransactionId,
    permit: &'a mut dyn CommitPermit,
    transaction: Option<Transaction>,
    // An acknowledged Prepare authenticated this worker's exact payload.
    voted: bool,
    // Only failed registration lets the driver release rows before recovery.
    unprepared: bool,
    phase: &'static str,
}
impl One<'_, '_> {
    fn apply(&self, record: &Record) -> Result<journal::Entry> {
        match self.permit.authority() {
            Some(term) => self.store.log.apply_at(record, term),
            None => self.store.journal.apply(record),
        }
    }

    /// Keep the original worker and permit until the log settles. Never
    /// re-run the mutation or propose Commit in recovery. A follower can
    /// observe a terminal record but only a leader can order a new one.
    fn resolve(&mut self) -> Result<Option<CommitTime>> {
        const POLL: Duration = Duration::from_millis(20);
        let transaction = self
            .transaction
            .take()
            .ok_or_else(|| Error::new(ErrorCode::Fatal, "internal registration unavailable"))?;
        if self.participant.is_none() && !self.unprepared {
            return Err(Error::new(
                ErrorCode::Fatal,
                "native publication or cleanup failed",
            ));
        }
        loop {
            self.store.health()?;
            let entry = match self.permit.internal_entry() {
                Ok(Some(entry)) => entry,
                // Begin was rejected or displaced before any vote. The
                // verified driver has already released the unprepared rows.
                Ok(None) if self.unprepared => return Ok(None),
                Ok(None) => {
                    return Err(Error::new(
                        ErrorCode::Fatal,
                        "registered transaction missing",
                    ))
                }
                Err(e) if e.code == ErrorCode::Busy => {
                    std::thread::sleep(POLL);
                    continue;
                }
                Err(e) => return Err(e),
            };
            journal::acknowledge(&Record::Begin(transaction.clone()), &entry)?;
            entry.validate(self.store.owner, transaction.durable)?;
            if (entry.decision == Some(Outcome::Commit) && !self.voted)
                || (self.voted && entry.participant.is_none())
            {
                return Err(Error::new(
                    ErrorCode::Fatal,
                    "internal vote does not match the journal",
                ));
            }
            let record = if let Some(outcome) = entry.decision {
                let complete = Record::Complete {
                    transaction: transaction.clone(),
                    outcome,
                };
                if !entry.unresolved() {
                    // A registration-only Abort has no participant to complete.
                    if entry.participant.is_some() {
                        journal::acknowledge(&complete, &entry)?;
                    }
                    if !self.unprepared {
                        self.publish(&transaction, outcome)?;
                    }
                    return Ok((outcome == Outcome::Commit).then_some(transaction.commit_time));
                }
                complete
            } else {
                Record::Decide {
                    transaction: transaction.clone(),
                    outcome: Outcome::Abort,
                }
            };
            let status = self.store.log.replica_status(self.store.owner);
            if status.leader {
                // apply_at takes a fresh quorum barrier and checks this term.
                // A concurrent decision wins by journal CAS. Read it back.
                match self.store.log.apply_at(&record, status.term) {
                    Ok(_) => continue,
                    Err(e)
                        if matches!(
                            e.code,
                            ErrorCode::Unknown
                                | ErrorCode::RouteChanged
                                | ErrorCode::Busy
                                | ErrorCode::Transport
                                | ErrorCode::Conflict
                        ) => {}
                    Err(e) => return Err(e),
                }
            }
            std::thread::sleep(POLL);
        }
    }
    fn publish(&mut self, transaction: &Transaction, outcome: Outcome) -> Result<()> {
        self.store.log.publish(transaction.id, &mut || {
            let mut participant = self.participant.take().ok_or_else(|| {
                Error::new(ErrorCode::Invalid, "migration participant already finished")
            })?;
            if outcome == Outcome::Commit {
                participant
                    .install(transaction.commit_time.timestamp())
                    .map_err(engine)?;
            }
            participant
                .finish(outcome == Outcome::Commit)
                .map_err(engine)?;
            Ok(())
        })
    }
}
impl Effects for One<'_, '_> {
    fn participants(&self) -> usize {
        1
    }
    fn lock(&mut self, _: usize) -> Result<()> {
        self.permit.check()?;
        self.participant.as_mut().unwrap().lock().map_err(engine)
    }
    fn register(&mut self) -> Result<Transaction> {
        self.permit.check()?;
        let timestamp = self
            .participant
            .as_mut()
            .unwrap()
            .timestamp()
            .map_err(engine)?;
        let endpoint =
            self.store.endpoint.read().clone().ok_or_else(|| {
                Error::new(ErrorCode::Invalid, "migration storage endpoint missing")
            })?;
        let origin = self
            .store
            .owner
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "timestamp origin exhausted"))?;
        let timestamp = timestamp
            .with_origin(origin)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "invalid timestamp origin"))?;
        let term = sto_core::clock::distributed::DistributedTerm::new(self.term)
            .map_err(|e| Error::new(ErrorCode::Invalid, e.to_string()))?;
        let transaction = Transaction {
            version: journal::VERSION,
            id: self.id,
            commit_time: CommitTime::new(timestamp, term),
            durable: self.store.journal.durable(),
            members: vec![Member {
                owner: self.store.owner,
                endpoints: vec![endpoint],
                lease: self.id.attempt,
            }],
        };
        if self.permit.authority().is_some() {
            self.permit.own_internal(&transaction)?;
        }
        self.transaction = Some(transaction.clone());
        self.phase = "begin";
        self.apply(&Record::Begin(transaction.clone()))?;
        Ok(transaction)
    }
    fn prepare(&mut self, _: usize, transaction: &Transaction) -> Result<()> {
        self.phase = "prepare";
        self.permit.check()?;
        let participant = self.participant.as_mut().unwrap();
        participant.validate().map_err(engine)?;
        let rows = participant
            .prepared_rows_for(transaction.id, transaction.commit_time)
            .map_err(engine)?;
        self.apply(&Record::Prepare {
            transaction: transaction.clone(),
            rows,
            receipt: None,
        })?;
        self.voted = true;
        #[cfg(feature = "test-hooks")]
        if self.id.worker == u32::MAX {
            mako_sharding::runtime_durability::test_pause("row-prepared");
        }
        Ok(())
    }
    fn decide(&mut self, transaction: &Transaction, outcome: Outcome) -> Result<Outcome> {
        self.phase = "decide";
        self.permit.check()?;
        self.apply(&Record::Decide {
            transaction: transaction.clone(),
            outcome,
        })?
        .decision
        .ok_or_else(|| Error::new(ErrorCode::Unknown, "migration decision not saved"))
    }
    fn complete(&mut self, _: usize, transaction: &Transaction, outcome: Outcome) -> Result<()> {
        self.phase = "complete";
        self.permit.check()?;
        self.apply(&Record::Complete {
            transaction: transaction.clone(),
            outcome,
        })?;
        self.phase = "publish";
        self.publish(transaction, outcome)
    }
    fn abort_unprepared(&mut self, _: usize) -> Result<()> {
        if let Some(participant) = self.participant.take() {
            participant.finish(false).map_err(engine)?;
            self.unprepared = true;
        }
        Ok(())
    }
}
