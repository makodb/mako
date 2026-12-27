use super::*;
use mako_kv::{staged::PageLimits, ReadView};

pub(super) struct ModelView {
    pub model: Model,
    pub rows: Rows,
    pub successor_version: Mutex<Option<u64>>,
    pub completed: Mutex<Result<Outcome>>,
}
impl ReadView for ModelView {
    fn begin_successor(&self) -> Result<Box<dyn Session>> {
        self.check()?;
        let version = self
            .successor_version
            .lock()
            .unwrap()
            .expect("known source outcome");
        if self.model.0.lock().unwrap().version != version {
            return Err(Error::new(ErrorKind::Busy, "model successor is stale"));
        }
        let mut candidate = self.model.begin()?;
        let id = candidate.id();
        let result = candidate.capture_read_view().and_then(|()| {
            if candidate.admit_write()? && self.model.0.lock().unwrap().version == version {
                Ok(())
            } else {
                Err(Error::new(
                    ErrorKind::Busy,
                    "model successor changed during capture",
                ))
            }
        });
        if let Err(error) = result {
            return Err(candidate
                .rollback()
                .err()
                .unwrap_or(error)
                .with_transaction(id));
        }
        Ok(candidate)
    }
    fn begin_successor_catalogs(&self, modes: SqlWriteModes) -> Result<Box<dyn Session>> {
        let mut candidate = self.begin_successor()?;
        let id = candidate.id();
        let admission = candidate.admit_catalog_writes(modes);
        let failure = match admission {
            Ok(WriteAdmission::Admitted) => return Ok(candidate),
            Ok(WriteAdmission::SnapshotChanged) => Error::new(ErrorKind::Busy, "stale successor"),
            Ok(_) => Error::new(ErrorKind::TryAgain, "successor writer refused"),
            Err(error) => error,
        };
        Err(candidate.rollback().err().unwrap_or(failure).with_transaction(id))
    }
    fn check(&self) -> Result<()> {
        if self.model.0.lock().unwrap().fail_reads {
            return Err(Error::new(ErrorKind::TryAgain, "reader lost authority"));
        }
        self.completed.lock().unwrap().clone().map(|_| ())
    }
    fn outcome(&self) -> Result<Outcome> {
        self.check()?;
        self.completed.lock().unwrap().clone()
    }
    fn get(&self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let (gate, panic_read) = {
            let mut state = self.model.0.lock().unwrap();
            state.reads += 1;
            (state.read_gate.take(), state.panic_read)
        };
        if let Some(gate) = gate {
            gate.wait();
        }
        assert!(!panic_read, "injected retained reader panic");
        self.check()?;
        Ok(self.rows.get(&(table, key.to_vec())).cloned())
    }
    fn scan(
        &self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        self.get(table, b"")?;
        let mut rows = self
            .rows
            .iter()
            .filter(|((t, key), _)| {
                *t == table
                    && match &lower {
                        Bound::Unbounded => true,
                        Bound::Included(v) => key >= v,
                        Bound::Excluded(v) => key > v,
                    }
                    && match &upper {
                        Bound::Unbounded => true,
                        Bound::Included(v) => key <= v,
                        Bound::Excluded(v) => key < v,
                    }
            })
            .map(|((_, key), value)| Row {
                key: key.clone(),
                value: value.clone(),
                commit_time: sto_core::clock::distributed::CommitTime::new(
                    sto_core::clock::MakoTimestamp::new(1 << 48, 123, 1).unwrap(),
                    sto_core::clock::distributed::DistributedTerm::new(7).unwrap(),
                ),
            })
            .collect::<Vec<_>>();
        if reverse {
            rows.reverse();
        }
        rows.truncate(limit);
        Ok(rows)
    }
}
impl Drop for ModelView {
    fn drop(&mut self) {
        self.model.0.lock().unwrap().dropped_views += 1;
    }
}

