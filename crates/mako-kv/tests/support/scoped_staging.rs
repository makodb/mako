use super::*;

fn scope(prefix: &[u8]) -> SqlScope {
    SqlScope::new(1, prefix.to_vec()).unwrap()
}
fn model() -> Model {
    let model = Model::default();
    model.0.lock().unwrap().sql_scope = Some(scope(b"db/"));
    model.seed(1, b"db/row", b"base");
    model
}
fn session(model: &Model) -> StagedSession {
    StagedSession::begin_sql_scoped(model, scope(b"db/"), Limits::default()).unwrap()
}

#[test]
fn scoped_begin_rejects_missing_or_changed_metadata_and_keeps_cleanup_identity() {
    for reported in [None, Some(scope(b"other/"))] {
        for lose_abort in [false, true] {
            let model = model();
            {
                let mut state = model.0.lock().unwrap();
                state.sql_scope = reported.clone();
                state.lose_abort = lose_abort;
            }
            let error = StagedSession::begin_sql_scoped(&model, scope(b"db/"), Limits::default())
                .err()
                .expect("mismatched ownership must not expose a staged session");
            assert_eq!(
                error.kind(),
                if lose_abort {
                    ErrorKind::UnknownCommit
                } else {
                    ErrorKind::InvalidArgument
                }
            );
            let state = model.0.lock().unwrap();
            assert_eq!(state.aborts, 1);
            assert_eq!(state.captures, 0);
            assert_eq!(state.requested_scopes, [scope(b"db/")]);
            assert_eq!(
                state.decisions[&error.transaction_id().unwrap()],
                Outcome::Abort
            );
        }
    }
}

#[test]
fn successor_rejects_missing_or_changed_scope_and_leaves_its_source_readable() {
    for reported in [None, Some(scope(b"other/"))] {
        for lose_abort in [false, true] {
            let model = model();
            let completion = session(&model).commit_retaining();
            completion.result.unwrap();
            let mut old = completion.reader.unwrap();
            {
                let mut state = model.0.lock().unwrap();
                state.sql_scope = reported.clone();
                state.lose_abort = lose_abort;
            }
            let error = old
                .begin_successor()
                .err()
                .expect("changed successor scope");
            assert_eq!(
                error.kind(),
                if lose_abort {
                    ErrorKind::UnknownCommit
                } else {
                    ErrorKind::InvalidArgument
                }
            );
            let id = error.transaction_id().unwrap();
            assert_ne!(id, old.id());
            assert_eq!(model.0.lock().unwrap().decisions[&id], Outcome::Abort);
            assert_eq!(model.0.lock().unwrap().aborts, 1);
            assert_eq!(old.get(1, b"db/row").unwrap(), Some(b"base".to_vec()));
        }
    }
}

#[test]
fn typed_refusals_keep_reader_and_marks_then_reserved_mode_survives_undo() {
    let model = model();
    model.0.lock().unwrap().admissions.extend([
        WriteAdmission::WriterBusy,
        WriteAdmission::Capacity,
        WriteAdmission::SnapshotChanged,
        WriteAdmission::Admitted,
    ]);
    let mut tx = session(&model);
    let id = tx.id();
    let mark = tx.savepoint().unwrap();
    for kind in [ErrorKind::TryAgain, ErrorKind::TryAgain, ErrorKind::Busy] {
        let error = tx.admit_write_mode(WriteMode::Reserved).unwrap_err();
        assert_eq!(error.kind(), kind);
        assert_eq!(error.transaction_id(), Some(id));
        assert_eq!(tx.get(1, b"db/row").unwrap(), Some(b"base".to_vec()));
        tx.rollback_to(mark).unwrap();
    }
    tx.admit_write_mode(WriteMode::Reserved).unwrap();
    tx.put(1, b"db/row", b"discard").unwrap();
    tx.rollback_to(mark).unwrap();
    tx.release(mark).unwrap();
    tx.admit_write().unwrap();
    tx.admit_write_mode(WriteMode::Reserved).unwrap();
    assert_eq!(
        model.0.lock().unwrap().admitted_modes,
        vec![WriteMode::Reserved; 4]
    );
    assert_eq!(tx.get(1, b"db/row").unwrap(), Some(b"base".to_vec()));
    tx.commit().unwrap();
    assert_eq!(model.0.lock().unwrap().staged, 0);
}

