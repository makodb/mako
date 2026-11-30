use super::*;
use sto_core::clock::distributed::CommitTime;
pub(super) struct Envelope {
    pub op: Op,
    pub reply: mpsc::SyncSender<api::Result<Response>>,
}
pub(super) enum Op {
    Begin(u32),
    CaptureReadView,
    ExportReadView,
    CheckReadView,
    SealReadView,
    Get(u64, Vec<u8>),
    Mutate(u64, u16, api::Mutation, Vec<u8>, Vec<u8>),
    Scan(u64, Vec<u8>, Option<Vec<u8>>, bool, usize),
    Lock,
    Timestamp,
    Validate,
    Rows(CommitTime),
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
    ReadView(api::ReadViewCheck),
    OwnedReadView(Arc<sto::OwnedReadView>),
}
enum Phase<'a> {
    Active(sto::Transaction<'a>),
    ReadView(Option<sto::Transaction<'a>>),
    Prepared(Box<sto::Prepared<'a>>),
    Failed,
}
struct Attempt<'a> {
    phase: Phase<'a>,
    term: u32,
    dependency: MakoTimestamp,
    validated: bool,
    installed: Option<CommitTime>,
    tables: BTreeMap<u64, u16>,
    read_view_captured: bool,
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
                        phase: Phase::Active(transaction),
                        term,
                        dependency: MakoTimestamp::ZERO,
                        validated: false,
                        installed: None,
                        tables: BTreeMap::new(),
                        read_view_captured: false,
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
        if matches!(self.phase, Phase::Prepared(_) | Phase::ReadView(Some(_))) {
            return Ok(());
        }
        match std::mem::replace(&mut self.phase, Phase::Failed) {
            Phase::Active(tx) => {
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
    fn rows(
        &self,
        commit_time: CommitTime,
    ) -> api::Result<(Vec<sto::distributed::Row>, Vec<api::RedoRow>)> {
        if !self.validated
            || self.installed.is_some()
            || commit_time.term().get() != self.term
            || commit_time.timestamp() <= self.dependency
        {
            return Err(api::Error::invalid("invalid prepared logical time/state"));
        }
        if matches!(self.phase, Phase::ReadView(Some(_))) {
            return Ok((Vec::new(), Vec::new()));
        }
        let Phase::Prepared(prepared) = &self.phase else {
            return Err(api::Error::invalid("participant not prepared"));
        };
        if prepared.is_read_only() {
            return Ok((Vec::new(), Vec::new()));
        }
        let command = sto::Command::decode(prepared.bytes().map_err(error)?).map_err(error)?;
        let sto::CommandBody::Transaction { mutations, .. } = command.body else {
            return Err(api::Error::invalid("nontransaction intent"));
        };
        let mut physical = Vec::new();
        let mut logical = Vec::new();
        for m in mutations {
            let table = *self
                .tables
                .get(&m.table)
                .ok_or_else(|| api::Error::invalid("unbound prepared table"))?;
            let row = api::RedoRow {
                table,
                key: m.key.clone(),
                value: m.value.clone(),
                commit_time,
            };
            row.validate()
                .map_err(|e| api::Error::invalid(e.to_string()))?;
            logical.push(row);
            physical.push(sto::distributed::Row {
                table: m.table,
                key: m.key,
                value: m.value,
                commit_time,
            });
        }
        Ok((physical, logical))
    }
    fn apply(&mut self, op: Op, shared: &Shared) -> api::Result<Response> {
        match op {
            Op::ExportReadView => {
                if !self.read_view_captured {
                    return Err(api::Error::invalid("read view was not captured"));
                }
                Ok(Response::OwnedReadView(
                    self.active()?.export_read_view().map_err(error)?,
                ))
            }
            Op::CaptureReadView => {
                self.active()?.read_view_facts().map_err(error)?;
                self.read_view_captured = true;
                Ok(Response::Unit)
            }
            Op::CheckReadView => {
                if !self.read_view_captured {
                    return Err(api::Error::invalid("read view was not captured"));
                }
                let facts = self.active()?.read_view_facts().map_err(error)?;
                Ok(Response::ReadView(api::ReadViewCheck {
                    captured_generation: facts.captured_generation,
                    current_generation: facts.current_generation,
                    captured_epoch: facts.captured_epoch,
                    current_epoch: facts.current_epoch,
                    writers: facts.writers,
                }))
            }
            Op::SealReadView => {
                if !self.read_view_captured {
                    return Err(api::Error::invalid("read view was not captured"));
                }
                match &self.phase {
                    Phase::ReadView(Some(tx)) => tx.check_read_view_lifetime().map_err(error)?,
                    Phase::Active(tx) => tx.check_read_view_lifetime().map_err(error)?,
                    _ => return Err(api::Error::invalid("read view cannot be sealed")),
                }
                if matches!(self.phase, Phase::Active(_)) {
                    let Phase::Active(tx) = std::mem::replace(&mut self.phase, Phase::Failed)
                    else {
                        unreachable!()
                    };
                    self.phase = Phase::ReadView(Some(tx));
                }
                Ok(Response::Unit)
            }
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
                let tx = self.active()?;
                let rows = if reverse {
                    tx.reverse_scan(table, &lower, upper.as_deref(), limit)
                } else {
                    tx.scan(table, &lower, upper.as_deref(), limit)
                }
                .map_err(error)?;
                let dependency = tx
                    .distributed_range_dependency(table, &lower, upper.as_deref())
                    .map_err(error)?;
                let mut result = Vec::new();
                for (key, value) in rows {
                    let commit_time = tx.distributed_time(table, &key).map_err(error)?;
                    result.push(api::VersionedRow {
                        key,
                        value,
                        commit_time,
                    });
                }
                self.dependency = self.dependency.max(dependency);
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
                    let result = match &mut self.phase {
                        Phase::Prepared(prepared) => prepared.certify(),
                        Phase::ReadView(Some(tx)) => tx.check_read_view_lifetime(),
                        _ => unreachable!(),
                    };
                    if let Err(e) = result {
                        self.phase = Phase::Failed;
                        return Err(error(e));
                    }
                    self.validated = true;
                }
                Ok(Response::Unit)
            }
            Op::Rows(time) => Ok(Response::Rows(self.rows(time)?.1)),
            Op::Install(timestamp) => {
                let commit_time = CommitTime::new(
                    timestamp,
                    sto_core::clock::distributed::DistributedTerm::new(self.term)
                        .map_err(|e| api::Error::invalid(e.to_string()))?,
                );
                let (physical, _) = self.rows(commit_time)?;
                match &mut self.phase {
                    Phase::ReadView(tx) => {
                        tx.take()
                            .ok_or_else(|| api::Error::invalid("read view already released"))?
                            .release_read_view()
                            .map_err(error)?;
                    }
                    Phase::Prepared(prepared) if prepared.is_read_only() => {
                        prepared.complete_read_only().map_err(error)?;
                    }
                    Phase::Prepared(prepared) => {
                        // Production log application has already done this batch.
                        // Equal logical rows are a no-op; MemoryLog applies here.
                        shared
                            .db
                            .apply_distributed(None, &physical, &Vec::new())
                            .map_err(error)?;
                        prepared.complete_distributed(commit_time).map_err(error)?;
                    }
                    _ => unreachable!(),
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
