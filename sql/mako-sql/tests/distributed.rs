//! SQL table/index objects distributed through the public migration protocol.
#[cfg(feature = "test-hooks")]
#[path = "support/attached_recovery.rs"]
mod attached_recovery;
#[path = "support/distributed.rs"]
mod support;

use mako_sql::{Connection, Database, StepResult};
use serde_json::json;
use support::{owner, query, root, tree_prefix, wait, Cluster};

#[test]
fn distributed_sql_child() {
    support::child();
}

fn seed(cluster: &Cluster) -> (Database, Connection, u64) {
    let db = cluster.database();
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,k TEXT NOT NULL,v INTEGER); CREATE UNIQUE INDEX t_k ON t(k); BEGIN").unwrap();
    for i in 1..=128 {
        conn.execute(format!("INSERT INTO t VALUES({i},'k{i:03}',{})", i * 10))
            .unwrap();
    }
    conn.execute("COMMIT").unwrap();
    let index = root(&conn, "t_k");
    assert!(index > root(&conn, "t"));
    (db, conn, index)
}
fn compare_scans(conn: &Connection) {
    assert_eq!(
        query(conn, "PRAGMA integrity_check"),
        vec![vec![json!("ok")]]
    );
    let rows = query(conn, "SELECT id,k,v FROM t NOT INDEXED ORDER BY k");
    assert_eq!(
        query(conn, "SELECT id,k,v FROM t INDEXED BY t_k ORDER BY k"),
        rows
    );
    assert_eq!(
        query(conn, "SELECT id,k,v FROM t INDEXED BY t_k ORDER BY k DESC"),
        rows.iter().rev().cloned().collect::<Vec<_>>()
    );
    assert_eq!(
        query(conn, "SELECT k FROM t INDEXED BY t_k ORDER BY k"),
        rows.iter().map(|r| vec![r[1].clone()]).collect::<Vec<_>>()
    );
}

fn index_split(prefix: &[u8], keys: &[Vec<u8>]) -> Vec<u8> {
    let kind_offset = prefix.len() + 32;
    let nodes: Vec<_> = keys.iter().filter(|k| k[kind_offset] == 0).collect();
    assert!(nodes.len() >= 3, "seed must split the logical B-tree");
    nodes[nodes.len() / 2].to_vec()
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_index_migration_recovers_after_destination_dies_with_a_prepared_row() {
    let mut cluster = Cluster::with_migration_pause(Some("row-prepared"));
    let (db, conn, index) = seed(&cluster);
    let table = root(&conn, "t");
    drop(conn);
    let (observed, captures) = cluster.observed_history();
    let original = observed.connect().unwrap();
    let opening = captures();
    let before = query(&original, "SELECT id,k,v FROM t NOT INDEXED ORDER BY k");
    let captured = captures();
    assert!(captured.starts_with(&opening));
    // The first schema read after the format probe exports WAL membership.
    let membership = captured[opening.len()];
    assert_eq!(before.len(), 128);
    let lo = tree_prefix(index);
    let hi = tree_prefix(index + 1);
    let keys = cluster.keys(lo.clone(), hi.clone());
    let split = index_split(&lo, &keys);
    assert!(keys.iter().all(|k| owner(k) == 0));

    // Copy only the lower index nodes. The destination pauses with a
    // journaled row in the final copy, before ownership can be published.
    let nonce = cluster.begin_move(lo.clone(), split.clone(), 0, 1);
    cluster.wait_for_migration_pause("row-prepared");
    assert_eq!(cluster.outcome(nonce), 0);
    assert!(support::frozen(&lo, 0));
    cluster.peer.crash();
    cluster.restart_peer();
    cluster.finish_move(nonce);
    assert_recovered_routes(&mut cluster, table, index);
    assert_eq!(owner(&tree_prefix(table)), 0);
    for key in &keys {
        assert_eq!(owner(key), u32::from(key < &split));
    }
    assert_eq!(cluster.keys(lo, hi), keys);

    // The old WAL handle lost its remote connection membership at restart.
    for _ in 0..2 {
        let error = original
            .prepare("SELECT id FROM t INDEXED BY t_k ORDER BY k")
            .and_then(|mut statement| statement.step())
            .unwrap_err();
        let storage = original.last_storage_error().unwrap();
        assert_eq!(error.sqlite_result_code(), 5, "{error:?} {storage:?}");
        assert_eq!(storage.transaction_id(), Some(membership), "{storage:?}");
        assert_eq!(captures(), captured);
    }
    drop(original);
    let conn = db.connect().unwrap();
    compare_scans(&conn);
    assert_eq!(
        query(&conn, "SELECT id,k,v FROM t INDEXED BY t_k ORDER BY k"),
        before
    );
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster.peer.ok(
            json!({"command":"query","sql":"SELECT id,k,v FROM t INDEXED BY t_k ORDER BY k DESC"})
        )["rows"],
        json!(before.into_iter().rev().collect::<Vec<_>>())
    );

    // A fresh key on the opposite end of the index must be visible to
    // both processors and the old key must no longer conflict.
    conn.execute(
        "BEGIN; UPDATE t SET k='z',v=v+1 WHERE id=1; INSERT INTO t VALUES(129,'k001',1290); COMMIT",
    )
    .unwrap();
    let check = "SELECT id,v FROM t INDEXED BY t_k WHERE k IN ('k001','z') ORDER BY k";
    assert_eq!(
        cluster.peer.ok(json!({"command":"query","sql":check}))["rows"],
        json!([[129, 1290], [1, 11]])
    );
    drop(conn);
    let fresh = db.connect().unwrap();
    compare_scans(&fresh);
    assert_eq!(json!(query(&fresh, check)), json!([[129, 1290], [1, 11]]));
}