#[test]
fn successor_owns_fresh_effects_and_does_not_copy_the_committed_overlay() {
    for commit in [false, true] {
        let model = Model::default();
        model.seed(1, b"a", b"old");
        let mut source = model.session();
        source.put(1, b"a", b"own").unwrap();
        let completion = if commit {
            source.commit_retaining()
        } else {
            source.rollback_retaining()
        };
        completion.result.unwrap();
        let mut reader = completion.reader.unwrap();
        let mut next = reader.begin_successor().unwrap();
        assert_ne!(next.id(), reader.id());
        assert_eq!(next.get(1, b"a").unwrap(), reader.get(1, b"a").unwrap());
        let staged = model.0.lock().unwrap().staged;
        let completion = next.commit_retaining();
        completion.result.unwrap();
        assert_eq!(
            model.0.lock().unwrap().staged,
            staged,
            "old effects were staged again"
        );
        let mut next_reader = completion.reader.unwrap();
        let mut third = next_reader.begin_successor().unwrap();
        third.put(1, b"a", b"next").unwrap();
        third.commit().unwrap();
        assert_eq!(
            reader.get(1, b"a").unwrap().unwrap(),
            if commit { b"own" } else { b"old" }
        );
        assert_eq!(
            reader.begin_successor().err().unwrap().kind(),
            ErrorKind::Busy
        );
        assert_eq!(
            next_reader.begin_successor().err().unwrap().kind(),
            ErrorKind::Busy
        );
    }
}

#[test]
fn successor_capture_cleanup_error_keeps_the_new_identity_and_old_reader() {
    let model = Model::default();
    model.seed(1, b"a", b"old");
    let completed = model.session().commit_retaining();
    completed.result.unwrap();
    let mut reader = completed.reader.unwrap();
    {
        let mut state = model.0.lock().unwrap();
        state.capture_failure = Some(Error::new(ErrorKind::IOError, "capture lost"));
        state.lose_abort = true;
    }
    let error = reader.begin_successor().err().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    let candidate = error.transaction_id().unwrap();
    assert_ne!(candidate, reader.id());
    assert_eq!(model.resolve(candidate).unwrap(), Outcome::Abort);
    assert_eq!(reader.get(1, b"a").unwrap().unwrap(), b"old");
}

#[test]
fn commit_keeps_own_effects_and_cursor_position_while_excluding_later_writers() {
    let model = Model::default();
    model.seed(1, b"a", b"old-a");
    model.seed(1, b"b", b"old-b");
    model.seed(2, b"x", b"old-x");
    let mut tx = model.session();
    tx.put(1, b"a", b"own-a").unwrap();
    tx.delete(1, b"b").unwrap();
    tx.put(1, b"c", b"own-c").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put(2, b"x", b"discard").unwrap();
    tx.rollback_to(mark).unwrap();
    let mut cursor = tx
        .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
        .unwrap();
    let first = tx
        .page(
            &mut cursor,
            PageLimits {
                rows: 1,
                bytes: 1024,
            },
        )
        .unwrap();
    assert_eq!(first.rows[0].key, b"a");
    assert!(!first.done);
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    assert_eq!(completion.outcome, Some(Outcome::Commit));
    let mut reader = completion.reader.unwrap();
    model.seed(1, b"a", b"other-a");
    model.seed(1, b"d", b"other-d");
    model.seed(2, b"x", b"other-x");
    assert_eq!(reader.get(1, b"a").unwrap().unwrap(), b"own-a");
    assert_eq!(reader.get(2, b"x").unwrap().unwrap(), b"old-x");
    let next = reader.page(&mut cursor, PageLimits::default()).unwrap();
    assert!(next.done);
    assert_eq!(next.rows.len(), 1);
    assert_eq!(next.rows[0].key, b"c");
    let rows = reader
        .scan(1, Bound::Unbounded, Bound::Unbounded, true, 9)
        .unwrap();
    assert_eq!(
        rows.into_iter().map(|r| r.key).collect::<Vec<_>>(),
        [b"c", b"a"]
    );
    drop(reader);
    let state = model.0.lock().unwrap();
    assert_eq!(
        (
            state.exports,
            state.commits,
            state.aborts,
            state.dropped_views
        ),
        (1, 1, 0, 1)
    );
}

