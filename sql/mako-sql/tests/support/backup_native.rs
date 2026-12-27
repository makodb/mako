use super::*;
use turso_core::backup::{Backup, BackupStep};

#[test]
fn temp_backup_destination_roundtrips_to_mako_and_survives_reopen() {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [133; 16]);
    let destination_db = Database::new(backend.clone(), 1, [134; 16]);
    source_db.initialize().unwrap();
    destination_db.initialize().unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source
        .execute("CREATE TABLE t(v INTEGER UNIQUE,b); INSERT INTO t VALUES(7,zeroblob(20000))")
        .unwrap();
    destination.execute("CREATE TABLE main_only(x); INSERT INTO main_only VALUES(99); CREATE TEMP TABLE old(x); INSERT INTO temp.old VALUES(88)").unwrap();
    let start = || {
        Backup::new(
            destination.frontend().clone(),
            "temp",
            source.frontend().clone(),
            "main",
        )
        .unwrap()
    };
    let mut backup = start();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    backup.finish().unwrap();
    drop(backup);
    assert_eq!(integers(&destination, "SELECT x FROM temp.old"), [vec![88]]);
    let mut backup = start();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    source.execute("UPDATE t SET v=8").unwrap();
    assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
    backup.finish().unwrap();
    drop(backup);
    assert_eq!(
        integers(&destination, "SELECT v,length(b) FROM temp.t"),
        [vec![8, 20000]]
    );
    assert_eq!(
        integers(&destination, "SELECT x FROM main_only"),
        [vec![99]]
    );
    destination
        .execute("BEGIN; CREATE TEMP TABLE later(x); ROLLBACK; UPDATE temp.t SET v=9")
        .unwrap();
    let mut backup = Backup::new(
        source.frontend().clone(),
        "main",
        destination.frontend().clone(),
        "temp",
    )
    .unwrap();
    assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
    backup.finish().unwrap();
    drop(backup);
    drop(source);
    drop(destination);
    drop(source_db);
    drop(destination_db);
    let backend = Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("backup retained backend"));
    let source_db = Database::new(Arc::new(backend.reopen()), 1, [133; 16]);
    let source = source_db.connect().unwrap();
    assert_eq!(
        integers(&source, "SELECT v,length(b) FROM t"),
        [vec![9, 20000]]
    );
    assert_eq!(
        query(&source, "PRAGMA integrity_check"),
        [vec![json!("ok")]]
    );
}

#[test]
fn publication_receipt_matches_a_fresh_native_catalog_capture() {
    use mako_kv::{AliasCapture, SqlScope, staged::{Limits, StagedSession}};
    let backend = support::Cluster::new_sql();
    let scope = SqlScope::new(1, b"backup-publication/".to_vec()).unwrap();
    let begin = || StagedSession::begin_sql_scoped(&backend, scope.clone(), Limits::default()).unwrap();
    let mut writer = begin();
    let AliasCapture::Ready(alias) = writer.capture_catalog_alias(scope.clone()).unwrap() else { panic!("capture refused") };
    let receipt = writer.track_catalog_publication(&alias).unwrap().unwrap();
    assert_eq!(receipt.base(), &writer.catalog_snapshot(&alias).unwrap());
    writer.put_alias(&alias, b"backup-publication/one", b"one").unwrap();
    writer.put_alias(&alias, b"backup-publication/two", b"two").unwrap();
    writer.commit().unwrap();
    let published = receipt.committed().unwrap().expect("own commit must certify its publication");
    let mut next = begin();
    let AliasCapture::Ready(alias) = next.capture_catalog_alias(scope).unwrap() else { panic!("capture refused") };
    assert_eq!(next.catalog_snapshot(&alias).unwrap(), published);
    next.rollback().unwrap();
}

#[test]
fn retained_backup_source_preserves_progress_and_refreshes_after_cursor_close() {
    retained_backup_source(mako_sql::JournalPolicy::Wal);
}

#[test]
fn retained_rollback_backup_source_preserves_progress_across_local_completion() {
    retained_backup_source(mako_sql::JournalPolicy::Rollback);
}