#[test]
fn sql_rows_indexes_and_catalog_commit_across_owners_and_split_index_scans() {
    let mut cluster = Cluster::new();
    let (db, conn, index) = seed(&cluster);
    let table = root(&conn, "t");
    cluster.peer.ok(json!({"command":"connect"}));
    let before = query(&conn, "SELECT id,k,v FROM t ORDER BY id");
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"SELECT id,k,v FROM t ORDER BY id"}))["rows"],
        json!(before)
    );
    cluster.move_range(tree_prefix(index), tree_prefix(index + 1), 0, 1);
    let keys = cluster.keys(tree_prefix(index), tree_prefix(index + 1));
    assert!(!keys.is_empty() && keys.iter().all(|k| owner(k) == 1));
    let table_keys = cluster.keys(tree_prefix(table), tree_prefix(table + 1));
    assert!(!table_keys.is_empty() && table_keys.iter().all(|k| owner(k) == 0));
    conn.execute("BEGIN; UPDATE t SET k='changed',v=901 WHERE id=1; DELETE FROM t WHERE id=2; INSERT INTO t VALUES(200,'k200',2000); CREATE TABLE marker(v); INSERT INTO marker VALUES('committed'); COMMIT").unwrap();
    compare_scans(&conn);
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"SELECT v FROM marker"}))["rows"],
        json!([["committed"]])
    );
    let committed = query(&conn, "SELECT id,k,v FROM t ORDER BY id");
    conn.execute("BEGIN; UPDATE t SET k='private',v=-1 WHERE id=1; CREATE TABLE discarded(v); INSERT INTO discarded VALUES(1); ROLLBACK").unwrap();
    assert_eq!(query(&conn, "SELECT id,k,v FROM t ORDER BY id"), committed);
    assert!(query(
        &conn,
        "SELECT name FROM sqlite_schema WHERE name='discarded'"
    )
    .is_empty());
    conn.execute("BEGIN; INSERT INTO marker VALUES('survives-abort')")
        .unwrap();
    let error = conn
        .execute("INSERT INTO t VALUES(300,'fresh',3000),(301,'k003',3010)")
        .unwrap_err();
    assert_eq!(error.sqlite_result_code(), 19);
    assert_eq!(error.sqlite_extended_result_code(), 2067);
    assert_eq!(error.to_string(), "UNIQUE constraint failed: t.k");
    conn.execute("COMMIT").unwrap();
    assert!(query(&conn, "SELECT id FROM t WHERE id>=300").is_empty());
    assert_eq!(
        query(&conn, "SELECT v FROM marker ORDER BY rowid"),
        vec![vec![json!("committed")], vec![json!("survives-abort")]]
    );
    compare_scans(&conn);
    // Split existing index nodes, so forward/reverse index traversal itself
    // reads both owners. The key layout is pinned by the logical storage crate.
    let keys = cluster.keys(tree_prefix(index), tree_prefix(index + 1));
    let split = index_split(&tree_prefix(index), &keys);
    cluster.move_range(tree_prefix(index), split.clone(), 1, 0);
    assert!(keys.iter().all(|k| owner(k) == u32::from(k >= &split)));
    compare_scans(&conn);
    assert_eq!(
        cluster.peer.ok(
            json!({"command":"query","sql":"SELECT id,k,v FROM t INDEXED BY t_k ORDER BY k DESC"})
        )["rows"],
        json!(query(&conn, "SELECT id,k,v FROM t ORDER BY k DESC"))
    );
    // Both processors keep their original idle WAL connections across moves.
    cluster
        .peer
        .ok(json!({"command":"execute","sql":"UPDATE t SET v=777 WHERE k='k003'"}));
    assert_eq!(
        query(&conn, "SELECT v FROM t WHERE id=3"),
        vec![vec![json!(777)]]
    );
    drop(conn);
    let reopened = db.connect().unwrap();
    compare_scans(&reopened);
}

#[test]
fn sql_writer_admitted_before_range_freeze_commits_rows_index_and_schema() {
    let mut cluster = Cluster::new();
    let (db, conn, index) = seed(&cluster);
    conn.execute("BEGIN; UPDATE t SET k='before-freeze',v=999 WHERE id=1; CREATE TABLE marker(v); INSERT INTO marker VALUES('joined')").unwrap();
    let lo = tree_prefix(index);
    let hi = tree_prefix(index + 1);
    let nonce = cluster.begin_move(lo.clone(), hi, 0, 1);
    wait(|| support::frozen(&lo, 0));
    assert_eq!(cluster.outcome(nonce), 0);
    conn.execute("COMMIT").unwrap();
    cluster.finish_move(nonce);
    assert_eq!(owner(&lo), 1);
    compare_scans(&conn);
    assert_eq!(
        query(&conn, "SELECT id,v FROM t WHERE k='before-freeze'"),
        vec![vec![json!(1), json!(999)]]
    );
    assert_eq!(
        query(&conn, "SELECT v FROM marker"),
        vec![vec![json!("joined")]]
    );
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"SELECT id,v FROM t WHERE k='before-freeze'"}))
            ["rows"],
        json!([[1, 999]])
    );
    drop(conn);
    compare_scans(&db.connect().unwrap());
}

fn start_index_scan(conn: &Connection) -> turso_core::Statement {
    conn.execute("BEGIN; INSERT INTO t VALUES(129,'first',999); CREATE TABLE marker(n); INSERT INTO marker VALUES(7)").unwrap();
    let mut scan = conn
        .prepare("SELECT id FROM t INDEXED BY t_k ORDER BY k")
        .unwrap();
    assert!(matches!(scan.step().unwrap(), StepResult::Row));
    assert_eq!(scan.row().unwrap().get::<i64>(0).unwrap(), 129);
    scan
}

fn finish_index_scan(mut scan: turso_core::Statement) {
    for expected in 1..=128 {
        assert!(matches!(scan.step().unwrap(), StepResult::Row));
        assert_eq!(scan.row().unwrap().get::<i64>(0).unwrap(), expected);
    }
    assert!(matches!(scan.step().unwrap(), StepResult::Done));
    drop(scan);
}

