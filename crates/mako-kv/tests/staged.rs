use mako_kv::{
    staged::{Limits, StagedSession},
    Backend, Bound, Error, ErrorKind, Outcome, ReaderExclusion, Result, Row, Session, SqlScope,
    SqlScopes, SqlWriteModes, TransactionId, WriteAdmission, WriteMode,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[path = "support/queued.rs"]
mod queued;
#[path = "support/retained.rs"]
mod retained;
#[path = "support/scoped_staging.rs"]
mod scoped_staging;
#[path = "support/multi_scope_staging.rs"]
mod multi_scope_staging;
#[path = "support/catalog_modes.rs"]
mod catalog_modes;
#[path = "support/catalog_extension_model.rs"]
mod catalog_extension_model;

type Rows = BTreeMap<(u64, Vec<u8>), Vec<u8>>;

#[test]
fn explicit_write_admission_has_no_effects_and_can_finish_as_an_old_reader() {
    let model = Model::default();
    model.seed(1, b"row", b"old");
    let mut tx = model.session();
    let generation = tx.generation();
    tx.admit_write().unwrap();
    assert_eq!(tx.generation(), generation);
    assert_eq!(model.0.lock().unwrap().staged, 0);
    model.seed(1, b"row", b"new");
    tx.admit_write().unwrap();
    assert_eq!(tx.get(1, b"row").unwrap().unwrap(), b"old");
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    assert_eq!(
        completion.reader.unwrap().get(1, b"row").unwrap().unwrap(),
        b"old"
    );
    assert_eq!(model.rows()[&(1, b"row".to_vec())], b"new");
}

#[test]
fn stale_explicit_write_begin_keeps_the_original_reader_and_savepoint() {
    let model = Model::default();
    model.seed(1, b"row", b"old");
    let mut tx = model.session();
    let mark = tx.savepoint().unwrap();
    model.seed(1, b"row", b"new");
    assert_eq!(tx.admit_write().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(tx.get(1, b"row").unwrap().unwrap(), b"old");
    tx.rollback_to(mark).unwrap();
    tx.release(mark).unwrap();
    tx.commit().unwrap();
    assert_eq!(model.0.lock().unwrap().staged, 0);
}

#[derive(Default)]
struct State {
    rows: Rows,
    version: u64,
    sequence: u64,
    decisions: BTreeMap<TransactionId, Outcome>,
    staged: usize,
    aborts: usize,
    commits: usize,
    fail_stage: Option<usize>,
    lose_commit: bool,
    lose_abort: bool,
    fail_reads: bool,
    reads: usize,
    scans: usize,
    captures: usize,
    read_gate: Option<queued::Gate>,
    capture_gate: Option<queued::Gate>,
    capture_failure: Option<Error>,
    panic_read: bool,
    fail_export: bool,
    lose_reader: bool,
    exports: usize,
    dropped_views: usize,
    export_gate: Option<queued::Gate>,
    sql_scope: Option<SqlScope>,
    requested_scopes: Vec<SqlScope>,
    scope_set: Option<SqlScopes>,
    scope_set_after_capture: Option<SqlScopes>,
    requested_scope_sets: Vec<SqlScopes>,
    admissions: std::collections::VecDeque<WriteAdmission>,
    admitted_modes: Vec<WriteMode>,
    catalog_requests: Vec<SqlWriteModes>,
    catalog_exclusions: Vec<(SqlScope, bool)>,
    extensions: Vec<SqlScopes>,
    extension_results: std::collections::VecDeque<Result<mako_kv::CatalogAdmission>>,
    extension_override: Option<SqlScopes>,
    exclusions: std::collections::VecDeque<Result<ReaderExclusion>>,
    exclusion_calls: usize,
}
#[derive(Clone, Default)]
struct Model(Arc<Mutex<State>>);
impl Model {
    fn session(&self) -> StagedSession {
        StagedSession::begin(self, Limits::default()).unwrap()
    }
    fn seed(&self, table: u64, key: &[u8], value: &[u8]) {
        let mut state = self.0.lock().unwrap();
        state.rows.insert((table, key.to_vec()), value.to_vec());
        state.version += 1;
    }
    fn rows(&self) -> Rows {
        self.0.lock().unwrap().rows.clone()
    }
}
impl Backend for Model {
    fn begin(&self) -> Result<Box<dyn Session>> {
        let mut state = self.0.lock().unwrap();
        state.sequence += 1;
        Ok(Box::new(Attempt {
            model: self.clone(),
            rows: state.rows.clone(),
            version: state.version,
            id: TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: 1,
                attempt: state.sequence,
            },
            writes: false,
            captured: false,
            exported: None,
            scope: state.sql_scope.clone(),
            scopes: state
                .scope_set
                .clone()
                .or_else(|| state.sql_scope.clone().map(SqlScopes::from)),
        }))
    }
    fn begin_sql_scoped(&self, scope: SqlScope) -> Result<Box<dyn Session>> {
        self.0.lock().unwrap().requested_scopes.push(scope);
        self.begin()
    }
    fn begin_sql_scopes(&self, scopes: SqlScopes) -> Result<Box<dyn Session>> {
        if let [scope] = scopes.as_slice() {
            return self.begin_sql_scoped(scope.clone());
        }
        self.0.lock().unwrap().requested_scope_sets.push(scopes);
        self.begin()
    }
    fn resolve(&self, id: TransactionId) -> Result<Outcome> {
        self.0
            .lock()
            .unwrap()
            .decisions
            .get(&id)
            .copied()
            .ok_or_else(|| Error::new(ErrorKind::UnknownCommit, "undecided").with_transaction(id))
    }
}
struct Attempt {
    model: Model,
    rows: Rows,
    version: u64,
    id: TransactionId,
    writes: bool,
    captured: bool,
    exported: Option<Arc<retained::ModelView>>,
    scope: Option<SqlScope>,
    scopes: Option<SqlScopes>,
}
impl Attempt {
    fn complete_view(&self, outcome: Outcome, unknown: bool, lost: bool) {
        if let Some(view) = &self.exported {
            // This sequential model increments once per atomic write commit.
            // Native histories separately qualify per-row publication counts.
            *view.successor_version.lock().unwrap() =
                Some(self.version + u64::from(outcome == Outcome::Commit && self.writes));
            *view.completed.lock().unwrap() = if unknown {
                Err(Error::new(
                    ErrorKind::UnknownCommit,
                    "completion reply lost",
                ))
            } else if lost {
                Err(Error::new(ErrorKind::IOError, "reader lease lost"))
            } else {
                Ok(outcome)
            };
        }
    }
    fn stage(&mut self) -> Result<()> {
        let mut state = self.model.0.lock().unwrap();
        state.staged += 1;
        if state.fail_stage == Some(state.staged) {
            return Err(Error::new(ErrorKind::IOError, "injected stage failure"));
        }
        self.writes = true;
        Ok(())
    }
}
impl Session for Attempt {
    fn sql_scope(&self) -> Option<SqlScope> {
        self.scope.clone()
    }
    fn sql_scopes(&self) -> Option<SqlScopes> {
        self.scopes.clone()
    }
    fn extend_catalog_scopes(&mut self, desired: SqlScopes) -> Result<mako_kv::CatalogAdmission> {
        let mut state = self.model.0.lock().unwrap();
        state.extensions.push(desired.clone());
        let admission = state.extension_results.pop_front().unwrap_or(Ok(mako_kv::CatalogAdmission::Admitted))?;
        if admission == mako_kv::CatalogAdmission::Admitted { self.scopes = Some(desired); }
        if let Some(scopes) = &state.extension_override { self.scopes = Some(scopes.clone()); }
        Ok(admission)
    }
    fn admit_write_mode(&mut self, mode: WriteMode) -> Result<WriteAdmission> {
        let mut state = self.model.0.lock().unwrap();
        state.admitted_modes.push(mode);
        if let Some(admission) = state.admissions.pop_front() {
            return Ok(admission);
        }
        Ok(if state.version == self.version {
            WriteAdmission::Admitted
        } else {
            WriteAdmission::SnapshotChanged
        })
    }
    fn admit_catalog_writes(&mut self, modes: SqlWriteModes) -> Result<WriteAdmission> {
        self.model.0.lock().unwrap().catalog_requests.push(modes.clone());
        if let [(scope, mode)] = modes.as_slice() {
            if self.scopes.as_ref().is_some_and(|scopes| scopes.as_slice() == [scope.clone()]) {
                return self.admit_write_mode(*mode);
            }
        }
        let mut state = self.model.0.lock().unwrap();
        Ok(state.admissions.pop_front().unwrap_or_else(|| {
            if state.version == self.version { WriteAdmission::Admitted }
            else { WriteAdmission::SnapshotChanged }
        }))
    }
    fn exclude_catalog_readers(&mut self, scope: SqlScope) -> Result<ReaderExclusion> {
        self.model.0.lock().unwrap().catalog_exclusions.push((scope, false));
        self.exclude_readers()
    }
    fn exclude_catalog_connections(&mut self, scope: SqlScope) -> Result<ReaderExclusion> {
        self.model.0.lock().unwrap().catalog_exclusions.push((scope, true));
        self.exclude_readers()
    }
    fn exclude_readers(&mut self) -> Result<ReaderExclusion> {
        let mut state = self.model.0.lock().unwrap();
        state.exclusion_calls += 1;
        state
            .exclusions
            .pop_front()
            .unwrap_or(Ok(ReaderExclusion::Granted))
    }
    fn export_read_view(&mut self) -> Result<Arc<dyn mako_kv::ReadView>> {
        assert!(
            self.captured && !self.writes,
            "export precedes every native write"
        );
        if let Some(view) = &self.exported {
            return Ok(view.clone());
        }
        let gate = {
            let mut state = self.model.0.lock().unwrap();
            state.exports += 1;
            if state.fail_export {
                return Err(Error::unsupported("model export refused"));
            }
            state.export_gate.take()
        };
        if let Some(gate) = gate {
            gate.wait();
        }
        let view = Arc::new(retained::ModelView {
            model: self.model.clone(),
            rows: self.rows.clone(),
            successor_version: Mutex::new(None),
            completed: Mutex::new(Err(Error::new(ErrorKind::Busy, "pending"))),
        });
        self.exported = Some(view.clone());
        Ok(view)
    }
    fn id(&self) -> TransactionId {
        self.id
    }
    fn capture_read_view(&mut self) -> Result<()> {
        let gate = {
            let mut state = self.model.0.lock().unwrap();
            state.captures += 1;
            state.capture_gate.take()
        };
        if let Some(gate) = gate {
            gate.wait();
        }
        if let Some(error) = self.model.0.lock().unwrap().capture_failure.clone() {
            return Err(error);
        }
        if let Some(scopes) = self.model.0.lock().unwrap().scope_set_after_capture.clone() {
            self.scopes = Some(scopes);
        }
        self.captured = true;
        Ok(())
    }
    fn read_view_is_current(&mut self) -> Result<bool> {
        assert!(self.captured);
        Ok(self.model.0.lock().unwrap().version == self.version)
    }
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        assert!(self.captured);
        let (gate, panic_read) = {
            let mut state = self.model.0.lock().unwrap();
            state.reads += 1;
            (state.read_gate.take(), state.panic_read)
        };
        if let Some(gate) = gate {
            gate.wait();
        }
        assert!(!panic_read, "injected queued worker panic");
        if self.model.0.lock().unwrap().fail_reads {
            return Err(Error::new(ErrorKind::TryAgain, "lost participant"));
        }
        Ok(self.rows.get(&(table, key.to_vec())).cloned())
    }
    fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.stage()?;
        self.rows.insert((table, key.to_vec()), value.to_vec());
        Ok(())
    }
    fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.stage()?;
        self.rows.remove(&(table, key.to_vec()));
        Ok(())
    }
    fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.model.0.lock().unwrap().scans += 1;
        self.get(table, b"")?;
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|((t, k), _)| {
                *t == table
                    && match &lower {
                        Bound::Unbounded => true,
                        Bound::Included(v) => k >= v,
                        Bound::Excluded(v) => k > v,
                    }
                    && match &upper {
                        Bound::Unbounded => true,
                        Bound::Included(v) => k <= v,
                        Bound::Excluded(v) => k < v,
                    }
            })
            .map(|((_, k), v)| Row {
                key: k.clone(),
                value: v.clone(),
                commit_time: sto_core::clock::distributed::CommitTime::new(
                    sto_core::clock::MakoTimestamp::new(1 << 48, 123, 1).unwrap(),
                    sto_core::clock::distributed::DistributedTerm::new(7).unwrap(),
                ),
            })
            .collect();
        if reverse {
            rows.reverse();
        }
        rows.truncate(limit);
        Ok(rows)
    }
    fn scan_captured_page(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        // Deliberately short pages exercise continuation independently of EOF.
        self.scan(table, lower, upper, reverse, 7)
    }
    fn commit(self: Box<Self>) -> Result<()> {
        let mut state = self.model.0.lock().unwrap();
        state.commits += 1;
        if self.writes && state.version != self.version {
            state.decisions.insert(self.id, Outcome::Abort);
            self.complete_view(Outcome::Abort, false, state.lose_reader);
            return Err(Error::new(ErrorKind::Busy, "write conflict"));
        }
        self.complete_view(Outcome::Commit, state.lose_commit, state.lose_reader);
        if self.writes {
            state.rows = self.rows;
            state.version += 1;
        }
        state.decisions.insert(self.id, Outcome::Commit);
        if state.lose_commit {
            return Err(Error::new(ErrorKind::UnknownCommit, "lost commit reply"));
        }
        Ok(())
    }
    fn rollback(self: Box<Self>) -> Result<()> {
        let mut state = self.model.0.lock().unwrap();
        state.aborts += 1;
        state.decisions.insert(self.id, Outcome::Abort);
        self.complete_view(Outcome::Abort, state.lose_abort, state.lose_reader);
        if state.lose_abort {
            return Err(Error::new(ErrorKind::UnknownCommit, "lost abort reply"));
        }
        Ok(())
    }
}
fn contents(session: &mut StagedSession, table: u64) -> Vec<(Vec<u8>, Vec<u8>)> {
    session
        .scan(table, Bound::Unbounded, Bound::Unbounded, false, 100)
        .unwrap()
        .into_iter()
        .map(|r| (r.key, r.value))
        .collect()
}