fn retained_backup_source(policy: mako_sql::JournalPolicy) {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [129; 16]);
    let destination_db = Database::new(backend, 1, [130; 16]);
    source_db.initialize_with_policy(policy).unwrap();
    destination_db.initialize().unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source.execute("CREATE TABLE t(v INTEGER UNIQUE,b BLOB); INSERT INTO t VALUES(42,zeroblob(20000)),(9,x'00')").unwrap();
    let pages = integers(&source, "PRAGMA page_count")[0][0] as u32;
    for mode in [
        "read-commit",
        "read-rollback",
        "local-commit",
        "start-retained-write",
        "successor",
        "foreign-retained",
        "foreign-close",
    ] {
        if policy == mako_sql::JournalPolicy::Rollback && mode.starts_with("foreign") {
            continue;
        }
        source
            .execute("UPDATE t SET v=42 WHERE rowid=1; BEGIN")
            .unwrap();
        if mode == "start-retained-write" {
            source.execute("UPDATE t SET v=43 WHERE rowid=1").unwrap();
        }
        let mut reader = source.prepare("SELECT v FROM t ORDER BY rowid").unwrap();
        assert!(matches!(
            reader.step().unwrap(),
            turso_core::StepResult::Row
        ));
        if mode == "start-retained-write" {
            source.execute("COMMIT").unwrap();
        }
        let mut backup = Backup::new(
            destination.frontend().clone(),
            "main",
            source.frontend().clone(),
            "main",
        )
        .unwrap();
        assert!(matches!(backup.step(2).unwrap(), BackupStep::More));
        if mode == "read-rollback" {
            source.execute("ROLLBACK").unwrap();
        } else if mode != "start-retained-write" {
            if mode == "local-commit" {
                source.execute("UPDATE t SET v=43 WHERE rowid=1").unwrap();
            }
            source.execute("COMMIT").unwrap();
        }
        if mode == "successor" {
            source.execute("UPDATE t SET v=43 WHERE rowid=1").unwrap();
        }
        if mode.starts_with("foreign") {
            let other = source_db.connect().unwrap();
            other.execute("UPDATE t SET v=43 WHERE rowid=1").unwrap();
        }
        assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
        assert_eq!(backup.remaining(), pages - 3, "{mode}");
        let close_early = mode == "foreign-close" || mode == "start-retained-write";
        let mut reader = Some(reader);
        if close_early {
            drop(reader.take());
            assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
            assert_eq!(
                backup.remaining(),
                if mode == "foreign-close" {
                    pages - 1
                } else {
                    pages - 4
                },
                "{mode}"
            );
        }
        assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
        backup.finish().unwrap();
        let expected = if matches!(mode, "read-commit" | "read-rollback" | "foreign-retained") {
            51
        } else {
            52
        };
        assert_eq!(
            integers(&destination, "SELECT sum(v) FROM t"),
            [vec![expected]],
            "{mode}"
        );
        assert_eq!(
            query(&destination, "PRAGMA integrity_check"),
            [vec![json!("ok")]]
        );
        drop(reader);
    }
}

#[test]
fn temp_backup_source_preserves_writer_ownership_and_survives_mako_reopen() {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [131; 16]);
    let destination_db = Database::new(backend.clone(), 1, [132; 16]);
    source_db.initialize().unwrap();
    destination_db.initialize().unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source.execute("CREATE TEMP TABLE t(v INTEGER UNIQUE,b BLOB); INSERT INTO temp.t VALUES(7,zeroblob(20000)); BEGIN; UPDATE temp.t SET v=8").unwrap();
    destination
        .execute("CREATE TABLE old(x); INSERT INTO old VALUES(99)")
        .unwrap();
    let mut backup = Backup::new(
        destination.frontend().clone(),
        "main",
        source.frontend().clone(),
        "temp",
    )
    .unwrap();
    assert!(matches!(backup.step(1), Err(turso_core::LimboError::Busy)));
    source.execute("COMMIT").unwrap();
    assert!(matches!(backup.step(2).unwrap(), BackupStep::More));
    source.execute("BEGIN; UPDATE temp.t SET v=9").unwrap();
    assert!(matches!(backup.step(1), Err(turso_core::LimboError::Busy)));
    let other = destination_db.connect().unwrap();
    assert!(matches!(
        other.execute("INSERT INTO old VALUES(1)"),
        Err(turso_core::LimboError::Busy)
    ));
    source.execute("COMMIT").unwrap();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    assert_eq!(backup.remaining(), backup.page_count() - 1);
    assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
    backup.finish().unwrap();
    drop(backup);
    assert_eq!(
        integers(&destination, "SELECT v,length(b) FROM t"),
        [vec![9, 20000]]
    );
    assert_eq!(
        query(&destination, "PRAGMA integrity_check"),
        [vec![json!("ok")]]
    );
    drop(other);
    drop(source);
    drop(destination);
    drop(source_db);
    drop(destination_db);
    let backend = Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("backup retained backend"));
    let destination_db = Database::new(Arc::new(backend.reopen()), 1, [132; 16]);
    let destination = destination_db.connect().unwrap();
    assert_eq!(
        integers(&destination, "SELECT v,length(b) FROM t"),
        [vec![9, 20000]]
    );
}