fn change_index_membership(commit: bool) {
    let mut cluster = Cluster::replicated();
    let (db, conn, index) = seed(&cluster);
    let table = root(&conn, "t");
    cluster.move_range(tree_prefix(index), tree_prefix(index + 1), 0, 1);
    assert_eq!(owner(&tree_prefix(table)), 0);
    assert_eq!(owner(&tree_prefix(index)), 1);

    let scan = start_index_scan(&conn);
    // Change the remote participant's quorum while its index cursor
    // and the coordinator's table and catalog writes are still private.
    let mut voter = cluster.promote_index_replica();
    finish_index_scan(scan);
    conn.execute(if commit { "COMMIT" } else { "ROLLBACK" })
        .unwrap();
    drop(conn);

    let conn = db.connect().unwrap();
    compare_scans(&conn);
    let find = "SELECT id,v FROM t INDEXED BY t_k WHERE k='first'";
    let expected = if commit {
        json!([[129, 999]])
    } else {
        json!([])
    };
    assert_eq!(json!(query(&conn, find)), expected);
    if commit {
        assert_eq!(query(&conn, "SELECT n FROM marker"), vec![vec![json!(7)]]);
    } else {
        assert!(query(&conn, "SELECT 1 FROM sqlite_schema WHERE name='marker'").is_empty());
    }
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster.peer.ok(json!({"command":"query","sql":find}))["rows"],
        expected
    );

    // Require a new distributed commit, including after a rollback.
    conn.execute("INSERT INTO t VALUES(130,'later',1000)")
        .unwrap();
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"SELECT id FROM t INDEXED BY t_k WHERE k='later'"}))
            ["rows"],
        json!([[130]])
    );
    cluster.verify_index_replica(&mut voter);
}

#[test]
fn sql_remote_index_promotion_during_scan_preserves_commit() {
    change_index_membership(true);
}

#[test]
fn sql_remote_index_promotion_during_scan_preserves_rollback() {
    change_index_membership(false);
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_lost_commit_survives_index_leader_loss_with_pending_promotion() {
    let mut cluster = Cluster::replicated();
    let (db, conn, index) = seed(&cluster);
    let table = root(&conn, "t");
    cluster.move_range(tree_prefix(index), tree_prefix(index + 1), 0, 1);
    assert_eq!(owner(&tree_prefix(table)), 0);
    assert_eq!(owner(&tree_prefix(index)), 1);
    let mut followers = [
        cluster.promote_index_replica(),
        cluster.promote_index_replica(),
    ];
    let scan = start_index_scan(&conn);
    let status = || json!({"command":"replica_status"});
    let (mut fourth, (original, elected)) = cluster.promote_index_with(|first| {
        // The manager has accepted promotion, but voter 4 is still offline.
        let before = first.ok(status());
        assert_eq!(before["leader"], 1);
        assert_eq!(before["voters"], json!([1, 2, 3]));
        assert_eq!(before["learners"], json!([4]));
        finish_index_scan(scan);
        mako_kv::runtime::drop_next_commit_reply();
        conn.execute("COMMIT").unwrap_err();
        let error = conn.last_storage_error().unwrap();
        assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
        let id = error.transaction_id().unwrap();
        first.crash();

        let mut elected = None;
        wait(|| {
            for (i, peer) in followers.iter_mut().enumerate() {
                let current = peer.ok(status());
                if current["serving"] == true {
                    assert_eq!(current["leader"], i + 2);
                    assert!(current["term"].as_u64().unwrap() > before["term"].as_u64().unwrap());
                    assert_eq!(current["membership"], before["membership"]);
                    assert_eq!(current["voters"], before["voters"]);
                    assert_eq!(current["learners"], before["learners"]);
                    elected = Some(i);
                    return true;
                }
            }
            false
        });
        assert_eq!(db.resolve(id).unwrap(), mako_kv::Outcome::Commit);
        (id, elected.unwrap())
    });

    assert_eq!(db.resolve(original).unwrap(), mako_kv::Outcome::Commit);
    conn.execute("INSERT INTO t VALUES(130,'replay',0)")
        .unwrap_err();
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(original)
    );
    let fresh = db.connect().unwrap();
    compare_scans(&fresh);
    let find = "SELECT id,v FROM t INDEXED BY t_k WHERE k='first'";
    assert_eq!(json!(query(&fresh, find)), json!([[129, 999]]));
    assert_eq!(json!(query(&fresh, "SELECT n FROM marker")), json!([[7]]));
    fresh
        .execute("INSERT INTO t VALUES(130,'later',1000)")
        .unwrap();
    let leader = &mut followers[elected];
    // Resolution belongs to owner 0. Owner 1 can verify the participant
    // record for that same transaction but cannot resolve it as coordinator.
    let refused = leader.call(json!({"command":"resolve","id":original}));
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["kind"], "InvalidArgument");
    let lookup = json!({"command":"participant","id":original});
    let saved = leader.ok(lookup.clone());
    assert_eq!(saved["id"], json!(original));
    assert_eq!(saved["outcome"], "Commit");
    leader.ok(json!({"command":"connect"}));
    assert_eq!(
        leader.ok(json!({"command":"query","sql":find}))["rows"],
        json!([[129, 999]])
    );
    assert_eq!(
        leader.ok(json!({"command":"query","sql":"SELECT n FROM marker"}))["rows"],
        json!([[7]])
    );
    assert_eq!(
        leader
            .ok(json!({"command":"query","sql":"SELECT id FROM t INDEXED BY t_k WHERE k='later'"}))
            ["rows"],
        json!([[130]])
    );
    let after = leader.ok(status());
    assert_eq!(after["voters"], json!([1, 2, 3, 4]));
    assert_eq!(after["learners"], json!([]));
    let target = after["commit"].as_u64().unwrap();
    assert!(target > after["membership"].as_u64().unwrap());
    wait(|| {
        let caught_up = fourth.ok(status());
        if caught_up["applied"].as_u64().unwrap() < target {
            return false;
        }
        assert_eq!(caught_up["membership"], after["membership"]);
        assert_eq!(caught_up["voters"], after["voters"]);
        true
    });
    // Applying the committed prefix does not authorize a follower to
    // serve journal reads, even for a transaction known to be complete.
    let denied = fourth.call(lookup);
    assert_eq!(denied["ok"], false);
    assert_eq!(denied["kind"], "TryAgain");
    assert!(denied["error"]
        .as_str()
        .unwrap()
        .contains("replica is not leader"));
    assert!(denied["outcome"].is_null());
    assert_eq!(db.resolve(original).unwrap(), mako_kv::Outcome::Commit);
}