#[test]
fn invalid_scope_is_rejected_before_admission_or_provider_access_including_empty_scans() {
    let model = model();
    let mut tx = session(&model);
    let id = tx.id();
    for (table, key) in [(1, b"outside".as_slice()), (2, b"db/row".as_slice())] {
        for error in [
            tx.get(table, key).unwrap_err(),
            tx.put(table, key, b"bad").unwrap_err(),
            tx.delete(table, key).unwrap_err(),
            tx.scan(
                table,
                Bound::Included(key.to_vec()),
                Bound::Included(key.to_vec()),
                false,
                0,
            )
            .unwrap_err(),
            tx.cursor(
                table,
                Bound::Included(key.to_vec()),
                Bound::Included(key.to_vec()),
                true,
            )
            .err()
            .unwrap(),
        ] {
            assert_eq!(error.kind(), ErrorKind::InvalidArgument);
            assert_eq!(error.transaction_id(), Some(id));
        }
    }
    {
        let state = model.0.lock().unwrap();
        assert_eq!(state.reads, 0);
        assert!(state.admitted_modes.is_empty());
        assert_eq!(state.staged, 0);
    }
    tx.put(1, b"db/row", b"own").unwrap();
    tx.admit_write_mode(WriteMode::Reserved).unwrap();
    assert_eq!(tx.get(1, b"db/row").unwrap(), Some(b"own".to_vec()));
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    let mut old = completion.reader.unwrap();
    assert_eq!(
        old.get(2, b"db/row").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        old.scan(1, Bound::Unbounded, Bound::Unbounded, false, 0)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(old.get(1, b"db/row").unwrap(), Some(b"own".to_vec()));
}

#[test]
fn promotion_refusals_preserve_overlay_marks_and_original_identity() {
    let model = model();
    let mut tx = session(&model);
    let id = tx.id();
    tx.put(1, b"db/row", b"first").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put(1, b"db/row", b"second").unwrap();
    model.0.lock().unwrap().admissions.extend([
        WriteAdmission::WriterBusy,
        WriteAdmission::Capacity,
        WriteAdmission::Admitted,
    ]);
    for _ in 0..2 {
        let error = tx.admit_write_mode(WriteMode::Reserved).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TryAgain);
        assert_eq!(error.transaction_id(), Some(id));
        assert_eq!(tx.get(1, b"db/row").unwrap(), Some(b"second".to_vec()));
        tx.admit_write().unwrap();
    }
    tx.admit_write_mode(WriteMode::Reserved).unwrap();
    tx.rollback_to(mark).unwrap();
    tx.release(mark).unwrap();
    assert_eq!(tx.get(1, b"db/row").unwrap(), Some(b"first".to_vec()));
    tx.admit_write().unwrap();
    assert_eq!(
        model.0.lock().unwrap().admitted_modes,
        vec![
            WriteMode::Shared,
            WriteMode::Reserved,
            WriteMode::Reserved,
            WriteMode::Reserved
        ]
    );
    tx.commit().unwrap();
}

#[test]
fn pending_exclusion_preserves_overlay_marks_and_cursor_until_the_same_attempt_can_commit() {
    let model = model();
    model.0.lock().unwrap().exclusions.extend([
        Ok(ReaderExclusion::Pending),
        Ok(ReaderExclusion::Capacity),
        Ok(ReaderExclusion::Granted),
    ]);
    let mut tx = session(&model);
    let id = tx.id();
    tx.put(1, b"db/row", b"private").unwrap();
    let mark = tx.savepoint().unwrap();
    let generation = tx.generation();
    let mut cursor = tx
        .cursor(
            1,
            Bound::Included(b"db/".to_vec()),
            Bound::Excluded(b"db0".to_vec()),
            false,
        )
        .unwrap();
    for expected in [
        ReaderExclusion::Pending,
        ReaderExclusion::Capacity,
        ReaderExclusion::Granted,
    ] {
        assert_eq!(tx.exclude_readers().unwrap(), expected);
        assert_eq!(tx.id(), id);
        assert_eq!(tx.generation(), generation);
        assert_eq!(tx.get(1, b"db/row").unwrap(), Some(b"private".to_vec()));
        assert_eq!(model.rows()[&(1, b"db/row".to_vec())], b"base");
        assert_eq!(model.0.lock().unwrap().staged, 0);
    }
    let page = tx
        .page(&mut cursor, mako_kv::staged::PageLimits::default())
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].value, b"private");
    tx.put(1, b"db/row", b"undo").unwrap();
    tx.rollback_to(mark).unwrap();
    tx.release(mark).unwrap();
    assert_eq!(model.0.lock().unwrap().exclusion_calls, 3);
    assert_eq!(
        model.0.lock().unwrap().admitted_modes,
        vec![WriteMode::Shared, WriteMode::Reserved]
    );
    tx.commit().unwrap();
    assert_eq!(model.rows()[&(1, b"db/row".to_vec())], b"private");
}

#[test]
fn unknown_exclusion_keeps_the_original_error_and_requires_explicit_cleanup() {
    let model = model();
    let mut tx = session(&model);
    let id = tx.id();
    tx.put(1, b"db/row", b"private").unwrap();
    let mark = tx.savepoint().unwrap();
    model.0.lock().unwrap().exclusions.push_back(Err(Error::new(
        ErrorKind::UnknownCommit,
        "lost exclusion ownership reply",
    )));
    let error = tx.exclude_readers().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(tx.exclude_readers().unwrap_err().transaction_id(), Some(id));
    assert!(tx.get(1, b"db/row").is_err());
    assert!(tx.rollback_to(mark).is_err());
    assert_eq!(model.0.lock().unwrap().exclusion_calls, 1);
    tx.rollback().unwrap();
    assert_eq!(model.rows()[&(1, b"db/row".to_vec())], b"base");
}