#[test]
fn local_backup_updates_preserve_progress_but_foreign_interleaving_restarts() {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [125; 16]);
    let destination_db = Database::new(backend.clone(), 1, [126; 16]);
    source_db.initialize().unwrap();
    destination_db.initialize().unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source.execute("CREATE TABLE t(v INTEGER UNIQUE,b BLOB); INSERT INTO t VALUES(42,zeroblob(20000)),(9,x'00')").unwrap();
    destination
        .execute("CREATE TABLE old(x); INSERT INTO old VALUES(99)")
        .unwrap();
    let pages = integers(&source, "PRAGMA page_count")[0][0] as u32;
    assert!(pages > 3);
    let mut backup = Backup::new(
        destination.frontend().clone(),
        "main",
        source.frontend().clone(),
        "main",
    )
    .unwrap();
    assert!(matches!(backup.step(2).unwrap(), BackupStep::More));
    source.execute("UPDATE t SET v=43 WHERE v=42; UPDATE t SET v=10 WHERE v=9").unwrap();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    assert_eq!(backup.remaining(), pages - 3);
    assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
    backup.finish().unwrap();
    drop(backup);
    assert_eq!(integers(&destination, "SELECT sum(v) FROM t"), [vec![53]]);
    let mut backup = Backup::new(
        destination.frontend().clone(),
        "main",
        source.frontend().clone(),
        "main",
    )
    .unwrap();
    assert!(matches!(backup.step(2).unwrap(), BackupStep::More));
    source.execute("UPDATE t SET v=44 WHERE v=43").unwrap();
    let writer = source_db.connect().unwrap();
    writer.execute("UPDATE t SET v=11 WHERE v=10").unwrap();
    source.execute("UPDATE t SET v=45 WHERE v=44").unwrap();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    assert_eq!(backup.remaining(), pages - 1);
    assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
    backup.finish().unwrap();
    assert_eq!(integers(&destination, "SELECT sum(v) FROM t"), [vec![56]]);
    assert_eq!(
        integers(
            &destination,
            "SELECT count(*) FROM t INDEXED BY sqlite_autoindex_t_1 WHERE v=45"
        ),
        [vec![1]]
    );
    assert_eq!(
        query(&destination, "PRAGMA integrity_check"),
        [vec![json!("ok")]]
    );
}

#[test]
fn incremental_backup_restarts_preserves_allocation_and_survives_reopen() {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [121; 16]);
    let destination_db = Database::new(backend.clone(), 1, [122; 16]);
    source_db.initialize().unwrap();
    destination_db.initialize().unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source.execute("CREATE TABLE t(v INTEGER UNIQUE,b BLOB); INSERT INTO t VALUES(42,zeroblob(10000)),(9,zeroblob(20000)); DELETE FROM t WHERE v=9").unwrap();
    destination
        .execute("CREATE TABLE old(x); INSERT INTO old VALUES(99); PRAGMA schema_version=99")
        .unwrap();
    let pages = integers(&source, "PRAGMA page_count")[0][0] as u32;
    let free = integers(&source, "PRAGMA freelist_count")[0][0];
    assert!(pages > 2 && free > 0);
    let start = || {
        Backup::new(
            destination.frontend().clone(),
            "main",
            source.frontend().clone(),
            "main",
        )
        .unwrap()
    };
    let mut cancelled = start();
    assert!(matches!(cancelled.step(1).unwrap(), BackupStep::More));
    cancelled.finish().unwrap();
    drop(cancelled);
    assert_eq!(integers(&destination, "SELECT x FROM old"), [vec![99]]);
    let writer = destination_db.connect().unwrap();
    writer.execute("INSERT INTO old VALUES(7)").unwrap();
    let observer = destination_db.connect().unwrap();
    let mut backup = start();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    assert_eq!(backup.remaining(), pages - 1);
    assert_eq!(integers(&observer, "SELECT sum(x) FROM old"), [vec![106]]);
    assert!(matches!(
        writer.execute("INSERT INTO old VALUES(1)"),
        Err(turso_core::LimboError::Busy)
    ));
    let source_writer = source_db.connect().unwrap();
    source_writer.execute("UPDATE t SET v=43").unwrap();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    assert_eq!(backup.remaining(), pages - 1);
    assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
    backup.finish().unwrap();
    drop(backup);
    assert_eq!(
        integers(&observer, "SELECT v,length(b) FROM t"),
        [vec![43, 10000]]
    );
    assert_eq!(
        integers(&destination, "PRAGMA page_count"),
        [vec![i64::from(pages)]]
    );
    assert_eq!(
        integers(&destination, "PRAGMA freelist_count"),
        [vec![free]]
    );
    assert_eq!(
        query(&destination, "PRAGMA integrity_check"),
        [vec![json!("ok")]]
    );
    drop(source_writer);
    drop(writer);
    drop(observer);
    drop(source);
    drop(destination);
    drop(source_db);
    drop(destination_db);
    let backend = Arc::try_unwrap(backend).unwrap_or_else(|_| panic!("backup retained backend"));
    let destination_db = Database::new(Arc::new(backend.reopen()), 1, [122; 16]);
    let destination = destination_db.connect().unwrap();
    assert_eq!(
        integers(&destination, "SELECT v,length(b) FROM t"),
        [vec![43, 10000]]
    );
    assert_eq!(
        integers(&destination, "PRAGMA freelist_count"),
        [vec![free]]
    );
    assert_eq!(integers(&destination, "PRAGMA schema_version"), [vec![100]]);
}

