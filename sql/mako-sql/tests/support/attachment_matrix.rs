//! Replay SQLite attachment histories, including every connection's transaction state.
use super::*;
use mako_sql::{JournalPolicy, Numeric, Value as SqlValue};

fn execute(conn: &Connection, sql: &str) -> Value {
    let mut rows = Vec::new();
    let rc = match conn.prepare(sql) {
        Err(error) => error.sqlite_result_code(),
        Ok(mut statement) => statement
            .run_with_row_callback(|row| {
                rows.push(row.get_values().map(value).collect::<Vec<_>>());
                Ok(())
            })
            .err()
            .map_or(0, |error| error.sqlite_result_code()),
    };
    json!({"rows": rows, "rc": rc, "autocommit": conn.get_auto_commit()})
}

fn value(value: &SqlValue) -> Value {
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    match value {
        SqlValue::Null => json!(["null", null]),
        SqlValue::Numeric(Numeric::Integer(n)) => json!(["integer", n.to_string()]),
        SqlValue::Numeric(Numeric::Float(n)) => {
            json!(["real", format!("{:016x}", f64::from(*n).to_bits())])
        }
        SqlValue::Text(text) => json!(["text", hex(text.as_bytes())]),
        SqlValue::Blob(blob) => json!(["blob", hex(blob)]),
        SqlValue::ZeroBlob(length) => {
            let mut materialized = SqlValue::ZeroBlob(*length);
            materialized
                .materialize_zero_blob()
                .expect("test BLOB allocation");
            json!(["blob", hex(materialized.as_blob())])
        }
    }
}

fn replay(name: &str) {
    replay_fixture(include_str!("../fixtures/attachment_histories.json"), name);
}

pub(super) fn replay_fixture(fixture: &str, name: &str) {
    let reference: Value = serde_json::from_str(fixture).unwrap();
    let case = reference["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .unwrap();
    let (database, _, _) = catalog_handles::fixture(JournalPolicy::Rollback);
    let mut connections = [
        Some(database.connect().unwrap()),
        Some(database.connect().unwrap()),
        Some(database.connect_readonly().unwrap()),
    ];
    for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let selected = match step["connection"].as_str().unwrap() {
            "a" => 0,
            "b" => 1,
            "c" => 2,
            _ => unreachable!(),
        };
        let sql = step["sql"].as_str().unwrap();
        let result = if sql == "$reopen" {
            drop(connections[selected].take());
            connections[selected] = Some(if selected == 2 {
                database.connect_readonly().unwrap()
            } else {
                database.connect().unwrap()
            });
            json!({"reopened": true})
        } else {
            execute(connections[selected].as_ref().unwrap(), sql)
        };
        assert_eq!(
            result,
            step["result"],
            "{name}, step {index}, connection {selected}: {sql}; storage: {:?}",
            connections[selected].as_ref().unwrap().last_storage_error()
        );
        let autocommit: Vec<_> = connections
            .iter()
            .map(|conn| i32::from(conn.as_ref().unwrap().get_auto_commit()))
            .collect();
        assert_eq!(
            json!(autocommit),
            step["autocommit"],
            "{name}, step {index}: {sql}"
        );
    }
}

#[test]
fn sqlite_late_attach_read() {
    replay("late-attach-read");
}

#[test]
fn sqlite_early_attach_late_read() {
    replay("early-attach-late-read");
}

#[test]
fn sqlite_savepoint_all_catalogs() {
    replay("savepoint-all-catalogs");
}

#[test]
fn sqlite_detach_unread_during_main_write() {
    replay("detach-unread-during-main-write");
}

#[test]
fn sqlite_detach_read_during_transaction() {
    replay("detach-read-during-transaction");
}

#[test]
fn sqlite_duplicate_file_alias() {
    replay("duplicate-file-alias");
}

#[test]
fn sqlite_main_read_aux_writer() {
    replay("main-read-aux-writer");
}

#[test]
fn sqlite_independent_journal_modes() {
    replay("independent-journal-modes");
}

#[test]
fn sqlite_duplicate_alias_private_read_delete() {
    replay("duplicate-alias-private-read-delete");
}

#[test]
fn sqlite_aux_publication_main_upgrade_delete() {
    replay("aux-publication-main-upgrade-delete");
}

#[test]
fn sqlite_main_publication_aux_upgrade_delete() {
    replay("main-publication-aux-upgrade-delete");
}

#[test]
fn sqlite_alias_independent_read_delete() {
    replay("alias-independent-read-delete");
}

#[test]
fn sqlite_duplicate_alias_private_read_wal() {
    replay("duplicate-alias-private-read-wal");
}

#[test]
fn sqlite_aux_publication_main_upgrade_wal() {
    replay("aux-publication-main-upgrade-wal");
}

#[test]
fn sqlite_main_publication_aux_upgrade_wal() {
    replay("main-publication-aux-upgrade-wal");
}

#[test]
fn sqlite_alias_independent_read_wal() {
    replay("alias-independent-read-wal");
}

#[test]
fn sqlite_duplicate_alias_writers_delete() {
    replay("duplicate-alias-writers-delete");
}

#[test]
fn sqlite_old_reader_fresh_alias_writer_delete() {
    replay("old-reader-fresh-alias-writer-delete");
}

#[test]
fn sqlite_stale_refusal_fresh_alias_writer_delete() {
    replay("stale-refusal-fresh-alias-writer-delete");
}

#[test]
fn sqlite_savepoint_keeps_alias_read_delete() {
    replay("savepoint-keeps-alias-read-delete");
}

#[test]
fn sqlite_duplicate_alias_writers_wal() {
    replay("duplicate-alias-writers-wal");
}

#[test]
fn sqlite_old_reader_fresh_alias_writer_wal() {
    replay("old-reader-fresh-alias-writer-wal");
}

#[test]
fn sqlite_stale_refusal_fresh_alias_writer_wal() {
    replay("stale-refusal-fresh-alias-writer-wal");
}

#[test]
fn sqlite_savepoint_keeps_alias_read_wal() {
    replay("savepoint-keeps-alias-read-wal");
}

#[test]
fn sqlite_delete_duplicate_to_wal() {
    replay("delete-duplicate-to-wal");
}

#[test]
fn sqlite_wal_duplicate_to_delete() {
    replay("wal-duplicate-to-delete");
}

#[test]
fn sqlite_wal_peer_membership() {
    replay("wal-peer-membership");
}

#[test]
fn sqlite_wal_read_then_idle_duplicate() {
    replay("wal-read-then-idle-duplicate");
}

#[test]
fn sqlite_delete_duplicate_begin_immediate() {
    replay("delete-duplicate-begin-immediate");
}

#[test]
fn sqlite_delete_duplicate_begin_exclusive() {
    replay("delete-duplicate-begin-exclusive");
}

#[test]
fn sqlite_wal_duplicate_begin_immediate() {
    replay("wal-duplicate-begin-immediate");
}

#[test]
fn sqlite_wal_duplicate_begin_exclusive() {
    replay("wal-duplicate-begin-exclusive");
}