#[test]
fn sql_retained_index_reader_drains_before_migration_finishes() {
    let mut cluster = Cluster::new();
    let (_db, conn, index) = seed(&cluster);
    let mut reader = conn
        .prepare("SELECT id FROM t INDEXED BY t_k ORDER BY k")
        .unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 1);
    let lo = tree_prefix(index);
    let nonce = cluster.begin_move(lo.clone(), tree_prefix(index + 1), 0, 1);
    wait(|| support::frozen(&lo, 0));
    assert_eq!(cluster.outcome(nonce), 0);
    for expected in 2..=128 {
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), expected);
    }
    assert!(matches!(reader.step().unwrap(), StepResult::Done));
    drop(reader);
    cluster.finish_move(nonce);
    assert_eq!(owner(&lo), 1);
    compare_scans(&conn);
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_multi_owner_lost_commit_resolves_once_and_keeps_connection_fenced() {
    let mut cluster = Cluster::new();
    let (db, conn, index) = seed(&cluster);
    cluster.move_range(tree_prefix(index), tree_prefix(index + 1), 0, 1);
    conn.execute("BEGIN; UPDATE t SET k='resolved',v=888 WHERE id=1; CREATE TABLE marker(v); INSERT INTO marker VALUES('once')").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    conn.execute("COMMIT").unwrap_err();
    let id = conn.last_storage_error().unwrap().transaction_id().unwrap();
    assert_eq!(db.resolve(id).unwrap(), mako_kv::Outcome::Commit);
    assert_eq!(db.resolve(id).unwrap(), mako_kv::Outcome::Commit);
    for _ in 0..2 {
        conn.execute("SELECT 1 FROM t").unwrap_err();
        assert_eq!(
            conn.last_storage_error().unwrap().transaction_id(),
            Some(id)
        );
    }
    let fresh = db.connect().unwrap();
    compare_scans(&fresh);
    assert_eq!(
        query(&fresh, "SELECT id,v FROM t WHERE k='resolved'"),
        vec![vec![json!(1), json!(888)]]
    );
    assert_eq!(
        query(&fresh, "SELECT v FROM marker"),
        vec![vec![json!("once")]]
    );
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"SELECT v FROM marker"}))["rows"],
        json!([["once"]])
    );
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_saved_commit_finishes_after_coordinator_dies_with_a_prepared_participant() {
    let mut cluster = Cluster::new();
    cluster
        .database()
        .initialize_with_policy(mako_sql::JournalPolicy::Rollback)
        .unwrap();
    let (db, seed_connection, index) = seed(&cluster);
    assert_eq!(
        query(&seed_connection, "PRAGMA journal_mode"),
        vec![vec![json!("delete")]]
    );
    let table = root(&seed_connection, "t");
    drop(seed_connection);
    cluster.move_range(tree_prefix(index), tree_prefix(index + 1), 0, 1);
    let index_keys = cluster.keys(tree_prefix(index), tree_prefix(index + 1));
    let table_keys = cluster.keys(tree_prefix(table), tree_prefix(table + 1));
    assert!(!index_keys.is_empty() && index_keys.iter().all(|k| owner(k) == 1));
    assert!(!table_keys.is_empty() && table_keys.iter().all(|k| owner(k) == 0));
    cluster.peer.ok(json!({"command":"connect"}));
    cluster.peer.ok(json!({"command":"execute","sql":"BEGIN; UPDATE t SET k='recovered',v=v+1 WHERE id=1; CREATE TABLE marker(v); INSERT INTO marker VALUES('once'); PRAGMA schema_version=0"}));
    let paused = cluster
        .peer
        .ok(json!({"command":"commit_after_owner","owner":0}));
    let id: mako_kv::TransactionId = serde_json::from_value(paused["id"].clone()).unwrap();
    assert_eq!(id.coordinator, 1);
    assert_eq!(paused["decision"], "Commit");
    assert_eq!(paused["members"], json!([0, 1]));
    assert_eq!(paused["prepared"], true);
    assert!(paused["participant_outcome"].is_null());
    let installed = cluster.backend.test_transaction_entry(id).unwrap().unwrap();
    assert_eq!(
        installed.participant.unwrap().outcome,
        Some(mako_kv::Outcome::Commit)
    );
    cluster.peer.crash();

    let mut observed = Vec::new();
    let (error, storage) = match db.connect() {
        Err(error) => (error.sql, error.storage),
        Ok(unavailable) => {
            let error = match unavailable.prepare("SELECT id,k,v FROM t ORDER BY id") {
                Err(error) => error,
                Ok(mut statement) => statement
                    .run_with_row_callback(|row| {
                        observed.push(row.get::<i64>(0)?);
                        Ok(())
                    })
                    .unwrap_err(),
            };
            (error, unavailable.last_storage_error())
        }
    };
    assert!(
        observed.is_empty(),
        "returned partial SQL rows before failure: {observed:?}; {error}"
    );
    eprintln!("SQL read while coordinator is down: {error}; storage={storage:?}");
    let uncertain = storage
        .filter(|e| e.kind() == mako_kv::ErrorKind::UnknownCommit)
        .map(|e| {
            e.transaction_id()
                .expect("uncertain capture keeps its original identity")
        });
    cluster.restart_peer();
    if let Some(id) = uncertain {
        assert_eq!(db.resolve(id).unwrap(), mako_kv::Outcome::Abort);
    }
    for _ in 0..2 {
        cluster.peer.resolve(id, mako_kv::Outcome::Commit);
    }
    assert_recovered_routes(&mut cluster, table, index);
    cluster.peer.ok(json!({"command":"connect"}));
    let fresh = db.connect().unwrap();
    assert_eq!(
        query(&fresh, "SELECT id,v FROM t WHERE k='recovered'"),
        vec![vec![json!(1), json!(11)]]
    );
    assert_eq!(
        query(&fresh, "SELECT v FROM marker"),
        vec![vec![json!("once")]]
    );
    assert_eq!(query(&fresh, "PRAGMA schema_version"), vec![vec![json!(0)]]);
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"PRAGMA schema_version"}))["rows"],
        json!([[0]])
    );
    compare_scans(&fresh);
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"SELECT id,v FROM t WHERE k='recovered'"}))["rows"],
        json!([[1, 11]])
    );
    fresh.execute("UPDATE t SET v=v+1 WHERE id=1").unwrap();
    cluster.peer.resolve(id, mako_kv::Outcome::Commit);
    assert_eq!(
        query(&fresh, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(12)]]
    );
}