#[test]
fn nested_statement_rollback_preserves_earlier_effects_across_tables() {
    let model = Model::default();
    model.seed(1, b"a", b"initial");
    let mut session = model.session();
    session.put(1, b"a", b"earlier").unwrap();
    let outer = session.savepoint().unwrap();
    session.delete(1, b"a").unwrap();
    session.put(2, b"index", b"one").unwrap();
    let inner = session.savepoint().unwrap();
    session.put(1, b"a", b"later").unwrap();
    session.delete(2, b"index").unwrap();
    session.rollback_to(inner).unwrap();
    assert_eq!(session.get(1, b"a").unwrap(), None);
    assert_eq!(session.get(2, b"index").unwrap(), Some(b"one".to_vec()));
    session.put(2, b"index", b"two").unwrap();
    session.release(inner).unwrap();
    assert!(session.rollback_to(inner).is_err());
    session.rollback_to(outer).unwrap();
    assert_eq!(session.get(1, b"a").unwrap(), Some(b"earlier".to_vec()));
    assert_eq!(session.get(2, b"index").unwrap(), None);
    assert_eq!(model.0.lock().unwrap().staged, 0);
    session.put(1, b"b", b"after rollback").unwrap();
    session.release(outer).unwrap();
    session.commit().unwrap();
    assert_eq!(model.rows().len(), 2);
    assert_eq!(model.rows()[&(1, b"a".to_vec())], b"earlier");
}

