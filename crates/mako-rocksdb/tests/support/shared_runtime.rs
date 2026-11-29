//! Cross-interface ownership tests, run by the native fresh-process suite.
use super::{addresses, config, Directory};
use mako_kv::{runtime::RuntimeBackend, Backend};
use mako_rocksdb::{ErrorKind, DB};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

#[test]
fn kv_and_rocks_share_conflicts_and_session_owned_runtime_lifetime() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    let backend = Arc::new(RuntimeBackend::open_config(cfg.clone()).unwrap());
    backend.wait_ready(Duration::from_secs(20)).unwrap();
    let first = DB::from_runtime_backend(backend.clone()).unwrap();
    let second = DB::from_runtime_backend(backend.clone()).unwrap();

    let mut raw = backend.begin().unwrap();
    raw.put(1, b"shared", b"kv").unwrap();
    assert_eq!(first.get(b"shared").unwrap(), None);
    raw.commit().unwrap();
    assert_eq!(second.get(b"shared").unwrap(), Some(b"kv".to_vec()));

    let mut raw = backend.begin().unwrap();
    assert_eq!(raw.get(1, b"shared").unwrap(), Some(b"kv".to_vec()));
    first.put(b"shared", b"rocks").unwrap();
    assert_eq!(raw.commit().unwrap_err().kind(), ErrorKind::Busy);

    let mut surviving = backend.begin().unwrap();
    drop(first);
    drop(second);
    drop(backend);
    assert_eq!(
        surviving.get(1, b"shared").unwrap(),
        Some(b"rocks".to_vec())
    );
    surviving.put(1, b"last-owner", b"committed").unwrap();
    surviving.commit().unwrap();

    cfg.persistence.as_mut().unwrap().create = false;
    let reopened = DB::open_config(cfg).unwrap();
    reopened.wait_ready(Duration::from_secs(20)).unwrap();
    assert_eq!(
        reopened.get(b"last-owner").unwrap(),
        Some(b"committed".to_vec())
    );
}

#[test]
fn kv_tables_do_not_require_rocks_default_column_family() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    cfg.tables[0].name = "sql_records".into();
    let backend = Arc::new(RuntimeBackend::open_config(cfg).unwrap());
    backend.wait_ready(Duration::from_secs(20)).unwrap();
    assert!(matches!(DB::from_runtime_backend(backend.clone()), Err(e)
        if e.kind() == ErrorKind::InvalidArgument));
    let mut raw = backend.begin().unwrap();
    raw.put(1, b"record", b"value").unwrap();
    raw.commit().unwrap();
    let mut raw = backend.begin().unwrap();
    assert_eq!(raw.get(1, b"record").unwrap(), Some(b"value".to_vec()));
    raw.commit().unwrap();
}

#[test]
fn rocks_schema_validation_precedes_runtime_storage_startup() {
    let root = Directory::new();
    let peers = BTreeMap::from([(0, addresses(1).remove(0))]);
    let mut cfg = config(&root.0, 0, &peers, false, false);
    cfg.tables[0].name = "sql_records".into();
    assert!(matches!(DB::open_config(cfg), Err(e)
        if e.kind() == ErrorKind::InvalidArgument));
    assert_eq!(std::fs::read_dir(&root.0).unwrap().count(), 0);
}
