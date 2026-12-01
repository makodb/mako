use super::*;

fn scope(prefix: &[u8]) -> SqlScope {
    SqlScope::new(1, prefix.to_vec()).unwrap()
}
fn model() -> Model {
    let model = Model::default();
    model.0.lock().unwrap().scope_set =
        Some(SqlScopes::new(vec![scope(b"a/"), scope(b"z/")]).unwrap());
    model.seed(1, b"a/row", b"old-a");
    model.seed(1, b"z/row", b"old-z");
    model
}
fn begin(model: &Model) -> StagedSession {
    let scopes = model.0.lock().unwrap().scope_set.clone().unwrap();
    StagedSession::begin_sql_scopes(model, scopes, Limits::default()).unwrap()
}
fn modes(a: WriteMode, z: WriteMode) -> SqlWriteModes {
    SqlWriteModes::new(vec![(scope(b"z/"), z), (scope(b"a/"), a)]).unwrap()
}

#[test]
fn private_mutations_admit_only_their_catalog_and_preserve_reservations_after_undo() {
    let model = model();
    let mut tx = begin(&model);
    tx.admit_catalog_writes((scope(b"a/"), WriteMode::Reserved).into())
        .unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put(1, b"a/row", b"discard-a").unwrap();
    tx.put(1, b"z/row", b"discard-z").unwrap();
    tx.rollback_to(mark).unwrap();
    tx.put(1, b"a/row", b"keep-a").unwrap();
    tx.put(1, b"z/row", b"keep-z").unwrap();
    tx.admit_write().unwrap();
    tx.commit().unwrap();
    let state = model.0.lock().unwrap();
    assert_eq!(
        state.catalog_requests,
        [
            (scope(b"a/"), WriteMode::Reserved).into(),
            (scope(b"z/"), WriteMode::Shared).into(),
        ]
    );
    assert_eq!(state.rows[&(1, b"a/row".to_vec())], b"keep-a");
    assert_eq!(state.rows[&(1, b"z/row".to_vec())], b"keep-z");
    assert_eq!((state.sequence, state.commits, state.aborts), (1, 1, 0));
}

#[test]
fn multi_promotion_refusal_keeps_rows_marks_modes_and_cursor_generation() {
    for refusal in [
        WriteAdmission::WriterBusy,
        WriteAdmission::Capacity,
        WriteAdmission::SnapshotChanged,
    ] {
        let model = model();
        let mut tx = begin(&model);
        tx.put(1, b"a/row", b"kept").unwrap();
        let mark = tx.savepoint().unwrap();
        tx.put(1, b"z/row", b"discarded").unwrap();
        let generation = tx.generation();
        model.0.lock().unwrap().admissions.push_back(refusal);
        let desired = modes(WriteMode::Reserved, WriteMode::Reserved);
        let error = tx.admit_catalog_writes(desired.clone()).unwrap_err();
        assert_eq!(error.transaction_id(), Some(tx.id()));
        assert_eq!(
            error.kind(),
            if refusal == WriteAdmission::SnapshotChanged {
                ErrorKind::Busy
            } else {
                ErrorKind::TryAgain
            }
        );
        assert_eq!(tx.generation(), generation);
        assert_eq!(tx.get(1, b"a/row").unwrap().unwrap(), b"kept");
        assert_eq!(tx.get(1, b"z/row").unwrap().unwrap(), b"discarded");
        tx.rollback_to(mark).unwrap();
        tx.admit_write().unwrap();
        assert_eq!(model.0.lock().unwrap().catalog_requests.len(), 3);
        tx.admit_catalog_writes(desired.clone()).unwrap();
        tx.put(1, b"z/row", b"retry").unwrap();
        tx.commit().unwrap();
        let state = model.0.lock().unwrap();
        assert_eq!(&state.catalog_requests[2..], &[desired.clone(), desired]);
        assert_eq!(state.rows[&(1, b"a/row".to_vec())], b"kept");
        assert_eq!(state.rows[&(1, b"z/row".to_vec())], b"retry");
    }
}

#[test]
fn ambiguous_and_unauthorized_exclusion_cannot_change_any_mode() {
    let model = model();
    let mut tx = begin(&model);
    assert_eq!(
        tx.exclude_readers().unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        tx.exclude_connections().unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        tx.exclude_catalog_readers(scope(b"a/")).unwrap(),
        ReaderExclusion::Granted
    );
    assert_eq!(
        tx.exclude_catalog_connections(scope(b"z/")).unwrap(),
        ReaderExclusion::Granted
    );
    for bad in [scope(b""), scope(b"a/narrow/"), scope(b"outside/")] {
        assert_eq!(
            tx.exclude_catalog_readers(bad.clone()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            tx.admit_catalog_writes((bad, WriteMode::Reserved).into())
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument
        );
    }
    tx.put(1, b"a/row", b"still-healthy").unwrap();
    tx.rollback().unwrap();
    let state = model.0.lock().unwrap();
    assert_eq!(state.catalog_requests.len(), 2);
    assert_eq!(
        state.catalog_exclusions,
        [(scope(b"a/"), false), (scope(b"z/"), true)]
    );
}

#[test]
fn successor_admits_requested_modes_before_exposure_and_refusal_preserves_old_rows() {
    let model = model();
    let mut tx = begin(&model);
    tx.put(1, b"a/row", b"committed").unwrap();
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    let mut old = completion.reader.unwrap();
    let requested = modes(WriteMode::Shared, WriteMode::Reserved);
    model
        .0
        .lock()
        .unwrap()
        .admissions
        .push_back(WriteAdmission::WriterBusy);
    assert_eq!(
        old.begin_successor_catalogs(requested.clone())
            .err()
            .unwrap()
            .kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(old.get(1, b"a/row").unwrap().unwrap(), b"committed");
    let mut next = old.begin_successor_catalogs(requested.clone()).unwrap();
    assert_ne!(next.id(), old.id());
    let requests = model.0.lock().unwrap().catalog_requests.len();
    next.put(1, b"a/row", b"new-a").unwrap();
    next.put(1, b"z/row", b"new-z").unwrap();
    assert_eq!(model.0.lock().unwrap().catalog_requests.len(), requests);
    next.commit().unwrap();
    assert_eq!(old.get(1, b"a/row").unwrap().unwrap(), b"committed");
    assert_eq!(old.get(1, b"z/row").unwrap().unwrap(), b"old-z");
}

#[test]
fn mode_sets_reject_overlap_duplicate_and_budget_overflow_before_any_provider_work() {
    assert!(SqlWriteModes::new(vec![]).is_err());
    for second in [scope(b"a/"), scope(b"a/child/")] {
        assert!(SqlWriteModes::new(vec![
            (scope(b"a/"), WriteMode::Shared),
            (second, WriteMode::Reserved)
        ])
        .is_err());
    }
    assert!(SqlWriteModes::new(
        (0..1000)
            .map(|n| (SqlScope::new(n, vec![]).unwrap(), WriteMode::Shared))
            .collect()
    )
    .is_err());
    assert_eq!(
        modes(WriteMode::Shared, WriteMode::Reserved).as_slice(),
        &[
            (scope(b"a/"), WriteMode::Shared),
            (scope(b"z/"), WriteMode::Reserved)
        ]
    );
}