#[test]
fn scans_merge_binary_keys_deletes_and_overwrites_in_both_directions() {
    let model = Model::default();
    for key in [b"".as_slice(), b"a", b"a\0", b"b", b"\xff"] {
        model.seed(1, key, b"base");
    }
    model.seed(2, b"other", b"unrelated");
    let mut session = model.session();
    session.delete(1, b"").unwrap();
    session.delete(1, b"a").unwrap();
    session.put(1, b"a\0", b"private").unwrap();
    session.put(1, b"a\0\0", b"insert").unwrap();
    session.put(1, b"c", b"insert").unwrap();
    let forward = contents(&mut session, 1);
    assert_eq!(
        forward.iter().map(|r| r.0.as_slice()).collect::<Vec<_>>(),
        [b"a\0".as_slice(), b"a\0\0", b"b", b"c", b"\xff"]
    );
    assert_eq!(forward[0].1, b"private");
    let reverse = session
        .scan(1, Bound::Unbounded, Bound::Unbounded, true, 100)
        .unwrap();
    assert_eq!(
        reverse
            .into_iter()
            .map(|r| (r.key, r.value))
            .collect::<Vec<_>>(),
        forward.into_iter().rev().collect::<Vec<_>>()
    );
    let bounded = session
        .scan(
            1,
            Bound::Excluded(b"a\0".to_vec()),
            Bound::Included(b"c".to_vec()),
            false,
            2,
        )
        .unwrap();
    assert_eq!(
        bounded.iter().map(|r| r.key.as_slice()).collect::<Vec<_>>(),
        [b"a\0\0".as_slice(), b"b"]
    );
    session.rollback().unwrap();
    assert_eq!(model.0.lock().unwrap().staged, 0);
}

