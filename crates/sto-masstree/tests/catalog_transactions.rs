#![cfg(mtree_native_integration)]
use masstree::{Runtime as NativeRuntime, RuntimeConfig as NativeConfig};
use sto_core::{clock::distributed::CommitTime, CommitOutcome, Runtime, RuntimeConfig, TxnCell};
use sto_masstree::{
    rows::Budget, CatalogAdmission, ScanBound, ScanDirection, ScanRequest, Table, TableConfig,
};

fn committed(result: CommitOutcome) {
    assert!(matches!(result, CommitOutcome::Committed(_)), "{result:?}");
}
fn scope() -> ScanRequest<'static> {
    ScanRequest::new(ScanDirection::Forward, 8)
        .with_lower(ScanBound::Included(b"a/"))
        .with_upper(ScanBound::Excluded(b"a0"))
}

#[test]
fn aliases_use_canonical_intents_in_local_and_heterogeneous_commit() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let nw = native.attach().unwrap();
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = rt.attach().unwrap();
    let cell = TxnCell::new(&rt, 0_u8).unwrap();
    for local_versions in [false, true] {
        for mixed in [false, true] {
            let budget = Budget::new(u64::MAX).unwrap();
            let table = Table::with_budget(
                &rt,
                &native,
                &nw,
                TableConfig::new().with_record_local_versions(local_versions),
                &budget,
            )
            .unwrap();
            let mut tx = worker.begin().unwrap();
            let pin = table.capture_catalog_pin(b"a/").unwrap();
            let cut = budget.capture().unwrap();
            let alias = table.bind_catalog_view(&mut tx, pin, cut).unwrap();
            assert!(table
                .catalog_get(&mut tx, &nw, &alias, b"a/new")
                .unwrap()
                .value
                .is_none());
            assert!(table
                .catalog_scan(&mut tx, &nw, &alias, scope())
                .unwrap()
                .rows
                .is_empty());
            assert_eq!(
                table.adopt_catalog_writer(&mut tx, &alias).unwrap(),
                CatalogAdmission::Admitted
            );
            table
                .catalog_write(&mut tx, &nw, &alias, b"a/new", Some(b"first"))
                .unwrap();
            table
                .catalog_write(&mut tx, &nw, &alias, b"a/new", Some(b"final"))
                .unwrap();
            table.put(&mut tx, &nw, b"b/raw", b"raw").unwrap();
            if mixed {
                cell.set(&mut tx, 1).unwrap();
            }
            let intents = table.intents(&tx).unwrap();
            assert_eq!(intents.len(), 2);
            assert_eq!(
                intents
                    .iter()
                    .find(|r| r.key == b"a/new")
                    .unwrap()
                    .value
                    .as_deref(),
                Some(b"final".as_slice())
            );
            assert_eq!(
                table
                    .catalog_scan(&mut tx, &nw, &alias, scope())
                    .unwrap()
                    .rows
                    .len(),
                1
            );
            committed(tx.commit().unwrap());
            let mut tx = worker.begin().unwrap();
            assert_eq!(
                table.get(&mut tx, &nw, b"a/new").unwrap().as_deref(),
                Some(b"final".as_slice())
            );
            assert_eq!(
                table.get(&mut tx, &nw, b"b/raw").unwrap().as_deref(),
                Some(b"raw".as_slice())
            );
            if mixed {
                assert_eq!(cell.get(&mut tx).unwrap(), 1);
            }
            committed(tx.commit().unwrap());
        }
    }
}