#[test]
fn known_abort_discards_private_effects_and_invalidates_affected_cursors() {
    for failure in 0..3 {
        let model = Model::default();
        model.seed(1, b"a", b"old");
        let mut tx = model.session();
        tx.put(1, b"a", b"discard").unwrap();
        tx.put(2, b"b", b"discard").unwrap();
        let mut cursor = tx
            .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
            .unwrap();
        if failure == 1 {
            model.seed(2, b"other", b"outside");
        }
        if failure == 2 {
            model.0.lock().unwrap().fail_stage = Some(2);
        }
        let completion = if failure == 0 {
            tx.rollback_retaining()
        } else {
            tx.commit_retaining()
        };
        if failure == 0 {
            completion.result.unwrap();
        } else {
            assert_eq!(
                completion.result.unwrap_err().kind(),
                if failure == 1 {
                    ErrorKind::Busy
                } else {
                    ErrorKind::IOError
                }
            );
        }
        assert_eq!(completion.outcome, Some(Outcome::Abort));
        let mut reader = completion.reader.unwrap();
        assert_eq!(reader.get(1, b"a").unwrap().unwrap(), b"old");
        assert_eq!(reader.get(2, b"b").unwrap(), None);
        assert_eq!(reader.get(2, b"other").unwrap(), None);
        assert_eq!(
            reader
                .page(&mut cursor, PageLimits::default())
                .err()
                .unwrap()
                .kind(),
            ErrorKind::InvalidArgument
        );
    }
}

#[test]
fn unknown_completion_never_returns_a_reader_or_replays_effects() {
    for commit in [true, false] {
        let model = Model::default();
        let mut tx = model.session();
        tx.put(1, b"a", b"effect").unwrap();
        let id = tx.id();
        model.0.lock().unwrap().lose_commit = commit;
        model.0.lock().unwrap().lose_abort = !commit;
        let completion = if commit {
            tx.commit_retaining()
        } else {
            tx.rollback_retaining()
        };
        let error = completion.result.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnknownCommit);
        assert_eq!(error.transaction_id(), Some(id));
        assert_eq!(completion.outcome, None);
        assert!(completion.reader.is_none());
        assert_eq!(
            model.resolve(id).unwrap(),
            if commit {
                Outcome::Commit
            } else {
                Outcome::Abort
            }
        );
        assert_eq!(model.0.lock().unwrap().dropped_views, 1);
    }
}

#[test]
fn known_outcome_survives_reader_loss_and_private_values_cannot_bypass_lost_authority() {
    for commit in [true, false] {
        let model = Model::default();
        let mut tx = model.session();
        tx.put(1, b"a", b"effect").unwrap();
        model.0.lock().unwrap().lose_reader = true;
        let completion = if commit {
            tx.commit_retaining()
        } else {
            tx.rollback_retaining()
        };
        assert_eq!(
            completion.outcome,
            Some(if commit {
                Outcome::Commit
            } else {
                Outcome::Abort
            })
        );
        assert!(completion.reader.is_none());
        assert_eq!(
            completion.result.unwrap_err().kind(),
            if commit {
                ErrorKind::CommittedFailure
            } else {
                ErrorKind::IOError
            }
        );
        assert_eq!(model.rows().contains_key(&(1, b"a".to_vec())), commit);
    }
    let model = Model::default();
    let mut tx = model.session();
    tx.put(1, b"own", b"committed").unwrap();
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    let mut reader = completion.reader.unwrap();
    model.0.lock().unwrap().fail_reads = true;
    assert!(reader.get(1, b"own").is_err());
    model.0.lock().unwrap().fail_reads = false;
    assert!(reader.get(1, b"own").is_err());
}

#[test]
fn export_refusal_runs_original_cleanup_before_any_native_mutation() {
    for lose_abort in [true, false] {
        let model = Model::default();
        let mut tx = model.session();
        let id = tx.id();
        tx.put(1, b"a", b"never flushed").unwrap();
        model.0.lock().unwrap().fail_export = true;
        model.0.lock().unwrap().lose_abort = lose_abort;
        let completion = tx.commit_retaining();
        let error = completion.result.unwrap_err();
        assert_eq!(error.transaction_id(), Some(id));
        assert_eq!(
            error.kind(),
            if lose_abort {
                ErrorKind::UnknownCommit
            } else {
                ErrorKind::NotSupported
            }
        );
        assert!(completion.reader.is_none());
        assert_eq!(
            completion.outcome,
            if lose_abort {
                None
            } else {
                Some(Outcome::Abort)
            }
        );
        let state = model.0.lock().unwrap();
        assert_eq!((state.staged, state.commits, state.aborts), (0, 0, 1));
    }
}