#[test]
fn rollback_and_release_reclaim_budget_without_reusing_marks() {
    let model = Model::default();
    let limits = Limits {
        keys: 1,
        undo_entries: 1,
        savepoints: 2,
        bytes: 1024,
    };
    let mut session = StagedSession::begin(&model, limits).unwrap();
    session.put(1, b"a", b"one").unwrap();
    let first = session.savepoint().unwrap();
    session.put(1, b"a", b"two").unwrap();
    let generation = session.generation();
    assert!(session.put(1, b"a", b"three").is_err());
    assert!(session.generation() > generation);
    assert_eq!(session.get(1, b"a").unwrap(), Some(b"two".to_vec()));
    session.rollback_to(first).unwrap();
    session.put(1, b"a", b"four").unwrap();
    session.release(first).unwrap();
    let second = session.savepoint().unwrap();
    assert_ne!(first, second);
    assert!(session.rollback_to(first).is_err());
    assert!(session.put(1, b"b", b"overflow").is_err());
    session.put(1, b"a", b"five").unwrap();
    session.rollback_to(second).unwrap();
    assert_eq!(session.get(1, b"a").unwrap(), Some(b"four".to_vec()));
    session.commit().unwrap();
}

#[test]
fn equal_offsets_and_tombstones_restore_exact_live_and_undo_charges() {
    let model = Model::default();
    model.seed(1, b"k", b"base");
    let mut session = StagedSession::begin(
        &model,
        Limits { keys: 1, undo_entries: 2, savepoints: 3, bytes: 389 },
    )
    .unwrap();
    let outer = session.savepoint().unwrap();
    let peer = session.savepoint().unwrap();
    session.delete(1, b"k").unwrap(); // live tombstone 129, logged absence 129
    let inner = session.savepoint().unwrap();
    assert!(session.put(1, b"k", b"xxx").is_err()); // 132 + 129 + 129
    session.put(1, b"k", b"xx").unwrap(); // exact budget
    session.rollback_to(inner).unwrap();
    assert_eq!(session.get(1, b"k").unwrap(), None);
    session.release(inner).unwrap();
    session.put(1, b"k", b"yy").unwrap();
    session.rollback_to(peer).unwrap();
    assert_eq!(session.get(1, b"k").unwrap(), Some(b"base".to_vec()));
    session.release(peer).unwrap();
    session.put(1, b"k", &[42; 131]).unwrap(); // 260 + 129
    session.release(outer).unwrap();
    session.put(1, b"k", &[45; 260]).unwrap(); // all undo charges gone
    session.commit().unwrap();
    assert_eq!(model.rows()[&(1, b"k".to_vec())], vec![45; 260]);
}

