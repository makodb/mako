use super::*;

fn scopes() -> SqlScopes {
    SqlScopes::new(vec![
        SqlScope::new(1, b"a/".to_vec()).unwrap(),
        SqlScope::new(1, b"c/".to_vec()).unwrap(),
        SqlScope::new(2, vec![255]).unwrap(),
    ])
    .unwrap()
}
fn model() -> Model {
    let model = Model::default();
    model.0.lock().unwrap().scope_set = Some(scopes());
    model.seed(1, b"a/row", b"old-a");
    model.seed(1, b"c/row", b"old-c");
    model.seed(1, b"b/private", b"excluded");
    model.seed(2, &[255, 0], b"old-other-table");
    model
}
fn begin(model: &Model) -> StagedSession {
    StagedSession::begin_sql_scopes(model, scopes(), Limits::default()).unwrap()
}

#[test]
fn catalog_writes_and_savepoints_share_one_attempt_and_one_completion() {
    let model = model();
    let mut tx = begin(&model);
    let id = tx.id();
    tx.put(1, b"a/row", b"kept-a").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put(1, b"a/row", b"discard-a").unwrap();
    tx.put(1, b"c/row", b"discard-c").unwrap();
    tx.delete(2, &[255, 0]).unwrap();
    tx.rollback_to(mark).unwrap();
    tx.release(mark).unwrap();
    assert_eq!(tx.get(1, b"a/row").unwrap(), Some(b"kept-a".to_vec()));
    assert_eq!(tx.get(1, b"c/row").unwrap(), Some(b"old-c".to_vec()));
    assert_eq!(
        tx.get(2, &[255, 0]).unwrap(),
        Some(b"old-other-table".to_vec())
    );
    tx.put(1, b"c/row", b"kept-c").unwrap();
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    assert_eq!(completion.outcome, Some(Outcome::Commit));
    let mut reader = completion.reader.unwrap();
    assert_eq!(reader.id(), id);
    for (key, expected) in [
        (b"a/row".as_slice(), b"kept-a".as_slice()),
        (b"c/row", b"kept-c"),
    ] {
        assert_eq!(reader.get(1, key).unwrap(), Some(expected.to_vec()));
        assert_eq!(model.rows()[&(1, key.to_vec())], expected);
    }
    assert_eq!(model.rows()[&(1, b"b/private".to_vec())], b"excluded");
    let state = model.0.lock().unwrap();
    assert_eq!(state.sequence, 1);
    assert_eq!(state.captures, 1);
    assert_eq!(state.commits, 1);
    assert_eq!(state.aborts, 0);
    assert_eq!(state.decisions.len(), 1);
    assert_eq!(state.decisions[&id], Outcome::Commit);
    assert_eq!(state.requested_scope_sets, [scopes()]);
}

#[test]
fn gaps_and_ranges_between_catalogs_never_reach_the_provider() {
    let model = model();
    let mut tx = begin(&model);
    let before = model.0.lock().unwrap().reads;
    for (table, key) in [
        (1, b"b/private".as_slice()),
        (1, b"a"),
        (3, b"a/row"),
        (2, b"a/row"),
    ] {
        assert!(tx.get(table, key).is_err());
        assert!(tx.put(table, key, b"bad").is_err());
        assert!(tx.delete(table, key).is_err());
    }
    for (lower, upper) in [
        (
            Bound::Included(b"a/".to_vec()),
            Bound::Excluded(b"c0".to_vec()),
        ),
        (
            Bound::Included(b"a/".to_vec()),
            Bound::Included(b"c/row".to_vec()),
        ),
        (Bound::Unbounded, Bound::Excluded(b"a0".to_vec())),
    ] {
        assert!(tx.scan(1, lower.clone(), upper.clone(), false, 10).is_err());
        assert!(tx.cursor(1, lower, upper, true).is_err());
    }
    assert_eq!(model.0.lock().unwrap().reads, before);
    assert_eq!(model.0.lock().unwrap().scans, 0);
    let rows = tx
        .scan(
            1,
            Bound::Included(b"a/".to_vec()),
            Bound::Excluded(b"a0".to_vec()),
            false,
            10,
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, b"a/row");
    assert_eq!(
        tx.scan(2, Bound::Included(vec![255]), Bound::Unbounded, true, 10)
            .unwrap()
            .len(),
        1
    );
    tx.commit().unwrap();
}

