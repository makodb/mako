//! Compare sequential SQL effects and transaction state with pinned SQLite.
use mako_kv::{Backend, Outcome, TransactionId};
use mako_sql::{Connection, Database, Numeric, Value as SqlValue};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::Write,
    path::PathBuf,
    process::Command,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[allow(dead_code)]
#[path = "../../../crates/mako-kv/tests/support/mod.rs"]
mod support;
impl Backend for support::Cluster {
    fn ready(&self) -> bool {
        self.backend.ready()
    }
    fn begin(&self) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.backend.begin()
    }
    fn begin_sql(&self, table: u64) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.backend.begin_sql(table)
    }
    fn begin_sql_scoped(
        &self,
        scope: mako_kv::SqlScope,
    ) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.backend.begin_sql_scoped(scope)
    }
    fn read_sql_metadata(
        &self,
        scope: mako_kv::SqlScope,
        key: &[u8],
    ) -> mako_kv::Result<mako_kv::MetadataRead> {
        self.backend.read_sql_metadata(scope, key)
    }
    fn resolve(&self, id: TransactionId) -> mako_kv::Result<Outcome> {
        self.backend.resolve(id)
    }
}
#[test]
fn child_node() {
    support::child_node();
}

struct Evidence(PathBuf);
impl Evidence {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "mako-sql-differential-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn oracle(&self, steps: &[&str], length_limit: Option<usize>) -> Vec<Value> {
        std::fs::write(
            self.0.join("steps.json"),
            serde_json::to_vec_pretty(steps).unwrap(),
        )
        .unwrap();
        let input = self.0.join("input");
        let mut file = File::create(&input).unwrap();
        for sql in steps {
            writeln!(file, "{}", sql.len()).unwrap();
            file.write_all(sql.as_bytes()).unwrap();
        }
        drop(file);
        let mut command = Command::new(
            std::env::var("MAKO_SQLITE_DIFFERENTIAL")
                .expect("build and set MAKO_SQLITE_DIFFERENTIAL to the pinned C oracle"),
        );
        if let Some(limit) = length_limit {
            command.arg(limit.to_string());
        }
        command
            .stdin(File::open(input).unwrap())
            .stdout(File::create(self.0.join("oracle.jsonl")).unwrap())
            .stderr(File::create(self.0.join("oracle.stderr")).unwrap());
        std::fs::write(self.0.join("command"), format!("{command:?}\n")).unwrap();
        let mut child = command.spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(
                    status.success(),
                    "oracle status {status}; {}",
                    self.0.display()
                );
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("oracle deadline; {}", self.0.display());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = std::fs::read_to_string(self.0.join("oracle.jsonl")).unwrap();
        let mut records = output
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap());
        let identity = records.next().unwrap();
        let pin = include_str!("../../../dependencies/sqlite-oracle/pin.toml");
        for field in ["version", "source_id"] {
            let expected = pin
                .lines()
                .find(|line| line.starts_with(&format!("{field} = ")))
                .unwrap()
                .split('"')
                .nth(1)
                .unwrap();
            assert_eq!(identity[field], expected);
        }
        let results = records.collect::<Vec<_>>();
        assert_eq!(results.len(), steps.len());
        results
    }
}
impl Drop for Evidence {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "preserving SQL differential evidence at {}",
                self.0.display()
            );
        } else {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }
}
fn compare(steps: &[&str], length_limit: Option<usize>) {
    let evidence = Evidence::new();
    let expected = evidence.oracle(steps, length_limit);
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    if let Some(limit) = length_limit {
        conn.set_limit(0, i32::try_from(limit).unwrap());
    }
    let mut actual = File::create(evidence.0.join("mako.jsonl")).unwrap();
    for (step, (sql, expected)) in steps.iter().zip(expected).enumerate() {
        let result = execute(&conn, sql);
        writeln!(actual, "{result}").unwrap();
        actual.flush().unwrap();
        assert_eq!(
            result,
            expected,
            "step {step}: {sql}; last storage error: {:?}",
            conn.last_storage_error()
        );
    }
}
fn execute(conn: &Connection, sql: &str) -> Value {
    let mut rows = Vec::new();
    let rc = match conn.prepare(sql) {
        Err(error) => error.sqlite_result_code(),
        Ok(mut stmt) => {
            let result = stmt.run_with_row_callback(|row| {
                rows.push(row.get_values().map(value).collect::<Vec<_>>());
                Ok(())
            });
            result.err().map_or(0, |error| error.sqlite_result_code())
        }
    };
    json!({"rows":rows,"rc":rc,"autocommit":conn.get_auto_commit()})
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

#[test]
fn conflict_policies_preserve_the_same_rows_and_transaction_state_as_sqlite() {
    compare(&[
        "CREATE TABLE t(id INTEGER PRIMARY KEY,value TEXT UNIQUE NOT NULL,n INTEGER CHECK(n>0))",
        "INSERT INTO t VALUES(1,'a',1),(2,'b',2)",
        "BEGIN",
        "INSERT INTO t VALUES(3,'before',3)",
        "INSERT OR ABORT INTO t VALUES(4,'d',4),(5,'a',5)",
        "SELECT * FROM t ORDER BY id",
        "INSERT OR FAIL INTO t VALUES(4,'d',4),(5,'a',5)",
        "SELECT * FROM t ORDER BY id",
        "INSERT OR IGNORE INTO t VALUES(6,'a',6),(7,'e',7)",
        "INSERT OR REPLACE INTO t VALUES(8,'b',8)",
        "SELECT * FROM t ORDER BY id",
        "INSERT INTO t VALUES(9,NULL,9)",
        "INSERT INTO t VALUES(9,'f',0)",
        "SELECT * FROM t ORDER BY id",
        "COMMIT",
        "BEGIN",
        "INSERT INTO t VALUES(9,'f',9)",
        "INSERT OR ROLLBACK INTO t VALUES(10,'a',10)",
        "SELECT * FROM t ORDER BY id",
        "INSERT INTO t VALUES(1,'duplicate-id',1)",
        "SELECT * FROM t ORDER BY id",
    ],None);
}

#[test]
fn deferred_foreign_keys_and_cascades_match_sqlite_through_failed_commit_and_savepoints() {
    compare(&[
        "PRAGMA foreign_keys=ON",
        "CREATE TABLE parent(id INTEGER PRIMARY KEY)",
        "CREATE TABLE child(id INTEGER PRIMARY KEY,pid INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)",
        "BEGIN",
        "INSERT INTO child VALUES(1,999)",
        "COMMIT",
        "INSERT INTO parent VALUES(999)",
        "COMMIT",
        "SELECT * FROM child ORDER BY id",
        "BEGIN",
        "SAVEPOINT change_parent",
        "UPDATE child SET pid=1000",
        "ROLLBACK TO change_parent",
        "RELEASE change_parent",
        "COMMIT",
        "SELECT * FROM child ORDER BY id",
        "CREATE TABLE cascade_child(id INTEGER PRIMARY KEY,pid INTEGER REFERENCES parent(id) ON DELETE CASCADE)",
        "INSERT INTO cascade_child VALUES(1,999)",
        "DELETE FROM child",
        "BEGIN",
        "DELETE FROM parent WHERE id=999",
        "SELECT count(*) FROM cascade_child",
        "ROLLBACK",
        "SELECT count(*) FROM cascade_child",
        "DELETE FROM parent WHERE id=999",
        "SELECT count(*) FROM cascade_child",
    ],None);
}

#[test]
fn trigger_abort_fail_and_savepoint_effects_match_sqlite() {
    compare(&[
        "CREATE TABLE t(id INTEGER PRIMARY KEY)",
        "CREATE TABLE audit(id INTEGER)",
        "CREATE TRIGGER inserted AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(new.id); SELECT RAISE(ABORT,'stop') WHERE new.id=2; END",
        "BEGIN",
        "INSERT INTO t VALUES(0)",
        "INSERT INTO t VALUES(1),(2)",
        "SELECT * FROM t ORDER BY id",
        "SELECT * FROM audit ORDER BY rowid",
        "SAVEPOINT nested",
        "INSERT INTO t VALUES(3)",
        "ROLLBACK TO nested",
        "RELEASE nested",
        "COMMIT",
        "SELECT * FROM audit ORDER BY rowid",
        "DROP TRIGGER inserted",
        "CREATE TRIGGER inserted AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(new.id); SELECT RAISE(FAIL,'stop') WHERE new.id=2; END",
        "INSERT INTO t VALUES(1),(2),(3)",
        "SELECT * FROM t ORDER BY id",
        "SELECT * FROM audit ORDER BY rowid",
    ],None);
}

#[test]
fn autoincrement_returning_and_change_counters_match_sqlite() {
    compare(
        &[
            "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT,value TEXT)",
            "INSERT INTO t(value) VALUES('first') RETURNING id,value",
            "SELECT last_insert_rowid(),changes(),total_changes()",
            "BEGIN",
            "INSERT INTO t VALUES(10,'ten')",
            "SAVEPOINT nested",
            "INSERT INTO t(value) VALUES('discarded') RETURNING id",
            "ROLLBACK TO nested",
            "RELEASE nested",
            "INSERT INTO t(value) VALUES('eleven') RETURNING id",
            "COMMIT",
            "SELECT last_insert_rowid(),changes(),total_changes()",
            "DELETE FROM t WHERE id=11",
            "INSERT INTO t(value) VALUES('twelve') RETURNING id",
            "SELECT * FROM sqlite_sequence",
            "SELECT * FROM t ORDER BY id",
            "SELECT last_insert_rowid(),changes(),total_changes()",
        ],
        None,
    );
}

#[test]
fn oversized_records_abort_only_the_statement_like_sqlite_at_the_same_length_limit() {
    let limit = 1024 * 1024;
    let near = format!("INSERT INTO t VALUES(2,zeroblob({}))", limit - 64);
    let over = format!("INSERT INTO t VALUES(3,X'01'),(4,zeroblob({limit}))");
    compare(
        &[
            "CREATE TABLE t(id INTEGER PRIMARY KEY,value BLOB)",
            "BEGIN",
            "INSERT INTO t VALUES(1,X'00')",
            &near,
            &over,
            "SELECT id,length(value) FROM t ORDER BY id",
            "COMMIT",
            "SELECT id,length(value) FROM t ORDER BY id",
        ],
        Some(limit),
    );
}

#[test]
fn schema_cookie_literals_ddl_and_rollback_match_sqlite() {
    let mut steps = vec!["CREATE TABLE t(v)".to_owned()];
    for literal in [
        "91",
        "0",
        "-1",
        "2147483647",
        "-2147483648",
        "2147483648",
        "-2147483649",
        "4294967295",
        "8.192e3",
        "-8.192e3",
        "'17x'",
        "'  -19 '",
        "'abc'",
        "off",
        "on",
        "0x20",
        "'0x20'",
        "''",
        "+0x20",
        "-0x20",
        "'0x7fffffff'",
        "'0x80000000'",
        "'0x0010rest'",
        "1_000",
        "'1_000'",
        "'00000000000002147483647'",
        "'00000000000002147483648'",
        "'2147483647x'",
        "'-.1'",
        "'.1'",
        "'12''34'",
    ] {
        steps.push(format!("PRAGMA schema_version={literal}"));
        steps.push("PRAGMA schema_version".to_owned());
    }
    for ddl in [
        "CREATE INDEX t_v ON t(v)",
        "DROP INDEX t_v",
        "ALTER TABLE t ADD COLUMN n",
        "CREATE VIEW v AS SELECT v FROM t",
        "DROP VIEW v",
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END",
        "DROP TRIGGER tr",
        "CREATE TABLE u(v)",
        "DROP TABLE u",
    ] {
        steps.push("PRAGMA schema_version=2147483647".to_owned());
        steps.push(ddl.to_owned());
        steps.push("PRAGMA schema_version".to_owned());
    }
    steps.extend(
        [
            "PRAGMA schema_version=-1",
            "CREATE TABLE z(v)",
            "PRAGMA schema_version",
            "PRAGMA schema_version=17",
            "BEGIN",
            "INSERT INTO t VALUES(1,2)",
            "PRAGMA schema_version=3",
            "SAVEPOINT s",
            "CREATE TABLE private(v)",
            "PRAGMA schema_version=91",
            "PRAGMA schema_version",
            "ROLLBACK TO s",
            "PRAGMA schema_version",
            "SELECT name FROM sqlite_schema WHERE name='private'",
            "SELECT * FROM t",
            "RELEASE s",
            "ROLLBACK",
            "PRAGMA schema_version",
            "SELECT * FROM t",
            "PRAGMA query_only=ON",
            "PRAGMA schema_version=7",
            "PRAGMA schema_version",
            "PRAGMA query_only=OFF",
            "PRAGMA schema_version(8)",
            "PRAGMA schema_version",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn query_only_literals_write_errors_and_transaction_state_match_sqlite() {
    let mut steps = vec!["CREATE TABLE t(v INTEGER UNIQUE)".to_owned()];
    for literal in [
        "0",
        "1",
        "2",
        "255",
        "256",
        "257",
        "-1",
        "+1",
        "0.5",
        "1.5",
        "256.5",
        "0x1",
        "0x100",
        "+0x1",
        "-0x1",
        "2147483647",
        "2147483648",
        "4294967297",
        "on",
        "off",
        "yes",
        "no",
        "true",
        "false",
        "'257'",
        "'1x'",
        "' 1'",
        "'+1'",
        "'-1'",
        "'0x1'",
        "'0x100'",
        "'YeS'",
        "'full'",
        "'extra'",
        "'1_000'",
        "1_000",
        "''",
        "'abc'",
    ] {
        steps.push("PRAGMA query_only=0".to_owned());
        steps.push(format!("PRAGMA query_only={literal}"));
        steps.push("PRAGMA query_only".to_owned());
    }
    steps.extend(
        [
            "INSERT INTO t VALUES(1)",
            "PRAGMA query_only=ON",
            "INSERT INTO t VALUES(2)",
            "UPDATE t SET v=3",
            "DELETE FROM t",
            "CREATE TABLE u(v)",
            "PRAGMA user_version=7",
            "PRAGMA application_id=7",
            "PRAGMA schema_version=7",
            "PRAGMA schema_version",
            "BEGIN IMMEDIATE",
            "BEGIN EXCLUSIVE",
            "BEGIN DEFERRED",
            "INSERT INTO t VALUES(2)",
            "COMMIT",
            "PRAGMA query_only=OFF",
            "BEGIN",
            "INSERT INTO t VALUES(2)",
            "SAVEPOINT s",
            "PRAGMA query_only=ON",
            "UPDATE t SET v=99",
            "ROLLBACK TO s",
            "RELEASE s",
            "COMMIT",
            "SELECT v FROM t ORDER BY v",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn sqlite_integrity_checks_follow_private_schema_and_index_changes() {
    compare(
        &[
            "PRAGMA integrity_check",
            "BEGIN",
            "CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT NOT NULL, n INTEGER CHECK(n>=0))",
            "CREATE INDEX tv ON t(v COLLATE NOCASE DESC)",
            "CREATE UNIQUE INDEX tn ON t(n) WHERE n>0",
            "INSERT INTO t VALUES(1,'One',1),(2,'TWO',2),(3,'zero',0)",
            "PRAGMA integrity_check",
            "SAVEPOINT s",
            "ALTER TABLE t ADD COLUMN extra TEXT DEFAULT 'new'",
            "UPDATE t SET n=3 WHERE id=1",
            "DELETE FROM t WHERE id=2",
            "CREATE TABLE dropped(v)",
            "INSERT INTO dropped VALUES('x')",
            "DROP TABLE dropped",
            "PRAGMA integrity_check",
            "ROLLBACK TO s",
            "RELEASE s",
            "PRAGMA quick_check",
            "COMMIT",
            "PRAGMA query_only=ON",
            "PRAGMA integrity_check(1)",
            "PRAGMA query_only=OFF",
            "DELETE FROM t",
            "PRAGMA integrity_check",
            "DROP TABLE t",
            "PRAGMA quick_check",
        ],
        None,
    );
}

#[test]
fn without_rowid_key_affinity_constraints_and_schema_rollback_match_sqlite() {
    compare(
        &[
            "CREATE TABLE ids(id INTEGER PRIMARY KEY)",
            "INSERT INTO ids VALUES(41)",
            "CREATE TABLE t(payload TEXT NOT NULL CHECK(length(payload)>0), a TEXT COLLATE NOCASE, b INTEGER, PRIMARY KEY(b DESC,a)) WITHOUT ROWID",
            "BEGIN",
            "INSERT INTO t VALUES(123,'Alpha','2'),(456,'beta','10')",
            "SELECT payload,typeof(payload),a,typeof(a),b,typeof(b) FROM t ORDER BY b DESC,a",
            "SELECT last_insert_rowid(),changes()",
            "INSERT INTO t VALUES('duplicate','ALPHA',2)",
            "INSERT INTO t VALUES('missing',NULL,3)",
            "INSERT OR IGNORE INTO t VALUES('ignored','ALPHA','2'),('third','gamma',3)",
            "SELECT count(*),changes() FROM t",
            "SAVEPOINT s",
            "INSERT INTO t VALUES('discard','delta',4)",
            "ALTER TABLE t ADD COLUMN discarded DEFAULT 9",
            "ROLLBACK TO s",
            "RELEASE s",
            "ALTER TABLE t ADD COLUMN score INTEGER DEFAULT 7 CHECK(b>0)",
            "SELECT payload,b,score,typeof(b),typeof(score) FROM t ORDER BY b DESC,a",
            "PRAGMA integrity_check",
            "COMMIT",
            "SELECT rowid FROM t",
            "SELECT discarded FROM t",
            "BEGIN",
            "DROP TABLE t",
            "ROLLBACK",
            "SELECT count(*),sum(score) FROM t",
            "PRAGMA quick_check",
            "CREATE TABLE u(payload TEXT,k TEXT COLLATE BINARY,PRIMARY KEY(k COLLATE NOCASE DESC)) WITHOUT ROWID",
            "INSERT INTO u VALUES('first','a'),('second','B')",
            "INSERT OR IGNORE INTO u VALUES('duplicate','A')",
            "SELECT count(*) FROM u",
            "SELECT k FROM u ORDER BY k",
            "SELECT k FROM u ORDER BY k COLLATE NOCASE",
            "SELECT k FROM u WHERE k='A'",
            "SELECT k FROM u WHERE k COLLATE NOCASE='A'",
            "ALTER TABLE u ADD COLUMN marker DEFAULT 'new'",
            "INSERT OR IGNORE INTO u(payload,k) VALUES('again','A')",
            "SELECT k,marker FROM u ORDER BY k",
            "PRAGMA integrity_check",
        ],
        None,
    );
}

#[test]
fn without_rowid_delete_targets_triggers_and_rollback_match_sqlite() {
    compare(&[
        "CREATE TABLE ids(id INTEGER PRIMARY KEY)",
        "INSERT INTO ids VALUES(41)",
        "CREATE TABLE t(payload TEXT, a TEXT COLLATE BINARY, b INTEGER, PRIMARY KEY(b DESC,a COLLATE NOCASE)) WITHOUT ROWID",
        "INSERT INTO t VALUES('first','Alpha',1),('second','beta',2),('third','zeta',2),('last','omega',3)",
        "BEGIN",
        "SAVEPOINT s",
        "DELETE FROM t WHERE b=2 AND a='beta' RETURNING payload,a,b,(SELECT count(*) FROM t)",
        "SELECT changes(),last_insert_rowid()",
        "DELETE FROM t WHERE (b,a) IN (SELECT b,a FROM t WHERE b>1)",
        "SELECT payload,a,b FROM t ORDER BY b,a",
        "ROLLBACK TO s",
        "RELEASE s",
        "DELETE FROM t WHERE a='ALPHA'",
        "SELECT changes(),count(*) FROM t",
        "DELETE FROM t WHERE a COLLATE NOCASE='ALPHA'",
        "SELECT changes(),count(*) FROM t",
        "COMMIT",
        "DELETE FROM t",
        "SELECT changes(),last_insert_rowid()",
        "DELETE FROM t",
        "SELECT changes(),last_insert_rowid()",
        "INSERT INTO t VALUES('first','a',1),('second','b',2),('third','c',3),('last','d',4)",
        "CREATE TABLE audit(b INTEGER,payload TEXT)",
        "CREATE TRIGGER mutate BEFORE DELETE ON t WHEN old.b=3 BEGIN DELETE FROM t WHERE b=2; INSERT INTO t VALUES('new','n',0); END",
        "CREATE TRIGGER keep BEFORE DELETE ON t WHEN old.b=1 BEGIN SELECT RAISE(IGNORE); END",
        "CREATE TRIGGER log AFTER DELETE ON t BEGIN INSERT INTO audit VALUES(old.b,old.payload); END",
        "SAVEPOINT s",
        "DELETE FROM t WHERE b!=4 RETURNING payload,b,(SELECT count(*) FROM t)",
        "SELECT changes(),last_insert_rowid()",
        "SELECT b,payload FROM audit ORDER BY rowid",
        "SELECT b,payload FROM t ORDER BY b",
        "ROLLBACK TO s",
        "RELEASE s",
        "DROP TRIGGER keep",
        "CREATE TRIGGER stop BEFORE DELETE ON t WHEN old.b=1 BEGIN SELECT RAISE(ABORT,'stop'); END",
        "BEGIN",
        "DELETE FROM t WHERE b!=4",
        "SELECT b,payload FROM t ORDER BY b",
        "SELECT b,payload FROM audit ORDER BY rowid",
        "COMMIT",
        "DROP TRIGGER stop",
        "DELETE FROM t WHERE b!=4 RETURNING payload,b",
        "SELECT b,payload FROM t ORDER BY b",
        "SELECT b,payload FROM audit ORDER BY rowid",
        "CREATE TABLE declared(rowid TEXT,k INTEGER,PRIMARY KEY(k,rowid)) WITHOUT ROWID",
        "INSERT INTO declared VALUES('real',1),('keep',2)",
        "CREATE TRIGGER declared_log AFTER DELETE ON declared BEGIN INSERT INTO audit VALUES(old.k,old.rowid); END",
        "DELETE FROM declared WHERE rowid='real' RETURNING rowid,k",
        "SELECT rowid,k FROM declared ORDER BY k",
        "DROP TRIGGER mutate",
        "INSERT INTO t VALUES('retry','r',3),('fail','f',2),('keep','k',1)",
        "CREATE TRIGGER fail BEFORE DELETE ON t WHEN old.b=2 BEGIN SELECT RAISE(FAIL,'fail'); END",
        "DELETE FROM t WHERE b>0 RETURNING b",
        "SELECT b,payload FROM t ORDER BY b",
        "SELECT b,payload FROM audit ORDER BY rowid",
        "DROP TRIGGER fail",
        "CREATE TRIGGER rollback_delete BEFORE DELETE ON t WHEN old.b=1 BEGIN SELECT RAISE(ROLLBACK,'rollback'); END",
        "BEGIN",
        "INSERT INTO t VALUES('prior','p',8)",
        "DELETE FROM t WHERE b>0",
        "SELECT b,payload FROM t ORDER BY b",
        "SELECT b,payload FROM audit ORDER BY rowid",
        "PRAGMA integrity_check",
    ], None);
}

#[test]
fn without_rowid_trigger_rowid_bindings_match_sqlite() {
    let mut steps = vec!["CREATE TABLE audit(v)".to_string()];
    for column in ["rowid", "_rowid_", "oid"] {
        for (event, pseudo, mutation) in [
            ("DELETE", "old", "DELETE FROM t"),
            ("INSERT", "new", "INSERT INTO t VALUES(2,'new')"),
            ("UPDATE", "old", "UPDATE t SET payload='new'"),
            ("UPDATE", "new", "UPDATE t SET payload='new'"),
        ] {
            for in_when in [false, true] {
                steps.push(
                    "CREATE TABLE t(k INTEGER PRIMARY KEY,payload TEXT) WITHOUT ROWID".into(),
                );
                steps.push("INSERT INTO t VALUES(1,'original')".into());
                let body = if in_when {
                    format!(
                        "WHEN {pseudo}.{column} IS NULL BEGIN INSERT INTO audit VALUES('bad'); END"
                    )
                } else {
                    format!("BEGIN INSERT INTO audit VALUES({pseudo}.{column}); END")
                };
                steps.push(format!("CREATE TRIGGER tr BEFORE {event} ON t {body}"));
                steps.push(mutation.into());
                steps.push("SELECT k,payload FROM t ORDER BY k".into());
                steps.push("SELECT count(*) FROM audit".into());
                steps.push("DROP TRIGGER tr".into());
                steps.push("DROP TABLE t".into());
            }
        }
    }
    steps.extend([
        "CREATE TABLE t(rowid TEXT,_rowid_ TEXT,oid TEXT,k INTEGER PRIMARY KEY) WITHOUT ROWID",
        "CREATE TRIGGER ins BEFORE INSERT ON t WHEN new.rowid='r' BEGIN INSERT INTO audit VALUES(new.rowid||':'||new._rowid_||':'||new.oid); END",
        "CREATE TRIGGER del AFTER DELETE ON t WHEN old._rowid_='u' BEGIN INSERT INTO audit VALUES(old.rowid||':'||old._rowid_||':'||old.oid); END",
        "INSERT INTO t VALUES('r','u','o',1)",
        "DELETE FROM t RETURNING rowid,_rowid_,oid",
        "SELECT v FROM audit ORDER BY rowid",
        "PRAGMA integrity_check",
    ].into_iter().map(str::to_string));
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn without_rowid_update_conflicts_and_transaction_state_match_sqlite() {
    let mut steps = vec![
        "CREATE TABLE ids(id INTEGER PRIMARY KEY)".to_string(),
        "INSERT INTO ids VALUES(41)".into(),
    ];
    for ddl_mode in ["ABORT", "FAIL", "IGNORE", "ROLLBACK"] {
        for statement_mode in ["", "OR ABORT", "OR FAIL", "OR IGNORE", "OR ROLLBACK"] {
            steps.extend([
                format!("CREATE TABLE t(payload TEXT,a TEXT COLLATE BINARY,b INTEGER,PRIMARY KEY(b DESC,a COLLATE NOCASE) ON CONFLICT {ddl_mode}) WITHOUT ROWID"),
                "INSERT INTO t VALUES('first','a',1),('second','b',2),('third','c',3)".into(),
                "BEGIN".into(),
                "INSERT INTO t VALUES('prior','p',10)".into(),
                format!("UPDATE {statement_mode} t SET a='same',b=9,payload=123 WHERE b<4"),
                "SELECT changes(),last_insert_rowid()".into(),
                "SELECT a,b,payload,typeof(payload) FROM t ORDER BY b,a".into(),
                "COMMIT".into(),
                "DROP TABLE t".into(),
            ]);
        }
    }
    steps.extend([
        "CREATE TABLE t(v TEXT NOT NULL CHECK(length(v)>0),k NUMERIC PRIMARY KEY) WITHOUT ROWID",
        "INSERT INTO t VALUES('a',1),('b',2)",
        "BEGIN",
        "UPDATE t SET k=CASE k WHEN 2 THEN 4 ELSE NULL END",
        "SELECT k,v FROM t ORDER BY k",
        "UPDATE OR IGNORE t SET k=NULL",
        "SELECT changes(),last_insert_rowid()",
        "UPDATE t SET v=''",
        "SELECT k,v FROM t ORDER BY k",
        "UPDATE t SET k='1.5' WHERE k=1 RETURNING k,typeof(k),v",
        "SAVEPOINT s",
        "UPDATE t SET k=k+10,v=123",
        "SELECT changes(),last_insert_rowid()",
        "ROLLBACK TO s",
        "RELEASE s",
        "UPDATE t SET v=v WHERE 0",
        "SELECT changes(),last_insert_rowid()",
        "COMMIT",
        "SELECT k,typeof(k),v,typeof(v) FROM t ORDER BY k",
        "PRAGMA integrity_check",
    ].into_iter().map(str::to_string));
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn without_rowid_update_triggers_and_from_match_sqlite() {
    compare(&[
        "CREATE TABLE t(payload TEXT,a TEXT,b INTEGER,PRIMARY KEY(b DESC,a)) WITHOUT ROWID",
        "CREATE TABLE audit(phase TEXT,old_b INTEGER,new_b INTEGER,old_v TEXT,new_v TEXT)",
        "INSERT INTO t VALUES('first','a',1),('second','b',2),('third','c',3)",
        "CREATE TRIGGER before_t BEFORE UPDATE ON t BEGIN INSERT INTO audit VALUES('before',old.b,new.b,old.payload,new.payload); END",
        "CREATE TRIGGER after_t AFTER UPDATE ON t BEGIN INSERT INTO audit VALUES('after',old.b,new.b,old.payload,new.payload); END",
        "UPDATE t SET b=b+10,payload=123 RETURNING a,b,payload",
        "SELECT changes(),last_insert_rowid()",
        "SELECT * FROM audit ORDER BY rowid",
        "CREATE TABLE source(k INTEGER,v TEXT)",
        "INSERT INTO source VALUES(11,'x'),(12,'y'),(13,'z')",
        "UPDATE t SET payload=source.v,b=b-10 FROM source WHERE t.b=source.k RETURNING b,payload",
        "SELECT * FROM audit ORDER BY rowid",
        "SELECT a,b,payload FROM t ORDER BY b,a",
        "CREATE TRIGGER mutate BEFORE UPDATE ON t WHEN old.b=3 BEGIN DELETE FROM t WHERE b=2; INSERT INTO t VALUES('new','n',0); END",
        "CREATE TRIGGER keep BEFORE UPDATE ON t WHEN old.b=1 BEGIN SELECT RAISE(IGNORE); END",
        "SAVEPOINT s",
        "UPDATE t SET b=b+10,payload=payload||'!' RETURNING b,payload",
        "SELECT changes(),last_insert_rowid()",
        "SELECT a,b,payload FROM t ORDER BY b,a",
        "SELECT * FROM audit ORDER BY rowid",
        "ROLLBACK TO s",
        "RELEASE s",
        "DROP TRIGGER keep",
        "CREATE TRIGGER stop BEFORE UPDATE ON t WHEN old.b=1 BEGIN SELECT RAISE(ABORT,'stop'); END",
        "BEGIN",
        "UPDATE t SET b=b+10,payload='abort'",
        "SELECT a,b,payload FROM t ORDER BY b,a",
        "SELECT * FROM audit ORDER BY rowid",
        "COMMIT",
        "DROP TRIGGER stop",
        "CREATE TRIGGER fail BEFORE UPDATE ON t WHEN old.b=1 BEGIN SELECT RAISE(FAIL,'fail'); END",
        "UPDATE t SET b=b+10,payload='fail' RETURNING b,payload",
        "SELECT changes(),last_insert_rowid()",
        "SELECT a,b,payload FROM t ORDER BY b,a",
        "SELECT * FROM audit ORDER BY rowid",
        "DROP TRIGGER fail",
        "CREATE TRIGGER stop BEFORE UPDATE ON t WHEN old.b=1 BEGIN SELECT RAISE(ROLLBACK,'rollback'); END",
        "BEGIN",
        "INSERT INTO t VALUES('prior','p',8)",
        "UPDATE t SET payload='rollback'",
        "SELECT a,b,payload FROM t ORDER BY b,a",
        "SELECT * FROM audit ORDER BY rowid",
        "CREATE TABLE names(rowid TEXT,_rowid_ TEXT,oid TEXT,k INTEGER PRIMARY KEY) WITHOUT ROWID",
        "CREATE TABLE names_audit(v TEXT)",
        "INSERT INTO names VALUES('r','u','o',1)",
        "CREATE TRIGGER names_log BEFORE UPDATE ON names WHEN old.rowid='r' AND new.oid='O' BEGIN INSERT INTO names_audit VALUES(old.rowid||old._rowid_||old.oid||new.rowid||new._rowid_||new.oid); END",
        "UPDATE names SET rowid=upper(rowid),_rowid_=upper(_rowid_),oid=upper(oid),k=2 RETURNING rowid,_rowid_,oid,k,(SELECT count(*) FROM names AS n WHERE n.k<=names.k)",
        "SELECT v FROM names_audit",
        "SELECT rowid,_rowid_,oid,k FROM names",
        "PRAGMA integrity_check",
    ], None);
}

#[test]
fn update_from_outer_join_cursor_repositioning_matches_sqlite() {
    compare(&[
        "CREATE TABLE target(id INTEGER PRIMARY KEY,val INTEGER)",
        "CREATE TABLE a(id INTEGER PRIMARY KEY,k INTEGER)",
        "CREATE TABLE b(k INTEGER PRIMARY KEY,bump INTEGER)",
        "INSERT INTO target VALUES(1,10),(2,20),(3,30)",
        "INSERT INTO a VALUES(1,100),(2,200),(3,300)",
        "INSERT INTO b VALUES(100,7),(300,9)",
        "SELECT a.id,coalesce(b.bump,-1) FROM a LEFT JOIN b ON a.k=b.k ORDER BY a.id",
        "BEGIN","SAVEPOINT s",
        "UPDATE target SET val=coalesce(b.bump,-1) FROM a LEFT JOIN b ON a.k=b.k WHERE target.id=a.id",
        "SELECT id,val FROM target ORDER BY id","SELECT changes()","ROLLBACK TO s","RELEASE s",
        "CREATE INDEX by_k ON b(k)",
        "SELECT a.id,coalesce(b.bump,-1) FROM a LEFT JOIN b INDEXED BY by_k ON a.k=b.k ORDER BY a.id",
        "SELECT a.id,coalesce(b.bump,-1) FROM a LEFT JOIN b NOT INDEXED ON a.k=b.k AND a.id<>2 ORDER BY a.id",
        "UPDATE target SET val=coalesce(b.bump,-1) FROM a LEFT JOIN b INDEXED BY by_k ON a.k=b.k WHERE target.id=a.id",
        "SELECT id,val FROM target ORDER BY id","COMMIT","PRAGMA integrity_check",
    ],None);
}

#[test]
fn without_rowid_secondary_conflict_order_and_rollback_match_sqlite() {
    let mut steps = Vec::new();
    for primary_first in [true, false] {
        for primary in ["ABORT", "FAIL", "IGNORE", "ROLLBACK"] {
            for unique in ["ABORT", "FAIL", "IGNORE", "ROLLBACK"] {
                for mutation in [
                    "INSERT INTO t(k,v) VALUES('prior','zero'),('a','two')",
                    "UPDATE t SET k='a',v='two' WHERE k='c'",
                ] {
                    let columns = if primary_first {
                        format!("k TEXT PRIMARY KEY ON CONFLICT {primary},v TEXT UNIQUE ON CONFLICT {unique}")
                    } else {
                        format!("v TEXT UNIQUE ON CONFLICT {unique},k TEXT PRIMARY KEY ON CONFLICT {primary}")
                    };
                    steps.extend([
                        format!("CREATE TABLE t({columns}) WITHOUT ROWID"),
                        "INSERT INTO t(k,v) VALUES('a','one'),('b','two'),('c','three')".into(),
                        "BEGIN".into(),
                        "INSERT INTO t(k,v) VALUES('earlier','kept')".into(),
                        mutation.into(),
                        "SELECT changes(),last_insert_rowid()".into(),
                        "SELECT k,v FROM t ORDER BY k".into(),
                        "PRAGMA integrity_check".into(),
                        "COMMIT".into(),
                        "DROP TABLE t".into(),
                    ]);
                }
            }
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn without_rowid_secondary_schema_and_mutations_match_sqlite() {
    compare(&[
        "CREATE TABLE t(gone TEXT,payload TEXT,a TEXT,b INTEGER,PRIMARY KEY(b DESC,a COLLATE NOCASE),UNIQUE(payload)) WITHOUT ROWID",
        "CREATE INDEX by_a ON t(a COLLATE BINARY)",
        "PRAGMA index_list(t)","PRAGMA index_xinfo(by_a)","PRAGMA index_xinfo(sqlite_autoindex_t_2)",
        "INSERT INTO t VALUES('drop','one','Alpha',1),('drop','two','beta',2),('drop','three','gamma',3)",
        "BEGIN","SAVEPOINT s","UPDATE t SET b=b+10,payload=upper(payload)","DELETE FROM t WHERE payload='TWO' RETURNING a,b,payload",
        "SELECT a,b,payload FROM t INDEXED BY by_a ORDER BY b","PRAGMA integrity_check","ROLLBACK TO s","RELEASE s",
        "ALTER TABLE t DROP COLUMN gone","ALTER TABLE t RENAME COLUMN a TO label","ALTER TABLE t RENAME TO renamed",
        "UPDATE renamed SET label='ALPHA',b=11,payload='new' WHERE b=1","COMMIT",
        "PRAGMA index_list(renamed)","PRAGMA index_xinfo(by_a)","SELECT label,b,payload FROM renamed INDEXED BY by_a ORDER BY b",
        "REINDEX","PRAGMA integrity_check","DROP INDEX by_a","CREATE INDEX partial ON renamed(lower(payload)) WHERE b>2",
        "UPDATE renamed SET b=2 WHERE b=3","SELECT label,b,payload FROM renamed ORDER BY b,label","PRAGMA integrity_check",
    ],None);
}

#[test]
fn without_rowid_upsert_constraint_undo_and_trigger_images_match_sqlite() {
    let mut steps = Vec::new();
    for mode in ["ABORT", "FAIL", "IGNORE", "ROLLBACK"] {
        for set in ["k='b'", "v='two'"] {
            steps.extend([
                "CREATE TABLE t(k TEXT PRIMARY KEY ON CONFLICT IGNORE,v TEXT UNIQUE ON CONFLICT FAIL) WITHOUT ROWID".into(),
                "INSERT INTO t VALUES('a','one'),('b','two')".into(),
                "BEGIN".into(), "INSERT INTO t VALUES('pending','kept')".into(),
                format!("INSERT OR {mode} INTO t VALUES('fresh','added'),('a','conflict') ON CONFLICT(k) DO UPDATE SET {set}"),
                "SELECT changes(),last_insert_rowid()".into(),
                "SELECT k,v FROM t ORDER BY k".into(), "PRAGMA integrity_check".into(),
                "COMMIT".into(), "DROP TABLE t".into(),
            ]);
        }
    }
    for sql in [
        "CREATE TABLE t(v TEXT,k TEXT PRIMARY KEY,n INTEGER) WITHOUT ROWID",
        "CREATE INDEX by_v ON t(v)", "CREATE TABLE audit(v TEXT)",
        "CREATE TRIGGER before_u BEFORE UPDATE ON t BEGIN UPDATE t SET v='trigger' WHERE k=old.k; END",
        "CREATE TRIGGER after_u AFTER UPDATE ON t BEGIN INSERT INTO audit VALUES(old.v||':'||new.v||':'||new.n); END",
        "INSERT INTO t VALUES('old','a',1)",
        "INSERT INTO t VALUES('excluded','a',2) ON CONFLICT(k) DO UPDATE SET n=excluded.n RETURNING k,v,n",
        "SELECT * FROM audit ORDER BY rowid", "SELECT * FROM t", "SELECT changes(),last_insert_rowid()", "PRAGMA integrity_check",
    ] { steps.push(sql.into()); }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn without_rowid_upsert_keys_affinities_and_hidden_names_match_sqlite() {
    compare(&[
        "CREATE TABLE t(v INTEGER UNIQUE,a TEXT,b INTEGER,PRIMARY KEY(b DESC,a COLLATE NOCASE)) WITHOUT ROWID",
        "CREATE INDEX by_a ON t(a COLLATE BINARY)",
        "INSERT INTO t VALUES(7,'001',1),(8,'002',2)", "BEGIN", "SAVEPOINT s",
        "INSERT INTO t VALUES('7','003',3) ON CONFLICT(v) DO UPDATE SET a=excluded.a,b=excluded.b RETURNING a,b,v,typeof(a),typeof(b),typeof(v)",
        "SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a", "PRAGMA integrity_check", "ROLLBACK TO s", "RELEASE s",
        "INSERT INTO t VALUES(9,'001',1) ON CONFLICT(a,b) DO UPDATE SET v=excluded.v WHERE v<excluded.v RETURNING a,b,v",
        "COMMIT", "SELECT changes(),last_insert_rowid()", "PRAGMA integrity_check",
        "UPDATE t SET rowid=1", "INSERT INTO t VALUES(9,'001',1) ON CONFLICT DO UPDATE SET rowid=1",
        "CREATE TABLE aliases(rowid TEXT PRIMARY KEY,_rowid_ TEXT,oid INTEGER,v TEXT) WITHOUT ROWID",
        "INSERT INTO aliases VALUES('a','old',1,'first')",
        "INSERT INTO aliases VALUES('a','new',2,'second') ON CONFLICT(rowid) DO UPDATE SET _rowid_=excluded._rowid_,oid=aliases.oid+excluded.oid,v=rowid||excluded.v RETURNING rowid,_rowid_,oid,v",
        "SELECT * FROM aliases", "PRAGMA integrity_check",
    ], None);
}

#[test]
fn without_rowid_replace_constraint_priority_and_undo_match_sqlite() {
    let mut steps = Vec::new();
    for pk in ["IGNORE", "REPLACE"] {
        for unique in ["IGNORE", "REPLACE"] {
            for operation in [
                "INSERT INTO t VALUES('a','two')",
                "UPDATE t SET k='b',v='two' WHERE k='a'",
                "INSERT OR REPLACE INTO t VALUES('a','two')",
                "UPDATE OR REPLACE t SET k='b',v='two' WHERE k='a'",
            ] {
                steps.extend([
                    format!("CREATE TABLE t(k TEXT PRIMARY KEY ON CONFLICT {pk},v TEXT UNIQUE ON CONFLICT {unique}) WITHOUT ROWID"),
                    "CREATE INDEX by_v ON t(length(v))".into(),
                    "INSERT INTO t VALUES('a','one'),('b','two')".into(),
                    "BEGIN".into(),"SAVEPOINT s".into(),operation.into(),
                    "SELECT changes(),last_insert_rowid()".into(),"SELECT * FROM t ORDER BY k".into(),"PRAGMA integrity_check".into(),
                    "ROLLBACK TO s".into(),"RELEASE s".into(),"COMMIT".into(),"SELECT * FROM t ORDER BY k".into(),"DROP TABLE t".into(),
                ]);
            }
        }
    }
    for operation in ["INSERT OR REPLACE INTO t VALUES('a','two',1),('fresh','three',-1)", "UPDATE OR REPLACE t SET k=CASE k WHEN 'a' THEN 'b' ELSE k END,checked=CASE k WHEN 'c' THEN -1 ELSE 1 END"] {
        steps.extend([
            "CREATE TABLE t(k TEXT PRIMARY KEY,v TEXT UNIQUE,checked INTEGER CHECK(checked>0)) WITHOUT ROWID".into(),
            "INSERT INTO t VALUES('a','one',1),('b','two',1),('c','three',1)".into(),"BEGIN".into(),"INSERT INTO t VALUES('pending','kept',1)".into(),operation.into(),
            "SELECT changes(),last_insert_rowid()".into(),"SELECT * FROM t ORDER BY k".into(),"PRAGMA integrity_check".into(),"COMMIT".into(),"DROP TABLE t".into(),
        ]);
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn without_rowid_replace_typed_keys_triggers_and_returning_match_sqlite() {
    compare(&[
        "CREATE TABLE t(v INTEGER UNIQUE,a TEXT,b INTEGER,PRIMARY KEY(b DESC,a COLLATE NOCASE)) WITHOUT ROWID",
        "CREATE INDEX by_a ON t(a COLLATE BINARY)","CREATE TABLE audit(v TEXT)",
        "CREATE TRIGGER deleted AFTER DELETE ON t BEGIN INSERT INTO audit VALUES('delete:'||old.a); END",
        "CREATE TRIGGER inserted AFTER INSERT ON t BEGIN INSERT INTO audit VALUES('insert:'||new.a); END",
        "CREATE TRIGGER updated AFTER UPDATE ON t BEGIN INSERT INTO audit VALUES('update:'||new.a); END",
        "INSERT INTO t VALUES(1,'001',1),(2,'002',2),(3,'003',3)","DELETE FROM audit",
        "REPLACE INTO t VALUES('2','001',1) RETURNING a,b,v,typeof(a),typeof(b),typeof(v)",
        "SELECT changes(),last_insert_rowid()","SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a",
        "UPDATE OR REPLACE t SET a='003',b=3 WHERE b=1 RETURNING a,b,v",
        "SELECT changes(),last_insert_rowid()","SELECT * FROM audit ORDER BY rowid","PRAGMA integrity_check",
        "INSERT OR REPLACE INTO t VALUES(9,'003',3) ON CONFLICT(b,a) DO NOTHING","SELECT * FROM t",
        "CREATE TABLE strict_t(v INTEGER NOT NULL DEFAULT 7,k TEXT PRIMARY KEY CHECK(length(k)=3)) STRICT, WITHOUT ROWID",
        "REPLACE INTO strict_t VALUES(NULL,'001')","REPLACE INTO strict_t VALUES(9,'x')",
        "SELECT k,v,typeof(k),typeof(v) FROM strict_t","PRAGMA integrity_check",
    ],None);
}

#[test]
fn without_rowid_foreign_key_actions_and_permuted_keys_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for action in [
        "NO ACTION",
        "RESTRICT",
        "CASCADE",
        "SET NULL",
        "SET DEFAULT",
    ] {
        for operation in [
            "UPDATE p SET a='Moved',b=3 WHERE b=1",
            "DELETE FROM p WHERE b=1",
        ] {
            steps.extend([
                "PRAGMA foreign_keys=ON".into(),
                "CREATE TABLE p(a TEXT COLLATE NOCASE,b INTEGER,PRIMARY KEY(b DESC,a)) WITHOUT ROWID".into(),
                format!("CREATE TABLE c(k TEXT PRIMARY KEY,x TEXT DEFAULT 'Fallback',y INTEGER DEFAULT 9,FOREIGN KEY(x,y) REFERENCES p(a,b) ON UPDATE {action} ON DELETE {action}) WITHOUT ROWID"),
                "CREATE INDEX by_parent ON c(y,x COLLATE NOCASE)".into(),
                "INSERT INTO p VALUES('One',1),('Two',2),('Fallback',9)".into(),
                "INSERT INTO c VALUES('first','one',1),('second','Two',2)".into(),
                "BEGIN".into(),"SAVEPOINT s".into(),operation.into(),
                "SELECT * FROM p ORDER BY b".into(),"SELECT * FROM c INDEXED BY by_parent ORDER BY k".into(),
                "PRAGMA foreign_key_check".into(),"PRAGMA integrity_check".into(),
                "ROLLBACK TO s".into(),"RELEASE s".into(),"COMMIT".into(),
                "SELECT * FROM c ORDER BY k".into(),"PRAGMA foreign_keys=OFF".into(),"DROP TABLE c".into(),"DROP TABLE p".into(),
            ]);
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn without_rowid_deferred_foreign_keys_and_drop_undo_match_sqlite() {
    compare(&[
        "PRAGMA foreign_keys=ON", "CREATE TABLE p(a TEXT,b INTEGER,PRIMARY KEY(b DESC,a)) WITHOUT ROWID",
        "CREATE TABLE c(k TEXT PRIMARY KEY,x TEXT,y INTEGER,FOREIGN KEY(x,y) REFERENCES p(a,b) DEFERRABLE INITIALLY DEFERRED) WITHOUT ROWID",
        "SAVEPOINT outer_tx", "INSERT INTO c VALUES('first','one',1)", "RELEASE outer_tx",
        "PRAGMA foreign_key_check", "SAVEPOINT inner_tx", "INSERT INTO c VALUES('discarded','missing',2)",
        "ROLLBACK TO inner_tx", "RELEASE inner_tx", "INSERT INTO p VALUES('one',1)", "RELEASE outer_tx",
        "BEGIN", "DELETE FROM p", "COMMIT", "PRAGMA foreign_key_check", "DELETE FROM c", "COMMIT",
        "SELECT count(*) FROM c", "INSERT INTO p VALUES('one',1)", "INSERT INTO c VALUES('kept','one',1)",
        "BEGIN", "SAVEPOINT s", "DROP TABLE p", "PRAGMA foreign_key_check", "COMMIT", "ROLLBACK TO s", "RELEASE s", "COMMIT",
        "SELECT * FROM p", "SELECT * FROM c", "PRAGMA foreign_key_check", "PRAGMA integrity_check",
        "BEGIN", "DROP TABLE p", "DROP TABLE c", "COMMIT", "SELECT count(*) FROM sqlite_schema",
    ],None);
}

#[test]
fn without_rowid_drop_cascades_and_replace_rechecks_match_sqlite() {
    let mut steps=vec![
        "PRAGMA foreign_keys=ON".to_string(),"CREATE TABLE audit(n INTEGER)".into(),
        "CREATE TABLE p(k TEXT PRIMARY KEY,v TEXT) WITHOUT ROWID".into(),"CREATE INDEX by_v ON p(v)".into(),
        "CREATE TABLE c(k TEXT PRIMARY KEY,pid TEXT REFERENCES p ON DELETE CASCADE) WITHOUT ROWID".into(),
        "CREATE TRIGGER dc AFTER DELETE ON c BEGIN INSERT INTO audit SELECT count(*) FROM p INDEXED BY by_v; END".into(),
        "INSERT INTO p VALUES('a','one'),('b','two')".into(),"INSERT INTO c VALUES('ca','a'),('cb','b')".into(),
        "INSERT INTO audit VALUES(99)".into(),"SELECT changes(),total_changes()".into(),"BEGIN".into(),"SAVEPOINT s".into(),
        "DROP TABLE p".into(),"SELECT changes(),total_changes()".into(),"SELECT * FROM audit ORDER BY rowid".into(),
        "ROLLBACK TO s".into(),"RELEASE s".into(),"COMMIT".into(),"SELECT * FROM p".into(),"SELECT * FROM c".into(),
        "DROP TABLE p".into(),"DROP TABLE c".into(),"DROP TABLE audit".into(),
    ];
    for operation in [
        "REPLACE INTO p VALUES('b','new')",
        "UPDATE OR REPLACE p SET k='b' WHERE k='a'",
        "UPDATE p SET k='b' WHERE k='a'",
    ] {
        steps.extend([
            "CREATE TABLE p(k TEXT PRIMARY KEY ON CONFLICT REPLACE,v TEXT) WITHOUT ROWID".into(),
            "CREATE TABLE c(k TEXT PRIMARY KEY,pid TEXT REFERENCES p ON DELETE CASCADE) WITHOUT ROWID".into(),
            "CREATE TRIGGER recreate AFTER DELETE ON c BEGIN INSERT INTO p VALUES('b','trigger'); END".into(),
            "INSERT INTO p VALUES('a','one'),('b','two')".into(),"INSERT INTO c VALUES('child','b')".into(),
            "BEGIN".into(),"INSERT INTO p VALUES('pending','kept')".into(),operation.into(),
            "SELECT * FROM p ORDER BY k".into(),"SELECT * FROM c".into(),"COMMIT".into(),"PRAGMA foreign_key_check".into(),"PRAGMA integrity_check".into(),
            "PRAGMA foreign_keys=OFF".into(),"DROP TABLE c".into(),"DROP TABLE p".into(),"PRAGMA foreign_keys=ON".into(),
        ]);
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn drop_foreign_key_counts_and_statement_undo_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for suffix in ["", " WITHOUT ROWID"] {
        for (action, explicit) in [
            ("NO ACTION", true),
            ("RESTRICT", true),
            ("NO ACTION DEFERRABLE INITIALLY DEFERRED", false),
        ] {
            steps.extend([
                "PRAGMA foreign_keys=ON".into(),
                format!("CREATE TABLE p(k INTEGER PRIMARY KEY){suffix}"),
                format!("CREATE TABLE c(k INTEGER PRIMARY KEY,pid INTEGER REFERENCES p ON DELETE {action}){suffix}"),
                "CREATE TABLE audit(n INTEGER)".into(),
                "INSERT INTO p VALUES(1),(2),(3)".into(),
                "INSERT INTO c VALUES(1,1),(2,2),(3,3)".into(),
                "INSERT INTO audit VALUES(99),(100)".into(),
            ]);
            if explicit {
                steps.push("BEGIN".into());
            }
            steps.extend([
                "SELECT changes(),total_changes()".into(),
                "DROP TABLE p".into(),
                "SELECT changes(),total_changes()".into(),
                "SELECT * FROM p ORDER BY k".into(),
                "SELECT * FROM c ORDER BY k".into(),
            ]);
            if explicit {
                steps.push("COMMIT".into());
            }
            steps.extend([
                "PRAGMA foreign_key_check".into(),
                "PRAGMA foreign_keys=OFF".into(),
                "DROP TABLE c".into(),
                "DROP TABLE p".into(),
                "DROP TABLE audit".into(),
            ]);
        }
        for rows in [0, 3] {
            steps.extend([
                "PRAGMA foreign_keys=ON".into(),
                format!("CREATE TABLE p(k INTEGER PRIMARY KEY){suffix}"),
                format!("CREATE TABLE c(k INTEGER PRIMARY KEY,pid INTEGER REFERENCES p DEFERRABLE INITIALLY DEFERRED){suffix}"),
                "CREATE TABLE other(k INTEGER PRIMARY KEY,pid INTEGER REFERENCES p DEFERRABLE INITIALLY DEFERRED)".into(),
                "CREATE TABLE audit(n INTEGER)".into(), "INSERT INTO p VALUES(1)".into(),
            ]);
            if rows > 0 {
                steps.push("INSERT INTO c VALUES(1,1),(2,1),(3,1)".into());
            }
            steps.extend([
                "BEGIN".into(),
                "INSERT INTO other VALUES(1,9)".into(),
                "INSERT INTO audit VALUES(99),(100)".into(),
                "SELECT changes(),total_changes()".into(),
                "SAVEPOINT s".into(),
                "DROP TABLE c".into(),
                "SELECT changes(),total_changes()".into(),
                "PRAGMA foreign_key_check".into(),
                "ROLLBACK TO s".into(),
                "RELEASE s".into(),
                "SELECT count(*) FROM c".into(),
                "DELETE FROM other".into(),
                "COMMIT".into(),
                "SELECT changes(),total_changes()".into(),
                "PRAGMA foreign_key_check".into(),
                "PRAGMA foreign_keys=OFF".into(),
                "DROP TABLE other".into(),
                "DROP TABLE c".into(),
                "DROP TABLE p".into(),
                "DROP TABLE audit".into(),
            ]);
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}
#[test]
fn recursive_trigger_chains_and_change_counts_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for suffix in ["", " WITHOUT ROWID"] {
        for flag in ["OFF", "ON"] {
            steps.extend([
                format!("PRAGMA recursive_triggers={flag}"),
                format!("CREATE TABLE t(k INTEGER PRIMARY KEY,n INTEGER){suffix}"),
                "CREATE TABLE audit(k INTEGER,n INTEGER,event TEXT)".into(),
                "CREATE TRIGGER ai AFTER INSERT ON t WHEN NEW.n<3 BEGIN INSERT INTO audit VALUES(NEW.k,NEW.n,'i'); INSERT INTO t VALUES(NEW.k+1,NEW.n+1); END".into(),
                "CREATE TRIGGER au AFTER UPDATE ON t WHEN NEW.n<3 BEGIN INSERT INTO audit VALUES(OLD.k,OLD.n,'u'); UPDATE t SET n=n+1 WHERE k=NEW.k; END".into(),
                "CREATE TRIGGER ad AFTER DELETE ON t WHEN OLD.k<3 BEGIN INSERT INTO audit VALUES(OLD.k,OLD.n,'d'); DELETE FROM t WHERE k=OLD.k+1; END".into(),
                "BEGIN".into(), "INSERT INTO t VALUES(1,1)".into(),
                "SELECT * FROM t ORDER BY k".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                "SELECT changes(),total_changes(),last_insert_rowid()".into(),
                "SAVEPOINT s".into(), "UPDATE t SET n=0 WHERE k=1".into(),
                "SELECT * FROM t ORDER BY k".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                "SELECT changes(),total_changes(),last_insert_rowid()".into(),
                "ROLLBACK TO s".into(), "RELEASE s".into(), "DELETE FROM t WHERE k=1".into(),
                "SELECT * FROM t ORDER BY k".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                "SELECT changes(),total_changes(),last_insert_rowid()".into(), "COMMIT".into(),
                "PRAGMA integrity_check".into(), "DROP TABLE t".into(), "DROP TABLE audit".into(),
            ]);
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn recursive_trigger_raise_policies_and_undo_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for suffix in ["", " WITHOUT ROWID"] {
        for policy in ["ABORT,'stop'", "FAIL,'stop'", "ROLLBACK,'stop'", "IGNORE"] {
            steps.extend([
                "PRAGMA recursive_triggers=ON".into(),
                format!("CREATE TABLE t(k INTEGER PRIMARY KEY){suffix}"),
                "CREATE TABLE kept(k INTEGER)".into(), "CREATE TABLE audit(k INTEGER)".into(),
                "INSERT INTO t VALUES(-1)".into(),
                format!("CREATE TRIGGER ai AFTER INSERT ON t WHEN NEW.k>=0 AND NEW.k<4 BEGIN INSERT INTO audit VALUES(NEW.k); INSERT INTO t VALUES(NEW.k+1); SELECT RAISE({policy}) WHERE NEW.k=3; END"),
                "BEGIN".into(), "INSERT INTO kept VALUES(7)".into(), "INSERT INTO t VALUES(1)".into(),
                "SELECT * FROM t ORDER BY k".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                "SELECT * FROM kept".into(), "SELECT changes(),total_changes(),last_insert_rowid()".into(),
                "ROLLBACK".into(), "SELECT * FROM t ORDER BY k".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                "PRAGMA recursive_triggers=OFF".into(), "INSERT INTO t VALUES(10)".into(),
                "SELECT * FROM t ORDER BY k".into(), "PRAGMA integrity_check".into(),
                "DROP TABLE t".into(), "DROP TABLE audit".into(), "DROP TABLE kept".into(),
            ]);
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn recursive_replace_cursor_pins_and_statement_counts_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for suffix in ["", " WITHOUT ROWID"] {
        for update in ["k=2,v='new'", "v='b'"] {
            for timing in ["BEFORE", "AFTER"] {
                for body in [
                    "INSERT INTO t VALUES(100,'x',0)",
                    "UPDATE OR IGNORE t SET w=w+1 WHERE k=99",
                    "DELETE FROM t WHERE k=99",
                    "INSERT INTO audit SELECT k FROM t ORDER BY k",
                    "SELECT RAISE(IGNORE)",
                ] {
                    steps.extend([
                        "PRAGMA recursive_triggers=ON".into(),
                        format!("CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE,w INTEGER){suffix}"),
                        "CREATE TABLE audit(k INTEGER)".into(), "CREATE TABLE kept(k INTEGER)".into(),
                        "INSERT INTO t VALUES(1,'a',10),(2,'b',20),(99,'z',0)".into(),
                        format!("CREATE TRIGGER td {timing} DELETE ON t WHEN OLD.k=2 BEGIN INSERT INTO audit VALUES(-1); {body}; END"),
                        "BEGIN".into(), "INSERT INTO kept VALUES(7)".into(), "SAVEPOINT s".into(),
                        format!("UPDATE OR REPLACE t SET {update} WHERE k=1"),
                        "SELECT * FROM t ORDER BY v".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                        "SELECT * FROM kept".into(), "SELECT changes(),total_changes(),last_insert_rowid()".into(),
                        "PRAGMA integrity_check".into(), "ROLLBACK TO s".into(), "RELEASE s".into(),
                        "UPDATE t SET w=w+1 WHERE k=99".into(), "COMMIT".into(),
                        "SELECT * FROM t ORDER BY k".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                        "DROP TABLE t".into(), "DROP TABLE audit".into(), "DROP TABLE kept".into(),
                    ]);
                }
            }
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn recursive_trigger_foreign_key_cycles_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for suffix in ["", " WITHOUT ROWID"] {
        for flag in ["OFF", "ON"] {
            steps.extend([
                "PRAGMA foreign_keys=ON".into(), format!("PRAGMA recursive_triggers={flag}"),
                format!("CREATE TABLE t(k INTEGER PRIMARY KEY,p INTEGER REFERENCES t(k) ON DELETE CASCADE){suffix}"),
                "CREATE TABLE audit(k INTEGER)".into(),
                "INSERT INTO t VALUES(1,NULL),(2,1),(3,2),(4,NULL),(5,4),(6,5)".into(),
                "CREATE TRIGGER td AFTER DELETE ON t WHEN OLD.k IN (3,6) BEGIN INSERT INTO audit VALUES(OLD.k); DELETE FROM t WHERE k=5; END".into(),
                "BEGIN".into(), "SAVEPOINT s".into(), "DELETE FROM t WHERE k=1".into(),
                "SELECT * FROM t ORDER BY k".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                "SELECT changes(),total_changes()".into(), "PRAGMA foreign_key_check".into(),
                "ROLLBACK TO s".into(), "RELEASE s".into(), "DELETE FROM t WHERE k=1".into(),
                "COMMIT".into(), "SELECT * FROM t ORDER BY k".into(), "SELECT * FROM audit ORDER BY rowid".into(),
                "PRAGMA integrity_check".into(), "DROP TABLE t".into(), "DROP TABLE audit".into(),
            ]);
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}
#[test]
fn view_trigger_row_images_returning_and_change_counts_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for suffix in ["", " WITHOUT ROWID"] {
        steps.extend([
            format!("CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE,n INTEGER){suffix}"),
            "CREATE TABLE audit(event TEXT,k INTEGER,oldn INTEGER,newn INTEGER)".into(),
            "CREATE VIEW v AS SELECT k,v,n FROM t".into(),
            "CREATE TRIGGER vi INSTEAD OF INSERT ON v BEGIN INSERT INTO t VALUES(NEW.k,NEW.v,NEW.n); INSERT INTO audit VALUES('i',NEW.k,NULL,NEW.n); END".into(),
            "CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN INSERT INTO audit VALUES('u',OLD.k,OLD.n,NEW.n); UPDATE t SET k=NEW.k,v=NEW.v,n=NEW.n WHERE k=OLD.k; END".into(),
            "CREATE TRIGGER vd INSTEAD OF DELETE ON v BEGIN INSERT INTO audit VALUES('d',OLD.k,OLD.n,NULL); DELETE FROM t WHERE k=OLD.k; END".into(),
            "INSERT INTO v VALUES(1,'a',10),(2,'b',20),(3,'c',30) RETURNING k,v,n".into(),
            "SELECT changes(),total_changes(),last_insert_rowid()".into(),
            "BEGIN".into(),"SAVEPOINT s".into(),
            "UPDATE v SET k=k+10,n=n+1 WHERE k<3 RETURNING k,n".into(),
            "UPDATE v SET n=src.n FROM (SELECT 11 k,100 n UNION ALL SELECT 11,100 UNION ALL SELECT 12,200) src WHERE v.k=src.k RETURNING k,n".into(),
            "DELETE FROM v WHERE k=3 RETURNING k,v,n".into(),
            "SELECT * FROM t ORDER BY k".into(),"SELECT * FROM audit ORDER BY rowid".into(),
            "SELECT changes(),total_changes(),last_insert_rowid()".into(),
            "ROLLBACK TO s".into(),"RELEASE s".into(),"COMMIT".into(),
            "SELECT * FROM t ORDER BY k".into(),"SELECT * FROM audit ORDER BY rowid".into(),
            "INSERT INTO v SELECT k+10,v||'!',n FROM v RETURNING k,v,n".into(),
            "SELECT * FROM t ORDER BY k".into(),"SELECT changes(),total_changes(),last_insert_rowid()".into(),
            "PRAGMA integrity_check".into(),"DROP VIEW v".into(),"DROP TABLE t".into(),"DROP TABLE audit".into(),
        ]);
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn view_trigger_error_policies_preserve_sqlite_statement_boundaries() {
    let mut steps = Vec::<String>::new();
    for suffix in ["", " WITHOUT ROWID"] {
        for operation in ["insert", "update", "update-from", "delete"] {
            for policy in ["ABORT,'stop'", "FAIL,'stop'", "ROLLBACK,'stop'", "IGNORE"] {
                let (event, image, body, statement) = match operation {
                    "insert" => (
                        "INSERT",
                        "NEW",
                        "INSERT INTO t VALUES(NEW.k,NEW.n);",
                        "INSERT INTO v VALUES(1,11),(2,22),(3,33) RETURNING k,n",
                    ),
                    "update" => (
                        "UPDATE",
                        "OLD",
                        "UPDATE t SET n=NEW.n WHERE k=OLD.k;",
                        "UPDATE v SET n=n+1 RETURNING k,n",
                    ),
                    "update-from" => (
                        "UPDATE",
                        "OLD",
                        "UPDATE t SET n=NEW.n WHERE k=OLD.k;",
                        "UPDATE v SET n=src.n FROM (SELECT 91 n) src RETURNING k,n",
                    ),
                    "delete" => (
                        "DELETE",
                        "OLD",
                        "DELETE FROM t WHERE k=OLD.k;",
                        "DELETE FROM v RETURNING k,n",
                    ),
                    _ => unreachable!(),
                };
                steps.extend([
                    format!("CREATE TABLE t(k INTEGER PRIMARY KEY,n INTEGER){suffix}"),
                    "CREATE TABLE audit(k INTEGER,n INTEGER)".into(),
                    "CREATE TABLE kept(k INTEGER)".into(),
                    "CREATE VIEW v AS SELECT k,n FROM t".into(),
                ]);
                if operation != "insert" {
                    steps.push("INSERT INTO t VALUES(1,10),(2,20),(3,30)".into());
                }
                steps.extend([
                    format!("CREATE TRIGGER vt INSTEAD OF {event} ON v BEGIN INSERT INTO audit VALUES({image}.k,{image}.n); {body} SELECT RAISE({policy}) WHERE {image}.k=2; END"),
                    "BEGIN".into(),"INSERT INTO kept VALUES(7)".into(),"SAVEPOINT s".into(),statement.into(),
                    "SELECT * FROM t ORDER BY k".into(),"SELECT * FROM audit ORDER BY rowid".into(),"SELECT * FROM kept".into(),
                    "SELECT changes(),total_changes(),last_insert_rowid()".into(),
                    "ROLLBACK".into(),"SELECT * FROM t ORDER BY k".into(),"SELECT * FROM audit ORDER BY rowid".into(),"SELECT * FROM kept".into(),
                    "PRAGMA integrity_check".into(),"DROP VIEW v".into(),"DROP TABLE t".into(),"DROP TABLE audit".into(),"DROP TABLE kept".into(),
                ]);
            }
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn view_trigger_schema_changes_and_correlated_filters_match_sqlite() {
    let steps=[
        "CREATE TABLE t(k INTEGER PRIMARY KEY,n INTEGER)","INSERT INTO t VALUES(1,10),(2,20),(3,30)","CREATE TABLE audit(k,n)",
        "CREATE VIEW v AS SELECT k,n FROM t",
        "CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN INSERT INTO audit VALUES(OLD.k,OLD.n); UPDATE t SET n=NEW.n WHERE k=OLD.k; END",
        "ALTER TABLE t RENAME COLUMN n TO number",
        "SELECT type,name,sql FROM sqlite_schema ORDER BY name",
        "BEGIN","SAVEPOINT s","DROP VIEW v","ROLLBACK TO s","RELEASE s",
        "UPDATE v SET n=n+1 WHERE EXISTS(SELECT 1 FROM t src WHERE src.k=v.k AND src.n>10) RETURNING k,n",
        "SELECT * FROM audit ORDER BY rowid","COMMIT",
        "DROP VIEW v","SELECT name FROM sqlite_schema WHERE type='trigger'",
        "CREATE VIEW v(k,n) AS SELECT k,n FROM t",
        "CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN UPDATE t SET n=NEW.n WHERE k=OLD.k; END",
        "ALTER TABLE t RENAME COLUMN n TO number","UPDATE v SET n=0 WHERE k=1 RETURNING k,n",
        "SELECT * FROM t ORDER BY k","PRAGMA integrity_check",
    ];
    compare(&steps, None);
}
#[test]
fn temp_tables_schema_and_savepoints_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for mode in ["MEMORY", "FILE"] {
        steps.extend([
            format!("PRAGMA temp_store={mode}"),
            "CREATE TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE)".into(),
            "INSERT INTO main.t VALUES(1,'main')".into(),
            "SAVEPOINT outer".into(),
            "CREATE TEMP TABLE discarded(k)".into(),
            "INSERT INTO discarded VALUES(1)".into(),
            "ROLLBACK TO outer".into(),
            "RELEASE outer".into(),
            "SELECT name FROM temp.sqlite_schema ORDER BY name".into(),
            "CREATE TEMP TABLE t(k INTEGER PRIMARY KEY,v TEXT UNIQUE)".into(),
            "CREATE INDEX temp.by_v ON t(v DESC)".into(),
            "INSERT INTO t VALUES(2,'a'),(3,'b')".into(),
            "BEGIN".into(),
            "SAVEPOINT s".into(),
            "UPDATE t SET v=v||'!' RETURNING k,v".into(),
            "INSERT INTO t VALUES(4,'c'),(5,'b!')".into(),
            "SELECT * FROM t ORDER BY k".into(),
            "ALTER TABLE t ADD COLUMN n INTEGER DEFAULT 9".into(),
            "SELECT * FROM t ORDER BY k".into(),
            "DROP TABLE t".into(),
            "ROLLBACK TO s".into(),
            "RELEASE s".into(),
            "COMMIT".into(),
            "SELECT * FROM t ORDER BY k".into(),
            "SELECT * FROM main.t ORDER BY k".into(),
            "SELECT name,type,tbl_name FROM temp.sqlite_schema ORDER BY name".into(),
            "SELECT changes(),total_changes(),last_insert_rowid()".into(),
            "DROP TABLE temp.t".into(),
            "DROP TABLE main.t".into(),
        ]);
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn temp_cross_schema_trigger_errors_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for mode in ["MEMORY", "FILE"] {
        for suffix in ["", " WITHOUT ROWID"] {
            for target in ["main.t", "temp.s"] {
                for policy in ["ABORT,'stop'", "FAIL,'stop'", "ROLLBACK,'stop'", "IGNORE"] {
                    let destination = if target == "main.t" { "s" } else { "t" };
                    steps.extend([
                        format!("PRAGMA temp_store={mode}"),
                        format!("CREATE TABLE t(k INTEGER PRIMARY KEY){suffix}"),
                        format!("CREATE TEMP TABLE s(k INTEGER PRIMARY KEY){suffix}"),
                        "CREATE TABLE kept(k)".into(),
                        format!("CREATE TEMP TRIGGER ai AFTER INSERT ON {target} BEGIN INSERT INTO {destination} VALUES(NEW.k); SELECT RAISE({policy}) WHERE NEW.k=2; END"),
                        "BEGIN".into(),"INSERT INTO kept VALUES(7)".into(),"SAVEPOINT before_rows".into(),
                        format!("INSERT INTO {target} VALUES(1),(2),(3) RETURNING k"),
                        "SELECT * FROM main.t ORDER BY k".into(),"SELECT * FROM temp.s ORDER BY k".into(),"SELECT * FROM kept".into(),
                        "SELECT changes(),total_changes(),last_insert_rowid()".into(),
                        "ROLLBACK".into(),
                        "SELECT * FROM main.t ORDER BY k".into(),"SELECT * FROM temp.s ORDER BY k".into(),"SELECT * FROM kept".into(),
                        "DROP TRIGGER ai".into(),"DROP TABLE temp.s".into(),"DROP TABLE main.t".into(),"DROP TABLE kept".into(),
                    ]);
                }
            }
        }
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn temp_schema_failures_and_store_changes_match_sqlite() {
    let mut steps = Vec::<String>::new();
    for mode in ["MEMORY", "FILE"] {
        steps.extend([
            format!("PRAGMA temp_store={mode}"),
            "CREATE TABLE kept(k)".into(),
            "CREATE TEMP TABLE s(k)".into(),
            "INSERT INTO s VALUES(1),(1)".into(),
            "BEGIN".into(),
            "INSERT INTO kept VALUES(9)".into(),
            "CREATE TEMP TABLE failed AS SELECT abs(-9223372036854775808) AS k".into(),
            "CREATE UNIQUE INDEX temp.bad ON s(k)".into(),
            "SELECT name,type FROM temp.sqlite_schema ORDER BY name".into(),
            "SELECT * FROM s ORDER BY k".into(),
            "SELECT * FROM kept".into(),
            "COMMIT".into(),
            "BEGIN".into(),
            "PRAGMA temp_store=DEFAULT".into(),
            "ROLLBACK".into(),
            "SELECT * FROM s ORDER BY k".into(),
            "PRAGMA temp_store=DEFAULT".into(),
            "SELECT name,type FROM temp.sqlite_schema ORDER BY name".into(),
            "SELECT * FROM kept".into(),
            "DROP TABLE kept".into(),
        ]);
    }
    compare(&steps.iter().map(String::as_str).collect::<Vec<_>>(), None);
}

#[test]
fn stored_create_text_and_temp_metadata_match_sqlite() {
    compare(&[
        "/* prefix */ create table main.\"t q\"(k INTEGER PRIMARY KEY,n INTEGER)",
        "create index main.ix on \"t q\"(n DESC) /* tail */  ;",
        "create view main.v AS select k,n from \"t q\" /* keep */",
        "create trigger main.vi instead of insert on v begin insert into \"t q\" values(new.k,new.n); end /* discard */",
        "SELECT name,hex(sql) FROM sqlite_schema ORDER BY name",
        "INSERT INTO v VALUES(1,10)",
        "BEGIN", "SAVEPOINT s", "DROP VIEW v", "DROP INDEX ix",
        "ALTER TABLE \"t q\" ADD COLUMN extra TEXT",
        "ROLLBACK TO s", "RELEASE s", "COMMIT",
        "SELECT name,hex(sql) FROM sqlite_schema ORDER BY name",
        "PRAGMA temp_store=MEMORY",
        "create temporary table IF NOT EXISTS temp.[s q](a INTEGER PRIMARY KEY,b TEXT) without rowid",
        "create index temp.sx on [s q](b)",
        "create temporary view temp.sv AS SELECT a,b FROM [s q]",
        "CREATE TEMP TRIGGER st INSTEAD OF INSERT ON sv BEGIN INSERT INTO [s q] VALUES(NEW.a,NEW.b); END",
        "SELECT name,hex(sql) FROM temp.sqlite_schema ORDER BY name",
        "INSERT INTO sv VALUES(2,'private')",
        "PRAGMA temp.user_version=17", "PRAGMA temp.application_id=29",
        "PRAGMA temp.user_version", "PRAGMA temp.application_id",
        "PRAGMA main.user_version", "PRAGMA main.application_id",
        "PRAGMA temp.synchronous", "PRAGMA temp.locking_mode",
        "PRAGMA temp.wal_checkpoint", "PRAGMA temp.integrity_check",
        "SELECT * FROM sv", "SELECT * FROM v",
        "PRAGMA temp_store='file'", "PRAGMA temp_store",
        "SELECT name FROM temp.sqlite_schema ORDER BY name",
        "PRAGMA temp.user_version", "SELECT * FROM v",
    ], None);
}

#[test]
fn raw_text_records_and_index_comparisons_match_sqlite() {
    compare(&[
        "CREATE TABLE t(v TEXT COLLATE NOCASE)",
        "INSERT INTO t VALUES(CAST(x'FF' AS TEXT)),(CAST(x'610062' AS TEXT)),('A'),('a'),(CAST(x'410063' AS TEXT))",
        "CREATE INDEX by_value ON t(v)",
        "SELECT v,typeof(v),hex(v) FROM t ORDER BY v,rowid",
        "SELECT v FROM t INDEXED BY by_value WHERE v=CAST(x'FF' AS TEXT)",
        "SELECT v FROM t INDEXED BY by_value WHERE v=CAST(x'610062' AS TEXT) ORDER BY rowid",
        "BEGIN",
        "UPDATE t SET v=CAST(x'FE00' AS TEXT) WHERE rowid=1",
        "SELECT v FROM t ORDER BY v,rowid",
        "ROLLBACK",
        "SELECT v FROM t ORDER BY v,rowid",
    ], None);
}