#[test]
fn byte_budget_and_savepoint_depth_fail_before_any_effect() {
    let model = Model::default();
    let mut session = StagedSession::begin(
        &model,
        Limits {
            bytes: 260,
            savepoints: 1,
            ..Limits::default()
        },
    )
    .unwrap();
    session.put(1, b"a", b"v").unwrap(); // charge 130
    let mark = session.savepoint().unwrap();
    assert!(session.savepoint().is_err());
    assert!(session.put(1, b"a", b"vv").is_err()); // new 131 + undo 130
    assert_eq!(session.get(1, b"a").unwrap(), Some(b"v".to_vec()));
    session.put(1, b"a", b"w").unwrap();
    session.rollback_to(mark).unwrap();
    session.release(mark).unwrap();
    session.put(1, b"a", b"larger").unwrap();
    session.commit().unwrap();
}

#[test]
fn foreign_marks_fail_and_rolled_back_writes_finish_as_an_old_reader() {
    let model = Model::default();
    model.seed(1, b"a", b"old");
    let mut session = model.session();
    let mut other = model.session();
    let foreign = other.savepoint().unwrap();
    assert!(session.release(foreign).is_err());
    let mark = session.savepoint().unwrap();
    session.put(1, b"a", b"discard").unwrap();
    session.rollback_to(mark).unwrap();
    model.seed(1, b"a", b"new");
    assert_eq!(session.get(1, b"a").unwrap(), Some(b"old".to_vec()));
    session.commit().unwrap();
    assert_eq!(model.0.lock().unwrap().staged, 0);
    assert_eq!(model.rows()[&(1, b"a".to_vec())], b"new");
}

