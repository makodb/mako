use super::*;
use mako_kv::{staged::PageLimits, CatalogAdmission};

fn scope(prefix: &[u8]) -> SqlScope {
    SqlScope::new(1, prefix.to_vec()).unwrap()
}
fn desired() -> SqlScopes {
    SqlScopes::new(vec![scope(b"a/"), scope(b"z/")]).unwrap()
}
fn setup() -> (Model, StagedSession) {
    let model = Model::default();
    model.0.lock().unwrap().sql_scope = Some(scope(b"a/"));
    model.seed(1, b"a/row", b"old-a");
    model.seed(1, b"z/row", b"old-z");
    let tx = StagedSession::begin_sql_scoped(&model, scope(b"a/"), Limits::default()).unwrap();
    (model, tx)
}

#[test]
fn extension_keeps_private_rows_old_cursors_and_savepoints_without_native_staging() {
    let (model, mut tx) = setup();
    tx.put(1, b"a/row", b"kept").unwrap();
    let mark = tx.savepoint().unwrap();
    let mut cursor = tx
        .cursor(
            1,
            Bound::Included(b"a/".to_vec()),
            Bound::Excluded(b"a0".to_vec()),
            false,
        )
        .unwrap();
    let generation = tx.generation();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        CatalogAdmission::Admitted
    );
    assert_eq!(tx.generation(), generation);
    assert_eq!(
        tx.page(&mut cursor, PageLimits::default()).unwrap().rows[0].value,
        b"kept"
    );
    assert_eq!(tx.get(1, b"z/row").unwrap().unwrap(), b"old-z");
    tx.put(1, b"z/row", b"discard").unwrap();
    tx.rollback_to(mark).unwrap();
    tx.put(1, b"z/row", b"keep-z").unwrap();
    assert_eq!(model.0.lock().unwrap().staged, 0);
    tx.commit().unwrap();
    let state = model.0.lock().unwrap();
    assert_eq!(state.rows[&(1, b"a/row".to_vec())], b"kept");
    assert_eq!(state.rows[&(1, b"z/row".to_vec())], b"keep-z");
    assert_eq!((state.sequence, state.commits, state.aborts), (1, 1, 0));
}

#[test]
fn refused_extensions_preserve_old_ownership_rows_marks_and_original_identity() {
    for refusal in [CatalogAdmission::Blocked, CatalogAdmission::Capacity] {
        let (model, mut tx) = setup();
        let id = tx.id();
        tx.put(1, b"a/row", b"kept").unwrap();
        let mark = tx.savepoint().unwrap();
        tx.put(1, b"a/row", b"discard").unwrap();
        let generation = tx.generation();
        model
            .0
            .lock()
            .unwrap()
            .extension_results
            .push_back(Ok(refusal));
        assert_eq!(tx.extend_catalog_scopes(desired()).unwrap(), refusal);
        assert_eq!(tx.id(), id);
        assert_eq!(tx.generation(), generation);
        assert_eq!(
            tx.get(1, b"z/row").unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(tx.get(1, b"a/row").unwrap().unwrap(), b"discard");
        tx.rollback_to(mark).unwrap();
        assert_eq!(
            tx.extend_catalog_scopes(desired()).unwrap(),
            CatalogAdmission::Admitted
        );
        tx.put(1, b"z/row", b"retry").unwrap();
        tx.commit().unwrap();
        assert_eq!(model.rows()[&(1, b"a/row".to_vec())], b"kept");
    }
}

#[test]
fn extension_must_preserve_every_exact_scope_before_contacting_provider() {
    let (model, mut tx) = setup();
    for bad in [scope(b""), scope(b"a/narrow/"), scope(b"z/")] {
        assert_eq!(
            tx.extend_catalog_scopes(bad.into()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert!(model.0.lock().unwrap().extensions.is_empty());
    tx.put(1, b"a/row", b"healthy").unwrap();
    tx.rollback().unwrap();
}

#[test]
fn dishonest_extension_metadata_fences_private_reads_and_keeps_cleanup_identity() {
    for admission in [
        CatalogAdmission::Admitted,
        CatalogAdmission::Blocked,
        CatalogAdmission::Capacity,
    ] {
        let (model, mut tx) = setup();
        let id = tx.id();
        tx.put(1, b"a/row", b"private").unwrap();
        {
            let mut state = model.0.lock().unwrap();
            state.extension_results.push_back(Ok(admission));
            state.extension_override = Some(if admission == CatalogAdmission::Admitted {
                scope(b"a/").into()
            } else {
                desired()
            });
        }
        let error = tx.extend_catalog_scopes(desired()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidArgument);
        assert_eq!(error.transaction_id(), Some(id));
        assert!(tx.get(1, b"a/row").is_err());
        tx.rollback().unwrap();
        assert_eq!(model.0.lock().unwrap().aborts, 1);
    }
}

#[test]
fn uncertain_extension_never_exposes_cached_private_data_or_new_catalogs() {
    let (model, mut tx) = setup();
    let id = tx.id();
    tx.put(1, b"a/row", b"private").unwrap();
    model
        .0
        .lock()
        .unwrap()
        .extension_results
        .push_back(Err(Error::new(
            ErrorKind::UnknownCommit,
            "lost extension reply",
        )));
    let error = tx.extend_catalog_scopes(desired()).unwrap_err();
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert!(tx.get(1, b"a/row").is_err());
    assert!(tx.get(1, b"z/row").is_err());
    tx.rollback().unwrap();
    assert_eq!(model.rows()[&(1, b"a/row".to_vec())], b"old-a");
}
