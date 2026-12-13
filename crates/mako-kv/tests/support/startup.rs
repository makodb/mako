use super::*;
use mako_kv::{
    runtime::RuntimeBackend,
    staged::{Limits, StagedSession},
    SqlScope,
};
use std::time::Duration;

#[test]
fn scoped_commit_after_coordinator_restart_keeps_the_live_peer() {
    let cluster = Cluster::new_sql();
    let config = cluster.reopen_config();
    let remaining = cluster.release_backend();
    // A live peer must refresh its connection to the replaced coordinator
    // before checking the next saved decision. Keep its process and data.
    for round in 0..4 {
        let backend = RuntimeBackend::open_config(config.clone()).unwrap();
        backend.wait_ready(Duration::from_secs(30)).unwrap();
        let scope = SqlScope::new(1, format!("startup/{round}/").into_bytes()).unwrap();
        for key in 0..8 {
            let key = format!("startup/{round}/{key}");
            let mut writer =
                StagedSession::begin_sql_scoped(&backend, scope.clone(), Limits::default())
                    .unwrap();
            let id = writer.id();
            writer.put(1, key.as_bytes(), b"committed").unwrap();
            writer
                .commit()
                .unwrap_or_else(|error| panic!("round {round}, transaction {id:?}: {error}"));
            assert_eq!(
                backend
                    .read_sql_metadata(scope.clone(), key.as_bytes())
                    .unwrap()
                    .value,
                Some(b"committed".to_vec())
            );
        }
        drop(backend);
    }
    let backend = RuntimeBackend::open_config(config).unwrap();
    backend.wait_ready(Duration::from_secs(30)).unwrap();
    for round in 0..4 {
        let scope = SqlScope::new(1, format!("startup/{round}/").into_bytes()).unwrap();
        for key in 0..8 {
            let key = format!("startup/{round}/{key}");
            assert_eq!(
                backend
                    .read_sql_metadata(scope.clone(), key.as_bytes())
                    .unwrap()
                    .value,
                Some(b"committed".to_vec())
            );
        }
    }
    drop(backend);
    drop(remaining);
}