#[test]
fn every_ordinary_mutation_entry_rejects_alias_overlap_before_effects() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let nw = native.attach().unwrap();
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = rt.attach().unwrap();
    let budget = Budget::new(u64::MAX).unwrap();
    let table = Table::with_budget(
        &rt,
        &native,
        &nw,
        TableConfig::new().with_distributed_history(true),
        &budget,
    )
    .unwrap();
    let mut tx = worker.begin().unwrap();
    let pin = table.capture_catalog_pin(b"a/").unwrap();
    let alias = table
        .bind_catalog_view(&mut tx, pin, budget.capture().unwrap())
        .unwrap();
    table.adopt_catalog_writer(&mut tx, &alias).unwrap();
    assert!(table.set(&mut tx, &nw, b"a/no", b"no").is_err());
    assert!(table.put(&mut tx, &nw, b"a/no", b"no").is_err());
    assert!(table.insert(&mut tx, &nw, b"a/no", b"no").is_err());
    assert!(table.remove(&mut tx, &nw, b"a/no").is_err());
    assert!(table.stage_tombstone(&mut tx, &nw, b"a/no").is_err());
    assert!(table
        .stage_replay(&mut tx, &nw, b"a/no", None, CommitTime::default())
        .is_err());
    assert!(table.intents(&tx).unwrap().is_empty());
    table
        .catalog_write(&mut tx, &nw, &alias, b"a/yes", Some(b"yes"))
        .unwrap();
    committed(tx.commit().unwrap());
    let mut tx = worker.begin().unwrap();
    assert_eq!(table.get(&mut tx, &nw, b"a/no").unwrap(), None);
    assert_eq!(
        table.get(&mut tx, &nw, b"a/yes").unwrap().as_deref(),
        Some(b"yes".as_slice())
    );
    committed(tx.commit().unwrap());
}

#[test]
fn wrong_table_or_frame_alias_cannot_access_or_replace_original_binding() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let nw = native.attach().unwrap();
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = rt.attach().unwrap();
    let budget = Budget::new(u64::MAX).unwrap();
    let table = Table::with_budget(&rt, &native, &nw, TableConfig::new(), &budget).unwrap();
    let other = Table::with_budget(&rt, &native, &nw, TableConfig::new(), &budget).unwrap();
    let mut tx = worker.begin().unwrap();
    let pin = table.capture_catalog_pin(b"a/").unwrap();
    let old = table
        .bind_catalog_view(&mut tx, pin, budget.capture().unwrap())
        .unwrap();
    tx.abort();
    let mut tx = worker.begin().unwrap();
    let pin = table.capture_catalog_pin(b"a/").unwrap();
    let alias = table
        .bind_catalog_view(&mut tx, pin, budget.capture().unwrap())
        .unwrap();
    assert!(table.catalog_get(&mut tx, &nw, &old, b"a/key").is_err());
    assert!(other.catalog_get(&mut tx, &nw, &alias, b"a/key").is_err());
    assert!(table.adopt_catalog_writer(&mut tx, &old).is_err());
    assert_eq!(
        table.adopt_catalog_writer(&mut tx, &alias).unwrap(),
        CatalogAdmission::Admitted
    );
    table
        .catalog_write(&mut tx, &nw, &alias, b"a/key", Some(b"own"))
        .unwrap();
    committed(tx.commit().unwrap());
}

#[test]
fn pending_guard_blocks_local_commit_and_survives_heterogeneous_execution_checks() {
    let native = NativeRuntime::new(NativeConfig::new()).unwrap();
    let nw = native.attach().unwrap();
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let mut worker = rt.attach().unwrap();
    let budget = Budget::new(u64::MAX).unwrap();
    let table = Table::with_budget(&rt, &native, &nw, TableConfig::new(), &budget).unwrap();
    let cell = TxnCell::new(&rt, 0_u8).unwrap();
    for confirm in [false, true] {
        let mut tx = worker.begin().unwrap();
        let pin = table.capture_catalog_pin(b"a/").unwrap();
        let alias = table
            .bind_catalog_view(&mut tx, pin, budget.capture().unwrap())
            .unwrap();
        table.stage_catalog_writer(&mut tx, &alias, 1).unwrap();
        // An ordered read may revalidate earlier predicates during execution.
        // Pending admission blocks final validation, not the immutable reads.
        assert_eq!(cell.get(&mut tx).unwrap(), 0);
        cell.set(&mut tx, 1).unwrap();
        if confirm {
            table.confirm_catalog_writer(&mut tx, &alias, 1).unwrap();
            table
                .catalog_write(&mut tx, &nw, &alias, b"a/own", Some(b"own"))
                .unwrap();
            committed(tx.commit().unwrap());
        } else {
            assert!(matches!(tx.commit().unwrap(), CommitOutcome::Aborted(_)));
        }
    }
}