#[test]
fn stale_first_write_keeps_snapshot_and_savepoints_usable() {
    let model = Model::default();
    let mut session = model.session();
    let mark = session.savepoint().unwrap();
    model.seed(2, b"unread", b"new");
    assert_eq!(
        session.put(1, b"a", b"private").unwrap_err().kind(),
        ErrorKind::Busy
    );
    assert_eq!(session.get(2, b"unread").unwrap(), None);
    session.rollback_to(mark).unwrap();
    session.commit().unwrap();
    assert_eq!(model.0.lock().unwrap().staged, 0);
}

#[test]
fn failure_while_flushing_aborts_all_effects_and_keeps_uncertain_cleanup_identity() {
    for lose_abort in [false, true] {
        let model = Model::default();
        let mut session = model.session();
        let id = session.id();
        session.put(1, b"a", b"first").unwrap();
        session.put(2, b"b", b"second").unwrap();
        model.0.lock().unwrap().fail_stage = Some(2);
        model.0.lock().unwrap().lose_abort = lose_abort;
        let error = session.commit().unwrap_err();
        assert_eq!(
            error.kind(),
            if lose_abort {
                ErrorKind::UnknownCommit
            } else {
                ErrorKind::IOError
            }
        );
        assert_eq!(error.transaction_id(), Some(id));
        assert!(model.rows().is_empty());
        assert_eq!(model.0.lock().unwrap().aborts, 1);
        assert_eq!(model.0.lock().unwrap().commits, 0);
    }
}

#[test]
fn terminal_commit_conflict_is_returned_without_second_cleanup() {
    let model = Model::default();
    let mut session = model.session();
    let id = session.id();
    session.put(1, b"key", b"private").unwrap();
    model.seed(1, b"key", b"winner");
    let error = session.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(model.resolve(id).unwrap(), Outcome::Abort);
    assert_eq!(model.rows()[&(1, b"key".to_vec())], b"winner");
    let state = model.0.lock().unwrap();
    assert_eq!((state.staged, state.commits, state.aborts), (1, 1, 0));
}

#[test]
fn lost_commit_reply_retains_the_saved_identity_and_never_replays_or_aborts() {
    let model = Model::default();
    let mut session = model.session();
    session.put(1, b"a", b"committed").unwrap();
    let id = session.id();
    model.0.lock().unwrap().lose_commit = true;
    let error = session.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(model.resolve(id).unwrap(), Outcome::Commit);
    let state = model.0.lock().unwrap();
    assert_eq!((state.staged, state.commits, state.aborts), (1, 1, 0));
}

#[test]
fn poisoned_commit_rolls_back_once_and_cleanup_has_error_authority() {
    for lose_abort in [false, true] {
        let model = Model::default();
        let mut session = model.session();
        let id = session.id();
        session.put(1, b"private", b"never staged").unwrap();
        model.0.lock().unwrap().fail_reads = true;
        let prior = session.get(2, b"missing").unwrap_err();
        model.0.lock().unwrap().lose_abort = lose_abort;
        let error = session.commit().unwrap_err();
        if lose_abort {
            assert_eq!(error.kind(), ErrorKind::UnknownCommit);
            assert_eq!(model.resolve(id).unwrap(), Outcome::Abort);
        } else {
            assert_eq!(error, prior);
        }
        assert_eq!(error.transaction_id(), Some(id));
        let state = model.0.lock().unwrap();
        assert_eq!((state.staged, state.commits, state.aborts), (0, 0, 1));
    }
}