#[test]
fn rollback_backup_waits_for_destination_readers_and_releases_exclusion_on_cancel() {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [123; 16]);
    let destination_db = Database::new(backend, 1, [124; 16]);
    source_db.initialize().unwrap();
    destination_db
        .initialize_with_policy(mako_sql::JournalPolicy::Rollback)
        .unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source
        .execute("CREATE TABLE t(v,b); INSERT INTO t VALUES(42,zeroblob(10000))")
        .unwrap();
    destination
        .execute("CREATE TABLE old(x); INSERT INTO old VALUES(99)")
        .unwrap();
    let reader = destination_db.connect().unwrap();
    reader.execute("BEGIN").unwrap();
    assert_eq!(integers(&reader, "SELECT x FROM old"), [vec![99]]);
    let mut backup = Backup::new(
        destination.frontend().clone(),
        "main",
        source.frontend().clone(),
        "main",
    )
    .unwrap();
    assert!(matches!(backup.step(1), Err(turso_core::LimboError::Busy)));
    assert_eq!(integers(&reader, "SELECT x FROM old"), [vec![99]]);
    reader.execute("COMMIT").unwrap();
    assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
    backup.finish().unwrap();
    assert_eq!(integers(&reader, "SELECT x FROM old"), [vec![99]]);
    reader.execute("INSERT INTO old VALUES(7)").unwrap();
}

#[test]
fn wal_source_rollback_restart_preserves_destination_ownership() {
    source_rollback_policy(mako_sql::JournalPolicy::Wal);
}

#[test]
fn rollback_journal_source_undo_preserves_backup_progress() {
    source_rollback_policy(mako_sql::JournalPolicy::Rollback);
}

fn source_rollback_policy(policy: mako_sql::JournalPolicy) {
    let backend = Arc::new(support::Cluster::new_sql());
    let source_db = Database::new(backend.clone(), 1, [127; 16]);
    let destination_db = Database::new(backend, 1, [128; 16]);
    source_db.initialize_with_policy(policy).unwrap();
    destination_db.initialize().unwrap();
    let source = source_db.connect().unwrap();
    let destination = destination_db.connect().unwrap();
    source.execute("CREATE TABLE t(v INTEGER UNIQUE,b BLOB); INSERT INTO t VALUES(42,zeroblob(20000)),(9,x'00')").unwrap();
    destination
        .execute("CREATE TABLE old(x); INSERT INTO old VALUES(99)")
        .unwrap();
    let writer = destination_db.connect().unwrap();
    let pages = integers(&source, "PRAGMA page_count")[0][0] as u32;
    for (mode, statement) in [
        ("empty", "BEGIN IMMEDIATE; ROLLBACK"),
        ("full", "BEGIN; UPDATE t SET v=43 WHERE v=42; ROLLBACK"),
        (
            "outer",
            "SAVEPOINT s; UPDATE t SET v=43 WHERE v=42; ROLLBACK TO s; RELEASE s",
        ),
    ] {
        let mut backup = Backup::new(
            destination.frontend().clone(),
            "main",
            source.frontend().clone(),
            "main",
        )
        .unwrap();
        assert!(matches!(backup.step(2).unwrap(), BackupStep::More));
        source.execute(statement).unwrap();
        assert_eq!(backup.remaining(), pages - 2);
        assert!(matches!(backup.step(0).unwrap(), BackupStep::More));
        let remaining = if policy == mako_sql::JournalPolicy::Wal && mode != "empty" {
            pages
        } else {
            pages - 2
        };
        assert_eq!(backup.remaining(), remaining, "{mode}");
        assert!(matches!(
            writer.execute("INSERT INTO old VALUES(1)"),
            Err(turso_core::LimboError::Busy)
        ));
        assert!(matches!(backup.step(1).unwrap(), BackupStep::More));
        assert_eq!(backup.remaining(), remaining - 1);
        if mode == "outer" {
            assert!(matches!(backup.step(-1).unwrap(), BackupStep::Done));
            backup.finish().unwrap();
            assert_eq!(integers(&destination, "SELECT sum(v) FROM t"), [vec![51]]);
            assert_eq!(
                query(&destination, "PRAGMA integrity_check"),
                [vec![json!("ok")]]
            );
        } else {
            backup.finish().unwrap();
            assert_eq!(integers(&destination, "SELECT x FROM old"), [vec![99]]);
        }
    }
}