#[cfg(feature = "test-hooks")]
fn split_index_cluster() -> (Cluster, Database, u64, u64) {
    let mut cluster = Cluster::new();
    // Rollback mode keeps the observed writer ID independent of WAL membership.
    cluster
        .database()
        .initialize_with_policy(mako_sql::JournalPolicy::Rollback)
        .unwrap();
    let (db, seed_connection, index) = seed(&cluster);
    let table = root(&seed_connection, "t");
    drop(seed_connection);
    cluster.move_range(tree_prefix(index), tree_prefix(index + 1), 0, 1);
    assert_eq!(owner(&tree_prefix(table)), 0);
    assert_eq!(owner(&tree_prefix(index)), 1);

    (cluster, db, table, index)
}

#[cfg(feature = "test-hooks")]
fn resolve_original(db: &Database, id: mako_kv::TransactionId, expected: mako_kv::Outcome) {
    use mako_kv::ErrorKind;
    // The coordinator's recovery worker may already be resolving this lane.
    // Only the original coordinator can resolve the ID. Never resubmit SQL.
    wait(|| match db.resolve(id) {
        Ok(outcome) => {
            assert_eq!(outcome, expected);
            true
        }
        Err(error) => {
            assert!(
                matches!(
                    error.kind(),
                    ErrorKind::Busy | ErrorKind::TryAgain | ErrorKind::UnknownCommit
                ),
                "{error}"
            );
            if error.kind() == ErrorKind::UnknownCommit || error.transaction_id().is_some() {
                assert_eq!(error.transaction_id(), Some(id));
            }
            false
        }
    });
}

#[cfg(feature = "test-hooks")]
#[path = "support/interrupt_index.rs"]
mod interrupt_index;