#[test]
fn explicit_rollback_bypasses_poison_and_tags_only_the_providers_reply() {
    for lose_abort in [false, true] {
        let model = Model::default();
        let mut session = model.session();
        let id = session.id();
        session.put(1, b"private", b"never staged").unwrap();
        model.0.lock().unwrap().fail_reads = true;
        session.get(2, b"missing").unwrap_err();
        model.0.lock().unwrap().lose_abort = lose_abort;
        let result = session.rollback();
        if lose_abort {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::UnknownCommit);
            assert_eq!(error.transaction_id(), Some(id));
        } else {
            result.unwrap();
        }
        let state = model.0.lock().unwrap();
        assert_eq!((state.staged, state.commits, state.aborts), (0, 0, 1));
    }
}

#[test]
fn failed_base_reads_poison_even_private_reads_and_drop_aborts_without_flush() {
    let model = Model::default();
    let mut session = model.session();
    session.put(1, b"private", b"value").unwrap();
    model.0.lock().unwrap().fail_reads = true;
    assert!(session.get(2, b"missing").is_err());
    assert!(session.get(1, b"private").is_err());
    assert!(session.savepoint().is_err());
    drop(session);
    let state = model.0.lock().unwrap();
    assert_eq!((state.staged, state.commits, state.aborts), (0, 0, 1));
}

#[test]
fn short_savepoint_histories_match_full_state_copies() {
    // The reference stores whole states at marks, independently of the undo
    // implementation. Exhaust all five-step schedules over seven operations.
    for mut schedule in 0..7usize.pow(5) {
        let model = Model::default();
        model.seed(1, b"a", b"base");
        let mut expected = BTreeMap::from([(b"a".to_vec(), b"base".to_vec())]);
        let mut marks = Vec::new();
        let mut session = model.session();
        for step in 0..5 {
            let op = schedule % 7;
            schedule /= 7;
            match op {
                0 | 1 => {
                    let key = if op == 0 { b"a" } else { b"b" };
                    session.put(1, key, &[step]).unwrap();
                    expected.insert(key.to_vec(), vec![step]);
                }
                2 => {
                    session.delete(1, b"a").unwrap();
                    expected.remove(b"a".as_slice());
                }
                3 => marks.push((session.savepoint().unwrap(), expected.clone())),
                4 if !marks.is_empty() => {
                    let (token, rows) = marks.last().unwrap();
                    session.rollback_to(*token).unwrap();
                    expected = rows.clone();
                }
                5 if !marks.is_empty() => {
                    session.rollback_to(marks[0].0).unwrap();
                    expected = marks[0].1.clone();
                    marks.truncate(1);
                }
                6 if !marks.is_empty() => {
                    session.release(marks[0].0).unwrap();
                    marks.clear();
                }
                _ => (),
            }
            assert_eq!(
                contents(&mut session, 1),
                expected.clone().into_iter().collect::<Vec<_>>()
            );
        }
        session.commit().unwrap();
        assert_eq!(
            model.rows(),
            expected.into_iter().map(|(k, v)| ((1, k), v)).collect()
        );
    }
}

#[test]
fn cursor_pages_continue_across_tombstones_and_exact_binary_prefixes() {
    use mako_kv::staged::PageLimits;
    let model = Model::default();
    for key in [b"".as_slice(), b"a", b"a\0", b"a\0\0", b"b", b"z"] {
        model.seed(1, key, b"base");
    }
    let mut session = model.session();
    session.delete(1, b"a").unwrap();
    session.delete(1, b"a\0").unwrap();
    session.put(1, b"c", b"private").unwrap();
    for reverse in [false, true] {
        let mut expected = vec![
            b"".to_vec(),
            b"a\0\0".to_vec(),
            b"b".to_vec(),
            b"c".to_vec(),
            b"z".to_vec(),
        ];
        if reverse {
            expected.reverse();
        }
        let mut cursor = session
            .cursor(1, Bound::Unbounded, Bound::Unbounded, reverse)
            .unwrap();
        let mut got = Vec::new();
        for page_number in 0..3 {
            let page = session
                .page(
                    &mut cursor,
                    PageLimits {
                        rows: 2,
                        bytes: 100,
                    },
                )
                .unwrap();
            assert_eq!(page.done, page_number == 2);
            got.extend(page.rows.into_iter().map(|row| row.key));
        }
        assert_eq!(got, expected);
        let ended = session.page(&mut cursor, PageLimits::default()).unwrap();
        assert!(ended.done && ended.rows.is_empty());
    }
}

