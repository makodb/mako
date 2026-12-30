use super::*;
use sto_core::clock::distributed::CommitTime;
pub(super) struct Envelope {
    pub op: Op,
    pub reply: mpsc::SyncSender<api::Result<Response>>,
}
pub(super) enum Op {
    Begin(u32),
    Get(u64, Vec<u8>),
    Mutate(u64, u16, api::Mutation, Vec<u8>, Vec<u8>),
    Scan(u64, Vec<u8>, Option<Vec<u8>>, bool, usize),
    Lock,
    Timestamp,
    Validate,
    Rows(Option<TransactionId>, CommitTime),
    Install(MakoTimestamp),
    Finish(bool),
    Stop,
}
pub(super) enum Response {
    Unit,
    Value(api::VersionedValue),
    Bool(bool),
    Scan(api::VersionedScan),
    Time(MakoTimestamp),
    Rows(Vec<api::RedoRow>),
    Report(api::ParticipantReport),
}
/// A refusal of the frozen writes, or an engine error met while visiting them.
struct Refused(api::Error);
impl From<sto::Error> for Refused {
    fn from(e: sto::Error) -> Self {
        Self(error(e))
    }
}
enum Phase<'a> {
    Active(sto::Transaction<'a>),
    Prepared(Box<sto::Prepared<'a>>),
    Failed,
}
/// One half-open range whose full snapshot dependency is already in the
/// attempt's maximum, including tombstones and rows beyond the scan limit.
struct ScannedRange {
    table: u64,
    lower: Vec<u8>,
    upper: Option<Vec<u8>>,
}
impl ScannedRange {
    fn covers(&self, table: u64, lower: &[u8], upper: Option<&[u8]>) -> bool {
        self.table == table
            && self.lower.as_slice() <= lower
            && self
                .upper
                .as_deref()
                .is_none_or(|end| upper.is_some_and(|hi| hi <= end))
    }
}
struct Attempt<'a> {
    // Drop the journal certificate before releasing the owner's locks.
    vote: Option<api::votes::Reservation>,
    phase: Phase<'a>,
    term: u32,
    dependency: MakoTimestamp,
    scanned: Option<ScannedRange>,
    validated: bool,
    /// The frozen writes keep the logical table and size limits.
    bounded: bool,
    installed: Option<CommitTime>,
    tables: BTreeMap<u64, u16>,
}
pub(super) fn run(
    worker: &mut sto::Worker,
    shared: &Arc<Shared>,
    receiver: &mpsc::Receiver<Envelope>,
) {
    while let Ok(message) = receiver.recv() {
        match message.op {
            Op::Stop => {
                let _ = message.reply.send(Ok(Response::Unit));
                return;
            }
            Op::Begin(term) => match worker.begin() {
                Err(e) => {
                    let _ = message.reply.send(Err(error(e)));
                }
                Ok(transaction) => {
                    let _ = message.reply.send(Ok(Response::Unit));
                    let attempt = Attempt {
                        vote: None,
                        phase: Phase::Active(transaction),
                        term,
                        dependency: MakoTimestamp::ZERO,
                        scanned: None,
                        validated: false,
                        bounded: false,
                        installed: None,
                        tables: BTreeMap::new(),
                    };
                    if serve(attempt, shared, receiver) {
                        return;
                    }
                }
            },
            _ => {
                let _ = message
                    .reply
                    .send(Err(api::Error::invalid("no active participant")));
            }
        }
    }
}
fn serve(mut attempt: Attempt<'_>, shared: &Shared, receiver: &mpsc::Receiver<Envelope>) -> bool {
    while let Ok(message) = receiver.recv() {
        match message.op {
            Op::Stop => {
                let _ = message.reply.send(Ok(Response::Unit));
                return true;
            }
            Op::Finish(committed) => {
                let result = attempt.finish(committed);
                let _ = message.reply.send(result.map(Response::Report));
                return false;
            }
            op => {
                let result = attempt.apply(op, shared);
                let _ = message.reply.send(result);
            }
        }
    }
    false
}
impl<'a> Attempt<'a> {
    fn active(&mut self) -> api::Result<&mut sto::Transaction<'a>> {
        match &mut self.phase {
            Phase::Active(tx) => Ok(tx),
            _ => Err(api::Error::invalid("participant writes/reads frozen")),
        }
    }
    fn lock(&mut self) -> api::Result<()> {
        if matches!(self.phase, Phase::Prepared(_)) {
            return Ok(());
        }
        match std::mem::replace(&mut self.phase, Phase::Failed) {
            Phase::Active(tx) => {
                self.scanned = None;
                self.phase = Phase::Prepared(Box::new(
                    tx.prepare(sto::RequestId {
                        client: 1,
                        sequence: 1,
                    })
                    .map_err(error)?,
                ));
                Ok(())
            }
            _ => Err(api::Error::invalid("failed participant")),
        }
    }
    fn bind(&mut self, time: CommitTime) -> api::Result<()> {
        if !self.validated || self.installed.is_some() || time.term().get() != self.term {
            return Err(api::Error::invalid("invalid prepared logical time/state"));
        }
        if time.timestamp() <= self.dependency {
            return Err(error(sto::Error::StaleCommitTime));
        }
        let Phase::Prepared(prepared) = &mut self.phase else {
            return Err(api::Error::invalid("participant not prepared"));
        };
        if !self.bounded {
            // Every first installation passes here, also a local commit that
            // never builds redo. Later the journal, a seed and Masstree must
            // accept these rows. The engine's own command budget is larger.
            let tables = &self.tables;
            prepared
                .visit_writes(|table, key, value| {
                    let logical = tables.get(&table).copied().unwrap_or_default();
                    sto_core::protocol::redo::check_payload(logical, key, value)
                        .map_err(|e| Refused(api::Error::invalid(e.to_string())))
                })
                .map_err(|refused| refused.0)?;
            self.bounded = true;
        }
        prepared.admit_distributed(time).map_err(error)
    }
    fn rows(
        &mut self,
        id: Option<TransactionId>,
        commit_time: CommitTime,
        shared: &Shared,
    ) -> api::Result<Vec<api::RedoRow>> {
        self.bind(commit_time)?;
        if let Some(vote) = &self.vote {
            if id.is_some_and(|id| id != vote.id) {
                return Err(api::Error::invalid("changed participant identity"));
            }
            return Ok(vote.rows.to_vec());
        }
        let Phase::Prepared(prepared) = &mut self.phase else {
            unreachable!()
        };
        if prepared.is_read_only() {
            if let Some(id) = id {
                self.vote = Some(shared.votes.register(id, commit_time, Vec::new())?);
            }
            return Ok(Vec::new());
        }
        let command = sto::Command::decode(prepared.bytes().map_err(error)?).map_err(error)?;
        let sto::CommandBody::Transaction { mutations, .. } = command.body else {
            return Err(api::Error::invalid("nontransaction intent"));
        };
        let mut logical = Vec::new();
        for m in mutations {
            let table = *self
                .tables
                .get(&m.table)
                .ok_or_else(|| api::Error::invalid("unbound prepared table"))?;
            // Test/local tables may use caller-supplied logical IDs. A
            // persistent vote must name the very row whose lock we hold.
            if id.is_some() && u64::from(table) != m.table {
                return Err(api::Error::invalid(
                    "journal table differs from locked table",
                ));
            }
            logical.push(api::RedoRow {
                table,
                key: m.key,
                value: m.value,
                commit_time,
            });
        }
        // The command is ordered by physical table ID. Local tables can carry
        // caller-supplied logical IDs in another order.
        sto_core::protocol::redo::sort(&mut logical);
        if let Some(id) = id {
            let vote = shared.votes.register(id, commit_time, logical)?;
            // The certified row vector replaces the temporary command bytes.
            // STO retains the original intents until finish or rollback.
            prepared.take_bytes().map_err(error)?;
            let rows = vote.rows.to_vec();
            self.vote = Some(vote);
            return Ok(rows);
        }
        Ok(logical)
    }
    fn apply(&mut self, op: Op, shared: &Shared) -> api::Result<Response> {
        match op {
            Op::Get(table, key) => {
                let tx = self.active()?;
                let value = tx.get(table, &key).map_err(error)?;
                let commit_time = tx.distributed_time(table, &key).map_err(error)?;
                self.dependency = self.dependency.max(commit_time.timestamp());
                Ok(Response::Value(api::VersionedValue { value, commit_time }))
            }
            Op::Mutate(table, logical, mutation, key, value) => {
                if self.tables.get(&table).is_some_and(|old| *old != logical)
                    || self
                        .tables
                        .iter()
                        .any(|(id, old)| *id != table && *old == logical)
                {
                    return Err(api::Error::invalid("conflicting logical table binding"));
                }
                let tx = self.active()?;
                let old = tx.get(table, &key).map_err(error)?;
                let commit_time = tx.distributed_time(table, &key).map_err(error)?;
                let changed = match mutation {
                    api::Mutation::Insert if old.is_some() => false,
                    api::Mutation::Remove if old.is_none() => false,
                    api::Mutation::Remove => {
                        tx.delete(table, &key).map_err(error)?;
                        true
                    }
                    _ => {
                        tx.put(table, &key, &value).map_err(error)?;
                        true
                    }
                };
                self.dependency = self.dependency.max(commit_time.timestamp());
                if changed {
                    self.tables.insert(table, logical);
                }
                Ok(Response::Bool(changed))
            }
            Op::Scan(table, lower, upper, reverse, limit) => {
                let covered = self
                    .scanned
                    .as_ref()
                    .is_some_and(|range| range.covers(table, &lower, upper.as_deref()));
                let mut dependency = self.dependency;
                let tx = self.active()?;
                let rows = if reverse {
                    tx.reverse_scan(table, &lower, upper.as_deref(), limit)
                } else {
                    tx.scan(table, &lower, upper.as_deref(), limit)
                }
                .map_err(error)?;
                // Page construction asks for one row at a time. A continuation
                // only narrows the range on the same immutable snapshot. Still
                // scan for staged writes, record the predicate and observe each
                // row below. Empty results lack distributed_time's fence check.
                if !covered || rows.is_empty() {
                    dependency = dependency.max(
                        tx.distributed_range_dependency(table, &lower, upper.as_deref())
                            .map_err(error)?,
                    );
                }
                let mut result = Vec::new();
                for (key, value) in rows {
                    let commit_time = tx.distributed_time(table, &key).map_err(error)?;
                    result.push(api::VersionedRow {
                        key,
                        value,
                        commit_time,
                    });
                }
                self.dependency = dependency;
                if !covered {
                    self.scanned = Some(ScannedRange {
                        table,
                        lower,
                        upper,
                    });
                }
                Ok(Response::Scan(api::VersionedScan {
                    rows: result,
                    read_dependency: self.dependency,
                }))
            }
            Op::Lock => {
                self.lock()?;
                Ok(Response::Unit)
            }
            Op::Timestamp => {
                if matches!(self.phase, Phase::Failed) {
                    return Err(api::Error::invalid("failed participant"));
                }
                Ok(Response::Time(shared.timestamp(self.dependency)?))
            }
            Op::Validate => {
                if self.installed.is_some() {
                    return Err(api::Error::invalid("already installed"));
                }
                if !self.validated {
                    self.lock()?;
                    let Phase::Prepared(prepared) = &mut self.phase else {
                        unreachable!()
                    };
                    if let Err(e) = prepared.certify() {
                        self.phase = Phase::Failed;
                        return Err(error(e));
                    }
                    self.validated = true;
                }
                Ok(Response::Unit)
            }
            Op::Rows(id, time) => Ok(Response::Rows(self.rows(id, time, shared)?)),
            Op::Install(timestamp) => {
                let commit_time = CommitTime::new(
                    timestamp,
                    sto_core::clock::distributed::DistributedTerm::new(self.term)
                        .map_err(|e| api::Error::invalid(e.to_string()))?,
                );
                // Local transactions have no Prepare record. For 2PC this
                // only matches the immutable vote, even after publication.
                self.bind(commit_time)?;
                self.vote.take();
                let Phase::Prepared(prepared) = &mut self.phase else {
                    unreachable!()
                };
                if prepared.is_read_only() {
                    prepared.complete_read_only().map_err(error)?;
                } else {
                    prepared.install_distributed(commit_time).map_err(error)?;
                }
                sto_core::clock::distributed::global_distributed().observe(timestamp);
                self.installed = Some(commit_time);
                Ok(Response::Unit)
            }
            _ => Err(api::Error::invalid("invalid active operation")),
        }
    }
    fn finish(mut self, committed: bool) -> api::Result<api::ParticipantReport> {
        if committed && self.installed.is_none() {
            match &mut self.phase {
                Phase::Prepared(p) if p.is_read_only() && self.validated => {
                    p.complete_read_only().map_err(error)?;
                }
                _ => return Err(api::Error::invalid("commit before installation")),
            }
        }
        Ok(api::ParticipantReport {
            disposition: if committed || self.installed.is_some() {
                1
            } else {
                2
            },
            commit_time: self.installed.unwrap_or_default(),
            read_dependency: self.dependency,
            empty: true,
            phase: 0,
        })
    }
}