#[test]
#[cfg(feature = "test-hooks")]
fn sql_interrupt_index_reader_and_returning_writer_across_owners() {
    let (mut cluster, db, _, _) = split_index_cluster();
    let conn = db.connect().unwrap();
    interrupt_index::interrupt_index_operations(&conn);
    compare_scans(&conn);
    let expected = json!([[1, 11], [2, 20], [3, 30], [129, 1290]]);
    assert_eq!(json!(query(&conn, interrupt_index::CHECK)), expected);
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":interrupt_index::CHECK}))["rows"],
        expected
    );
    assert_eq!(
        cluster.peer.ok(
            json!({"command":"query","sql":"SELECT name FROM sqlite_schema WHERE name='discarded'"})
        )["rows"],
        json!([])
    );
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_index_cursor_reports_owner_loss_before_end_of_scan() {
    use mako_kv::{ErrorKind, Outcome};
    let (mut cluster, db, table, index) = split_index_cluster();
    let (observed, captures) = cluster.observed_history();
    let conn = observed.connect().unwrap();
    let scan = "SELECT id,k FROM t INDEXED BY t_k ORDER BY k";
    let mut reader = conn.prepare(scan).unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 1);
    assert_eq!(reader.row().unwrap().get::<String>(1).unwrap(), "k001");
    let before = captures();
    let id = *before.last().unwrap();
    cluster.peer.crash();

    // Buffered rows may precede the failure. They must remain an exact
    // prefix of the original result. No short scan may report success.
    let mut count = 1;
    let error = loop {
        match reader.step() {
            Ok(StepResult::Row) => {
                count += 1;
                assert!(count <= 128);
                let row = reader.row().unwrap();
                assert_eq!(row.get::<i64>(0).unwrap(), count);
                assert_eq!(row.get::<String>(1).unwrap(), format!("k{count:03}"));
            }
            Err(error) => break error,
            other => panic!("unexpected scan result after {count} rows: {other:?}"),
        }
    };
    assert!(
        count < 128,
        "fixture must force a remote read during traversal"
    );
    let storage = conn.last_storage_error().unwrap();
    assert_eq!(error.sqlite_result_code(), 10, "{error:?} {storage:?}");
    assert_eq!(
        storage.kind(),
        ErrorKind::UnknownCommit,
        "{error:?} {storage:?}"
    );
    assert_eq!(storage.transaction_id(), Some(id));
    assert_eq!(captures(), before);
    drop(reader);

    cluster.restart_peer();
    resolve_original(&db, id, Outcome::Abort);
    let peer = cluster.peer.ok(json!({"command":"participant","id":id}));
    assert_eq!(peer["id"], json!(id));
    assert_eq!(peer["prepared"], false);
    assert_eq!(peer["outcome"], "Abort");
    assert_recovered_routes(&mut cluster, table, index);
    conn.execute("SELECT 1").unwrap_err();
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(captures(), before);
    drop(conn);

    let fresh = db.connect().unwrap();
    let rows = query(&fresh, scan);
    let expected: Vec<_> = (1..=128)
        .map(|i| vec![json!(i), json!(format!("k{i:03}"))])
        .collect();
    assert_eq!(rows, expected);
    compare_scans(&fresh);
    fresh
        .execute("UPDATE t SET k='after',v=11 WHERE id=1")
        .unwrap();
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster.peer.ok(
            json!({"command":"query","sql":"SELECT id,v FROM t INDEXED BY t_k WHERE k='after'"})
        )["rows"],
        json!([[1, 11]])
    );
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_index_owner_lost_before_commit_leaves_no_partial_changes() {
    use mako_kv::{ErrorKind, Outcome};
    let (mut cluster, db, table, index) = split_index_cluster();
    let (writer_db, last_id) = cluster.observed_database();
    let writer = writer_db.connect().unwrap();
    writer.execute("BEGIN EXCLUSIVE; UPDATE t SET k='never', v=v+1 WHERE id=1; CREATE TABLE discarded(v); INSERT INTO discarded VALUES('never')").unwrap();
    let id = last_id();
    assert_eq!(id.coordinator, 0);
    assert!(cluster
        .backend
        .test_transaction_entry(id)
        .unwrap()
        .is_none());
    cluster.peer.crash();
    let sql = writer.execute("COMMIT").unwrap_err();
    let error = writer.last_storage_error().unwrap();
    assert_eq!(sql.sqlite_result_code(), 10);
    let mako_sql::LimboError::LogicalCleanupFailure { operation, cleanup } = sql else {
        panic!("expected I/O and cleanup failures, got {sql:?}");
    };
    assert!(operation.to_string().contains("IOError"), "{operation}");
    assert!(cleanup.to_string().contains("UnknownCommit"), "{cleanup}");
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    // The failed attempt could not establish ordinary rollback with the
    // missing owner. Only the saved abort can authorize lane reuse.
    let saved = cluster.backend.test_transaction_entry(id).unwrap().unwrap();
    assert_eq!(saved.decision, Some(Outcome::Abort));
    assert!(saved.transaction.members.iter().any(|m| m.owner == 1));
    writer.execute("SELECT 1").unwrap_err();
    assert_eq!(last_id(), id);
    cluster.restart_peer();
    resolve_original(&db, id, Outcome::Abort);
    let peer = cluster.peer.ok(json!({"command":"participant","id":id}));
    assert_eq!(peer["id"], json!(id));
    assert_eq!(peer["prepared"], false);
    assert_eq!(peer["outcome"], "Abort");
    writer.execute("SELECT 1").unwrap_err();
    assert_eq!(
        writer.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(last_id(), id);
    drop(writer);
    assert_recovered_routes(&mut cluster, table, index);
    let fresh = db.connect().unwrap();
    compare_scans(&fresh);
    assert_eq!(
        query(&fresh, "SELECT id,v FROM t WHERE k='k001'"),
        vec![vec![json!(1), json!(10)]]
    );
    assert!(query(&fresh, "SELECT id FROM t WHERE k='never'").is_empty());
    assert!(query(
        &fresh,
        "SELECT name FROM sqlite_schema WHERE name='discarded'"
    )
    .is_empty());
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster.peer.ok(
            json!({"command":"query","sql":"SELECT id,v FROM t INDEXED BY t_k WHERE k='k001'"})
        )["rows"],
        json!([[1, 10]])
    );
    fresh
        .execute("BEGIN EXCLUSIVE; UPDATE t SET k='later',v=v+2 WHERE id=1; COMMIT")
        .unwrap();
    resolve_original(&db, id, Outcome::Abort);
    assert_eq!(
        query(&fresh, "SELECT id,v FROM t WHERE k='later'"),
        vec![vec![json!(1), json!(12)]]
    );
    compare_scans(&fresh);
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_index_participant_crash_before_prepare_aborts_all_changes() {
    use mako_kv::{ErrorKind, Outcome};
    let (mut cluster, db, table, index) = split_index_cluster();
    let (writer_db, last_id) = cluster.observed_database();
    let writer = writer_db.connect().unwrap();
    writer.execute("BEGIN EXCLUSIVE; UPDATE t SET k='unprepared', v=v+1 WHERE id=1; CREATE TABLE discarded(v); INSERT INTO discarded VALUES('never')").unwrap();
    let id = last_id();
    assert_eq!(id.coordinator, 0);
    let pause = mako_runtime::client::completion_pause::before_prepare(id).unwrap();
    let commit = std::thread::spawn(move || {
        let result = writer.execute("COMMIT");
        (result, writer)
    });
    pause.wait(std::time::Duration::from_secs(10)).unwrap();
    let registered = cluster.backend.test_transaction_entry(id).unwrap().unwrap();
    assert!(registered.begun);
    assert!(registered.decision.is_none());
    assert!(registered.participant.is_none());
    assert_eq!(
        registered
            .transaction
            .members
            .iter()
            .map(|m| m.owner)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    cluster.peer.crash();
    pause.resume();
    let (result, writer) = commit.join().unwrap();
    result.unwrap_err();
    let error = writer.last_storage_error().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit, "{error}");
    assert_eq!(error.transaction_id(), Some(id));
    cluster.restart_peer();
    resolve_original(&db, id, Outcome::Abort);
    let saved = cluster.backend.test_transaction_entry(id).unwrap().unwrap();
    assert_eq!(saved.decision, Some(Outcome::Abort));
    let peer = cluster.peer.ok(json!({"command":"participant","id":id}));
    assert_eq!(peer["id"], json!(id));
    assert_eq!(peer["prepared"], false);
    assert_eq!(peer["outcome"], "Abort");
    writer.execute("SELECT 1").unwrap_err();
    assert_eq!(last_id(), id);
    assert_eq!(
        writer.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    drop(writer);

    assert_recovered_routes(&mut cluster, table, index);
    let fresh = db.connect().unwrap();
    compare_scans(&fresh);
    assert_eq!(
        query(&fresh, "SELECT id,v FROM t WHERE k='k001'"),
        vec![vec![json!(1), json!(10)]]
    );
    assert!(query(&fresh, "SELECT id FROM t WHERE k='unprepared'").is_empty());
    assert!(query(
        &fresh,
        "SELECT name FROM sqlite_schema WHERE name='discarded'"
    )
    .is_empty());
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster.peer.ok(
            json!({"command":"query","sql":"SELECT id,v FROM t INDEXED BY t_k WHERE k='k001'"})
        )["rows"],
        json!([[1, 10]])
    );
    fresh
        .execute("UPDATE t SET k='next',v=v+2 WHERE id=1")
        .unwrap();
    resolve_original(&db, id, Outcome::Abort);
    assert_eq!(
        query(&fresh, "SELECT id,v FROM t WHERE k='next'"),
        vec![vec![json!(1), json!(12)]]
    );
    compare_scans(&fresh);
}

#[cfg(feature = "test-hooks")]
#[path = "support/buffered_commit.rs"]
mod buffered_commit;

#[test]
#[cfg(feature = "test-hooks")]
fn sql_buffered_writers_recover_after_index_owner_loses_commit_delivery() {
    recover_buffered_writers(mako_kv::Outcome::Commit);
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_buffered_writers_abort_after_index_owner_crashes_before_prepare() {
    recover_buffered_writers(mako_kv::Outcome::Abort);
}

#[cfg(feature = "test-hooks")]
fn recover_buffered_writers(outcome: mako_kv::Outcome) {
    use mako_kv::{ErrorKind, Outcome};
    use mako_runtime::client::completion_pause;

    let (mut cluster, db, table, index) = split_index_cluster();
    let (writer_db, last_id) = cluster.observed_database();
    let writer = writer_db.connect().unwrap();
    let mut last = buffered_commit::stage(&writer, true);
    let id = last_id();
    assert_eq!(id.coordinator, 0);
    let pause = match outcome {
        Outcome::Commit => completion_pause::arm(id, 0),
        Outcome::Abort => completion_pause::before_prepare(id),
    }
    .unwrap();
    std::thread::scope(|scope| {
        let peer = &mut cluster.peer;
        let backend = &cluster.backend;
        scope.spawn(move || {
            pause.wait(std::time::Duration::from_secs(10)).unwrap();
            let saved = backend.test_transaction_entry(id).unwrap().unwrap();
            assert!(saved.begun);
            assert_eq!(
                saved
                    .transaction
                    .members
                    .iter()
                    .map(|m| m.owner)
                    .collect::<Vec<_>>(),
                [0, 1]
            );
            match outcome {
                Outcome::Commit => {
                    assert_eq!(saved.decision, Some(Outcome::Commit));
                    assert_eq!(saved.participant.unwrap().outcome, Some(Outcome::Commit));
                    let remote = peer.ok(json!({"command":"participant","id":id}));
                    assert_eq!(remote["prepared"], true);
                    assert!(remote["outcome"].is_null());
                }
                Outcome::Abort => {
                    assert!(saved.decision.is_none());
                    assert!(saved.participant.is_none());
                }
            }
            peer.crash();
            pause.resume();
        });
        last.step().unwrap_err();
    });
    let error = writer.last_storage_error().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    drop(last);
    cluster.restart_peer();
    resolve_original(&db, id, outcome);
    resolve_original(&db, id, outcome);
    let installed = cluster.backend.test_transaction_entry(id).unwrap().unwrap();
    assert_eq!(installed.decision, Some(outcome));
    let remote = cluster.peer.ok(json!({"command":"participant","id":id}));
    assert_eq!(remote["id"], json!(id));
    assert_eq!(remote["outcome"], json!(outcome));
    if outcome == Outcome::Abort {
        assert_eq!(remote["prepared"], false);
    }
    assert_recovered_routes(&mut cluster, table, index);
    writer.execute("SELECT 1").unwrap_err();
    assert_eq!(last_id(), id);
    assert_eq!(
        writer.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    let fresh = db.connect().unwrap();
    compare_scans(&fresh);
    let (expected, keys, later) = match outcome {
        Outcome::Commit => (
            json!([[1, 11], [2, 22]]),
            json!([[1, "first"], [2, "second"]]),
            json!([[1, 12], [2, 22]]),
        ),
        Outcome::Abort => (
            json!([[1, 10], [2, 20]]),
            json!([[1, "k001"], [2, "k002"]]),
            json!([[1, 11], [2, 20]]),
        ),
    };
    let names = "SELECT id,k FROM t INDEXED BY t_k WHERE id<=2 ORDER BY id";
    cluster.peer.ok(json!({"command":"connect"}));
    for (sql, rows) in [(buffered_commit::CHECK, expected), (names, keys)] {
        assert_eq!(json!(query(&fresh, sql)), rows);
        let result = cluster.peer.ok(json!({"command":"query","sql":sql}));
        assert_eq!(result["rows"], rows);
    }
    // Reuse the key from the aborted statement and ensure resolving the old
    // transaction again cannot overwrite this later change.
    fresh
        .execute("UPDATE t SET k='discarded',v=v+1 WHERE id=1")
        .unwrap();
    resolve_original(&db, id, outcome);
    assert_eq!(json!(query(&fresh, buffered_commit::CHECK)), later);
    let result = cluster
        .peer
        .ok(json!({"command":"query","sql":buffered_commit::CHECK}));
    assert_eq!(result["rows"], later);
    compare_scans(&fresh);
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_prepared_index_participant_recovers_after_losing_commit_delivery() {
    use mako_kv::{ErrorKind, Outcome};
    let (mut cluster, db, table, index) = split_index_cluster();
    let (writer_db, last_id) = cluster.observed_database();
    let writer = writer_db.connect().unwrap();
    writer.execute("BEGIN; UPDATE t SET k='delivered', v=v+1 WHERE id=1; CREATE TABLE marker(v); INSERT INTO marker VALUES('once')").unwrap();
    let id = last_id();
    assert_eq!(id.coordinator, 0);
    let pause = mako_runtime::client::completion_pause::arm(id, 0).unwrap();
    let commit = std::thread::spawn(move || {
        let result = writer.execute("COMMIT");
        (result, writer)
    });
    pause.wait(std::time::Duration::from_secs(10)).unwrap();
    let installed = cluster.backend.test_transaction_entry(id).unwrap().unwrap();
    assert_eq!(installed.decision, Some(Outcome::Commit));
    assert_eq!(
        installed.participant.unwrap().outcome,
        Some(Outcome::Commit)
    );
    assert_eq!(
        installed
            .transaction
            .members
            .iter()
            .map(|m| m.owner)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    let peer = cluster.peer.ok(json!({"command":"participant","id":id}));
    assert_eq!(peer["id"], json!(id));
    assert_eq!(peer["prepared"], true);
    assert!(peer["outcome"].is_null());
    cluster.peer.crash();
    pause.resume();

    let (result, writer) = commit.join().unwrap();
    result.unwrap_err();
    let error = writer.last_storage_error().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    eprintln!("prepared participant lost delivery of {id:?}: {error}");
    writer.execute("SELECT 1").unwrap_err();
    assert_eq!(last_id(), id);

    cluster.restart_peer();
    resolve_original(&db, id, Outcome::Commit);
    resolve_original(&db, id, Outcome::Commit);
    let peer = cluster.peer.ok(json!({"command":"participant","id":id}));
    assert_eq!(peer["id"], json!(id));
    assert_eq!(peer["outcome"], "Commit");
    assert_recovered_routes(&mut cluster, table, index);
    writer.execute("SELECT 1").unwrap_err();
    assert_eq!(
        writer.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(last_id(), id);
    drop(writer);

    let fresh = db.connect().unwrap();
    compare_scans(&fresh);
    assert_eq!(
        query(&fresh, "SELECT id,v FROM t WHERE k='delivered'"),
        vec![vec![json!(1), json!(11)]]
    );
    assert_eq!(
        query(&fresh, "SELECT v FROM marker"),
        vec![vec![json!("once")]]
    );
    cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(
        cluster.peer.ok(
            json!({"command":"query","sql":"SELECT id,v FROM t INDEXED BY t_k WHERE k='delivered'"})
        )["rows"],
        json!([[1, 11]])
    );
    fresh.execute("UPDATE t SET v=v+1 WHERE id=1").unwrap();
    resolve_original(&db, id, Outcome::Commit);
    assert_eq!(
        query(&fresh, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(12)]]
    );
    assert_eq!(
        query(&fresh, "SELECT count(*) FROM marker"),
        vec![vec![json!(1)]]
    );
}

#[cfg(feature = "test-hooks")]
fn assert_recovered_routes(cluster: &mut Cluster, table: u64, index: u64) {
    for key in [tree_prefix(table), tree_prefix(index)] {
        let local = mako_sharding::runtime::runtime().route(1, &key).unwrap();
        let peer = cluster.peer.ok(json!({"command":"route","key":key}));
        assert_eq!(peer["owner"], local.grant.owner, "{peer}");
        assert_eq!(peer["ownership"], local.grant.ownership_version, "{peer}");
        assert_eq!(peer["snapshot"], local.snapshot_version, "{peer}");
        assert_eq!(
            peer["admitted_owner"], peer["owner"],
            "recovered admission uses current routes: {peer}"
        );
        assert_eq!(peer["admitted_ownership"], peer["ownership"], "{peer}");
        assert_eq!(peer["admitted_snapshot"], peer["snapshot"], "{peer}");
    }
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_restarted_processor_uses_recovered_routes_for_index_reads() {
    let mut cluster = Cluster::new();
    let (db, conn, index) = seed(&cluster);
    let table = root(&conn, "t");
    cluster.move_range(tree_prefix(index), tree_prefix(index + 1), 0, 1);
    let expected = query(&conn, "SELECT id,k,v FROM t INDEXED BY t_k ORDER BY k");
    drop(conn);
    cluster.peer.crash();
    cluster.restart_peer();
    assert_recovered_routes(&mut cluster, table, index);
    let opening = cluster.peer.call(json!({"command":"connect"}));
    let uncertain_open = if opening["ok"] == true {
        None
    } else {
        // Opening now certifies page-size metadata before returning a SQL
        // connection. A stale peer transport can lose that read's completion
        // just as it can lose the later schema probe's completion below.
        Some(resolve_failed_open(&mut cluster, &opening))
    };
    let sql = "SELECT id,k,v FROM t INDEXED BY t_k ORDER BY k";
    let first = cluster
        .peer
        .call(json!({"command":"query_result","sql":sql}));
    let rows = if first["ok"] == true {
        first["rows"].clone()
    } else {
        // A surviving participant can still cache an RPC connection to the
        // killed coordinator. Its first decision lookup then loses transport
        // during schema-read completion. Resolve that original attempt before
        // a fresh connection reads SQL; never replay a write body.
        assert_eq!(first["storage"], "UnknownCommit", "{first}");
        assert_eq!(first["rows_before_error"], json!([]), "{first}");
        let id: mako_kv::TransactionId = serde_json::from_value(first["id"].clone()).unwrap();
        for _ in 0..2 {
            cluster.peer.resolve(id, mako_kv::Outcome::Commit);
        }
        let fenced = cluster
            .peer
            .call(json!({"command":"query_result","sql":sql}));
        assert_eq!(fenced["ok"], false, "{fenced}");
        assert_eq!(fenced["rows_before_error"], json!([]), "{fenced}");
        assert_eq!(fenced["id"], first["id"], "{fenced}");
        assert_eq!(fenced["captures"], first["captures"], "{fenced}");
        cluster.peer.ok(json!({"command":"close"}));
        cluster.peer.ok(json!({"command":"connect"}));
        cluster.peer.ok(json!({"command":"query","sql":sql}))["rows"].clone()
    };
    assert_eq!(rows, json!(expected));
    cluster
        .peer
        .ok(json!({"command":"execute","sql":"UPDATE t SET v=v+1 WHERE k='k001'"}));
    let fresh = db.connect().unwrap();
    assert_eq!(
        query(&fresh, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
    compare_scans(&fresh);
    if let Some(id) = uncertain_open {
        cluster.peer.resolve(id, mako_kv::Outcome::Commit);
    }
}

#[cfg(feature = "test-hooks")]
fn resolve_failed_open(
    cluster: &mut Cluster,
    opening: &serde_json::Value,
) -> mako_kv::TransactionId {
    assert_eq!(opening["ok"], false, "{opening}");
    assert_eq!(opening["storage"], "UnknownCommit", "{opening}");
    assert_eq!(opening["connected"], false, "{opening}");
    assert_eq!(opening["rows_before_error"], json!([]), "{opening}");
    let id: mako_kv::TransactionId = serde_json::from_value(opening["id"].clone()).unwrap();
    assert_eq!(
        opening["captured_ids"].as_array().unwrap().last(),
        Some(&opening["id"])
    );
    for _ in 0..2 {
        cluster.peer.resolve(id, mako_kv::Outcome::Commit);
    }
    let state = cluster.peer.ok(json!({"command":"connection_state"}));
    assert_eq!(state["connected"], false, "{state}");
    assert_eq!(state["captured_ids"], opening["captured_ids"], "{state}");
    assert_eq!(state["captures"], opening["captures"], "{state}");
    let reopened = cluster.peer.ok(json!({"command":"connect"}));
    assert_eq!(reopened["connected"], true, "{reopened}");
    assert_eq!(
        reopened["captures"].as_u64().unwrap(),
        opening["captures"].as_u64().unwrap() + 1
    );
    assert_ne!(
        reopened["captured_ids"].as_array().unwrap().last(),
        Some(&opening["id"])
    );
    id
}

#[test]
#[cfg(feature = "test-hooks")]
fn sql_uncertain_connection_open_resolves_original_metadata_before_reopening() {
    let mut cluster = Cluster::new();
    let db = cluster.database();
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA page_size=8192; CREATE TABLE t(k PRIMARY KEY,v UNIQUE); INSERT INTO t VALUES(1,'once')").unwrap();
    let opening = cluster
        .peer
        .call(json!({"command":"connect","lose_commit_reply":true}));
    let id = resolve_failed_open(&mut cluster, &opening);
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"PRAGMA page_size"}))["rows"],
        json!([[8192]])
    );
    assert_eq!(
        cluster
            .peer
            .ok(json!({"command":"query","sql":"SELECT k FROM t WHERE v='once'"}))["rows"],
        json!([[1]])
    );
    cluster
        .peer
        .ok(json!({"command":"execute","sql":"UPDATE t SET k=2 WHERE v='once'"}));
    assert_eq!(
        query(&conn, "SELECT k,v FROM t"),
        vec![vec![json!(2), json!("once")]]
    );
    cluster.peer.resolve(id, mako_kv::Outcome::Commit);
}