#[test]
fn cursor_budget_refusal_keeps_position_and_exact_full_page_reports_eof() {
    use mako_kv::staged::PageLimits;
    let model = Model::default();
    model.seed(1, b"a", b"1234");
    model.seed(1, b"b", b"12345678");
    let mut session = model.session();
    let mut cursor = session
        .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
        .unwrap();
    assert!(session
        .page(&mut cursor, PageLimits { rows: 0, bytes: 10 })
        .is_err());
    assert_eq!(
        session
            .page(&mut cursor, PageLimits { rows: 1, bytes: 4 })
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Incomplete
    );
    let first = session
        .page(&mut cursor, PageLimits { rows: 10, bytes: 8 })
        .unwrap();
    assert!(!first.done);
    assert_eq!(first.rows[0].key, b"a");
    assert_eq!(
        session
            .page(&mut cursor, PageLimits { rows: 1, bytes: 8 })
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Incomplete
    );
    let last = session
        .page(&mut cursor, PageLimits { rows: 1, bytes: 9 })
        .unwrap();
    assert!(last.done);
    assert_eq!(last.rows[0].key, b"b");
}

#[test]
fn cursor_identity_and_generation_refuse_reuse_after_writes_and_rollback() {
    let model = Model::default();
    let mut session = model.session();
    let mut other = model.session();
    let mut cursor = session
        .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
        .unwrap();
    assert!(other.page(&mut cursor, Default::default()).is_err());
    let mark = session.savepoint().unwrap();
    session.put(1, b"a", b"private").unwrap();
    assert!(session.page(&mut cursor, Default::default()).is_err());
    let mut changed = session
        .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
        .unwrap();
    session.rollback_to(mark).unwrap();
    assert!(session.page(&mut changed, Default::default()).is_err());
    assert!(session.page(&mut cursor, Default::default()).is_err());
    let mut fresh = session
        .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
        .unwrap();
    let page = session.page(&mut fresh, Default::default()).unwrap();
    assert!(page.done && page.rows.is_empty());
}

#[test]
fn staged_scans_consume_short_base_pages_and_merge_private_rows() {
    let model = Model::default();
    for key in 0..100u8 {
        model.seed(1, &[key], &[key]);
    }
    let mut tx = model.session();
    for key in (0..100u8).step_by(3) {
        tx.delete(1, &[key]).unwrap();
    }
    tx.put(1, &[20], b"new").unwrap();
    tx.put(1, &[20, 0], b"between").unwrap();
    tx.put(2, &[21], b"other table").unwrap();
    let expected: Vec<_> = (10..=90u8)
        .filter(|key| key % 3 != 0)
        .flat_map(|key| {
            let mut rows = vec![(
                vec![key],
                if key == 20 {
                    b"new".to_vec()
                } else {
                    vec![key]
                },
            )];
            if key == 20 {
                rows.push((vec![20, 0], b"between".to_vec()));
            }
            rows
        })
        .collect();
    for reverse in [false, true] {
        model.0.lock().unwrap().scans = 0;
        let rows = tx
            .scan(
                1,
                Bound::Included(vec![10]),
                Bound::Included(vec![90]),
                reverse,
                100,
            )
            .unwrap();
        let mut want = expected.clone();
        if reverse {
            want.reverse();
        }
        assert_eq!(
            rows.into_iter()
                .map(|r| (r.key, r.value))
                .collect::<Vec<_>>(),
            want
        );
        let scans = model.0.lock().unwrap().scans;
        assert_eq!(scans, 13, "twelve short pages and EOF");
    }
    // Buffered base rows live only inside the call. New private changes must
    // appear immediately, including after rollback and in the opposite order.
    let mark = tx.savepoint().unwrap();
    tx.put(1, &[20], b"changed").unwrap();
    assert_eq!(
        tx.scan(1, Bound::Included(vec![20]), Bound::Unbounded, false, 1)
            .unwrap()[0]
            .value,
        b"changed"
    );
    tx.rollback_to(mark).unwrap();
    assert_eq!(
        tx.scan(1, Bound::Unbounded, Bound::Included(vec![20]), true, 1)
            .unwrap()[0]
            .value,
        b"new"
    );
}