#[test]
fn changed_scope_sets_abort_before_capture_and_keep_uncertain_cleanup_identity() {
    for reported in [
        None,
        Some(SqlScopes::from(SqlScope::new(1, vec![]).unwrap())),
        Some(SqlScopes::from(SqlScope::new(1, b"a/".to_vec()).unwrap())),
    ] {
        for lose_abort in [false, true] {
            let model = model();
            {
                let mut state = model.0.lock().unwrap();
                state.scope_set = reported.clone();
                state.lose_abort = lose_abort;
            }
            let error = StagedSession::begin_sql_scopes(&model, scopes(), Limits::default())
                .err()
                .unwrap();
            assert_eq!(
                error.kind(),
                if lose_abort {
                    ErrorKind::UnknownCommit
                } else {
                    ErrorKind::InvalidArgument
                }
            );
            let state = model.0.lock().unwrap();
            assert_eq!(state.captures, 0);
            assert_eq!(state.aborts, 1);
            assert_eq!(
                state.decisions[&error.transaction_id().unwrap()],
                Outcome::Abort
            );
        }
    }
}

#[test]
fn successor_cannot_widen_a_retained_catalog_set() {
    for lose_abort in [false, true] {
        let model = model();
        let completion = begin(&model).commit_retaining();
        completion.result.unwrap();
        let mut reader = completion.reader.unwrap();
        {
            let mut state = model.0.lock().unwrap();
            state.scope_set = Some(SqlScopes::from(SqlScope::new(1, vec![]).unwrap()));
            state.lose_abort = lose_abort;
        }
        let error = reader.begin_successor().err().unwrap();
        assert_eq!(
            error.kind(),
            if lose_abort {
                ErrorKind::UnknownCommit
            } else {
                ErrorKind::InvalidArgument
            }
        );
        assert_ne!(error.transaction_id(), Some(reader.id()));
        assert_eq!(reader.get(1, b"a/row").unwrap(), Some(b"old-a".to_vec()));
        assert_eq!(reader.get(1, b"c/row").unwrap(), Some(b"old-c".to_vec()));
        assert!(reader.get(1, b"b/private").is_err());
    }
}

#[test]
fn uncertain_multi_catalog_commit_returns_one_original_identity_without_a_reader() {
    let model = model();
    let mut tx = begin(&model);
    let id = tx.id();
    tx.put(1, b"a/row", b"once-a").unwrap();
    tx.put(1, b"c/row", b"once-c").unwrap();
    model.0.lock().unwrap().lose_commit = true;
    let completion = tx.commit_retaining();
    let error = completion.result.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(completion.reader.is_none());
    assert_eq!(model.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(model.rows()[&(1, b"a/row".to_vec())], b"once-a");
    assert_eq!(model.rows()[&(1, b"c/row".to_vec())], b"once-c");
    assert_eq!(model.0.lock().unwrap().commits, 1);
}

#[test]
fn legacy_providers_refuse_multiple_scopes_without_starting_an_attempt() {
    struct Legacy(Model);
    impl Backend for Legacy {
        fn begin(&self) -> Result<Box<dyn Session>> {
            self.0.begin()
        }
        fn begin_sql_scoped(&self, scope: SqlScope) -> Result<Box<dyn Session>> {
            self.0.begin_sql_scoped(scope)
        }
        fn resolve(&self, id: TransactionId) -> Result<Outcome> {
            self.0.resolve(id)
        }
    }
    let model = Model::default();
    let legacy = Legacy(model.clone());
    let error = StagedSession::begin_sql_scopes(&legacy, scopes(), Limits::default())
        .err()
        .unwrap();
    assert_eq!(error.kind(), ErrorKind::NotSupported);
    let state = model.0.lock().unwrap();
    assert_eq!(state.sequence, 0);
    assert_eq!(state.captures, 0);
    assert_eq!(state.aborts, 0);
}

#[test]
fn scope_capture_rejects_provider_changes_before_exposing_any_rows() {
    for lose_abort in [false, true] {
        let model = model();
        {
            let mut state = model.0.lock().unwrap();
            state.scope_set_after_capture =
                Some(SqlScopes::from(SqlScope::new(1, vec![]).unwrap()));
            state.lose_abort = lose_abort;
        }
        let error = StagedSession::begin_sql_scopes(&model, scopes(), Limits::default())
            .err()
            .expect("capture must not widen catalog ownership");
        assert_eq!(
            error.kind(),
            if lose_abort {
                ErrorKind::UnknownCommit
            } else {
                ErrorKind::InvalidArgument
            }
        );
        let state = model.0.lock().unwrap();
        assert_eq!(state.captures, 1);
        assert_eq!(state.reads, 0);
        assert_eq!(state.aborts, 1);
        assert_eq!(
            state.decisions[&error.transaction_id().unwrap()],
            Outcome::Abort
        );
    }
}
