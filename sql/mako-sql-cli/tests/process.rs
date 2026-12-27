//! Owned SQL processes and durable files. No runtime runs in the test process.
use serde_json::{json, Value};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Fixture {
    root: PathBuf,
    generation: usize,
}
impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("mako-sql-cli-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut fixture = Self {
            root,
            generation: 0,
        };
        fixture.configure(true);
        fixture
    }
    fn configure(&mut self, create: bool) {
        let masstree = match std::env::var("MAKO_KV_HISTORY_ENGINE").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("rocksdb") => false,
            Ok("masstree") => true,
            value => panic!("invalid MAKO_KV_HISTORY_ENGINE: {value:?}"),
        };
        let config = json!({
            "owner":0,"nodes":1,"listen":"127.0.0.1:0","workers":4,
            "tables":[{"id":1,"name":"sql","kind":"governed","warehouse":false,"initial_owner":0,"access":"sql"}],
            "engine":{"kind":"rocksdb","directory":self.root.join("data"),"masstree":masstree},
            "persistence":{"directory":self.root.join("log"),"create":create,"sync_writes":true}
        });
        std::fs::write(
            self.root.join("node.json"),
            serde_json::to_vec_pretty(&config).unwrap(),
        )
        .unwrap();
    }
    fn spawn(&mut self, sql_options: bool, args: &[&str]) -> Shell {
        let generation = self.generation;
        self.generation += 1;
        let prefix = self.root.join(format!("process-{generation}"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_mako_sql"));
        command.arg("--config").arg(self.root.join("node.json"));
        if sql_options {
            command.args([
                "--table",
                "1",
                "--namespace",
                "00000000000000000000000000000001",
            ]);
        }
        command.args(args);
        std::fs::write(prefix.with_extension("command"), format!("{command:?}\n")).unwrap();
        Shell::spawn(command, prefix)
    }
    fn execute(&mut self, init: bool, sql: &str) -> Output {
        let mut args = vec!["--execute", sql];
        if init {
            args.push("--init");
        }
        self.spawn(true, &args).finish()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("preserving SQL CLI history at {}", self.root.display());
        } else {
            std::fs::remove_dir_all(&self.root).unwrap();
        }
    }
}
struct Shell {
    child: Child,
    events: Receiver<String>,
    reader: Option<JoinHandle<()>>,
    prefix: PathBuf,
    stopped: bool,
}
struct Output {
    status: ExitStatus,
    events: Vec<Value>,
    stderr: String,
}
impl Output {
    fn success(&self) {
        assert!(
            self.status.success(),
            "status={} stderr={} events={:?}",
            self.status,
            self.stderr,
            self.events
        );
    }
    fn rows(&self) -> Vec<Value> {
        self.events
            .iter()
            .filter(|e| e["type"] == "row")
            .map(|e| e["values"].clone())
            .collect()
    }
}
impl Shell {
    fn spawn(mut command: Command, prefix: PathBuf) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(File::create(prefix.with_extension("stderr")).unwrap())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, events) = mpsc::channel();
        let mut log = File::create(prefix.with_extension("stdout")).unwrap();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let line = line.unwrap();
                writeln!(log, "{line}").unwrap();
                let _ = send.send(line);
            }
        });
        Self {
            child,
            events,
            reader: Some(reader),
            prefix,
            stopped: false,
        }
    }
    fn next(&self) -> Value {
        let line = self
            .events
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|e| {
                panic!(
                    "SQL event: {e}; stderr={}",
                    std::fs::read_to_string(self.prefix.with_extension("stderr")).unwrap()
                )
            });
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("non-JSON stdout: {line}: {e}"))
    }
    fn ready(&self) {
        assert_eq!(self.next(), json!({"type":"ready"}));
    }
    fn send(&mut self, sql: &str) {
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.prefix.with_extension("stdin"))
            .unwrap();
        log.write_all(sql.as_bytes()).unwrap();
        let input = self.child.stdin.as_mut().unwrap();
        input.write_all(sql.as_bytes()).unwrap();
        input.flush().unwrap();
    }
    fn statement(&mut self, sql: &str) -> (Vec<Value>, bool) {
        self.send(&format!("{sql}\n"));
        let mut rows = Vec::new();
        loop {
            let event = self.next();
            match event["type"].as_str().unwrap() {
                "row" => rows.push(event["values"].clone()),
                "done" => return (rows, event["autocommit"].as_bool().unwrap()),
                other => panic!("unexpected SQL event: {other}"),
            }
        }
    }
    fn kill(mut self) {
        self.child.kill().unwrap();
        assert!(!self.child.wait().unwrap().success());
        self.stopped = true;
        self.reader.take().unwrap().join().unwrap();
    }
    fn finish(mut self) -> Output {
        self.child.stdin.take();
        let end = Instant::now() + Duration::from_secs(45);
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < end,
                "SQL child exit deadline; {}",
                self.prefix.display()
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        self.stopped = true;
        self.reader.take().unwrap().join().unwrap();
        let events = std::fs::read_to_string(self.prefix.with_extension("stdout"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        Output {
            status,
            events,
            stderr: std::fs::read_to_string(self.prefix.with_extension("stderr")).unwrap(),
        }
    }
}
impl Drop for Shell {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[test]
fn batch_sql_reopens_with_typed_rows_and_duplicate_column_names() {
    let mut f = Fixture::new();
    f.execute(true,"CREATE TABLE t(id INTEGER PRIMARY KEY,value TEXT UNIQUE); CREATE INDEX values_idx ON t(value DESC); INSERT INTO t VALUES(1,'a;b'),(2,'c');").success();
    f.configure(false);
    let out=f.execute(false,"SELECT id AS same,value AS same,NULL,X'00ff',1e999,-1e999 FROM t INDEXED BY values_idx ORDER BY value DESC;");
    out.success();
    assert_eq!(
        out.rows(),
        vec![
            json!([2,"c",null,{"blob":"00ff"},{"real":"+Infinity"},{"real":"-Infinity"}]),
            json!([1,"a;b",null,{"blob":"00ff"},{"real":"+Infinity"},{"real":"-Infinity"}])
        ]
    );
    let columns = out.events.iter().find(|e| e["type"] == "row").unwrap()["columns"]
        .as_array()
        .unwrap();
    assert_eq!(&columns[..2], &[json!("same"), json!("same")]);
}

#[test]
fn multiline_input_preserves_strings_comments_and_trigger_bodies() {
    let mut f = Fixture::new();
    let mut shell = f.spawn(true, &["--init"]);
    shell.ready();
    shell.statement("CREATE TABLE t(id INTEGER PRIMARY KEY,value TEXT);");
    shell.statement("CREATE TABLE audit(value TEXT);");
    shell.send("CREATE TRIGGER inserted AFTER INSERT ON t BEGIN\nINSERT INTO audit VALUES('prefix;');\nINSERT INTO audit VALUES(new.value);\nEND;\n");
    assert_eq!(shell.next()["type"], "done");
    assert!(
        shell
            .statement("-- outside ; comment\nINSERT INTO t VALUES(1,'inside;\nsecond line');")
            .1
    );
    let (rows, _) = shell.statement("SELECT value FROM audit ORDER BY rowid;");
    assert_eq!(
        rows,
        vec![json!(["prefix;"]), json!(["inside;\nsecond line"])]
    );
    shell.finish().success();
}

#[test]
fn killed_sql_process_recovers_commits_and_discards_private_rows_and_schema() {
    let mut f = Fixture::new();
    let mut shell = f.spawn(true, &["--init"]);
    shell.ready();
    shell.statement("CREATE TABLE t(id INTEGER PRIMARY KEY,value INTEGER);");
    shell.statement("INSERT INTO t VALUES(1,0);");
    assert!(!shell.statement("BEGIN;").1);
    shell.statement("UPDATE t SET value=11;");
    shell.statement("CREATE TABLE private_schema(value);");
    shell.kill();
    f.configure(false);
    let mut shell = f.spawn(true, &[]);
    shell.ready();
    assert_eq!(shell.statement("SELECT value FROM t;").0, vec![json!([0])]);
    assert_eq!(
        shell
            .statement("SELECT count(*) FROM sqlite_schema WHERE name='private_schema';")
            .0,
        vec![json!([0])]
    );
    shell.statement("BEGIN;");
    shell.statement("UPDATE t SET value=value+1;");
    assert!(shell.statement("COMMIT;").1);
    shell.kill();
    let out = f.execute(false, "SELECT value FROM t;");
    out.success();
    assert_eq!(out.rows(), vec![json!([1])]);
}

#[test]
fn eof_and_quit_roll_back_explicit_transactions() {
    let mut f = Fixture::new();
    f.execute(
        true,
        "CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES(1);",
    )
    .success();
    f.configure(false);
    for quit in [false, true] {
        let mut shell = f.spawn(true, &[]);
        shell.ready();
        shell.statement("BEGIN;");
        shell.statement("INSERT INTO t VALUES(2);");
        if quit {
            shell.send(".quit\nINSERT INTO t VALUES(3);\n");
        }
        shell.finish().success();
        let out = f.execute(false, "SELECT id FROM t ORDER BY id;");
        out.success();
        assert_eq!(out.rows(), vec![json!([1])]);
    }
}

#[test]
fn immediate_transactions_commit_reopen_and_roll_back_on_eof() {
    reserved_transactions_commit_reopen_and_roll_back_on_eof("BEGIN IMMEDIATE");
}

#[test]
fn exclusive_transactions_commit_reopen_and_roll_back_on_eof() {
    reserved_transactions_commit_reopen_and_roll_back_on_eof("BEGIN EXCLUSIVE");
}

#[test]
fn rollback_policy_creation_reopens_and_refuses_an_existing_policy_change() {
    let mut f = Fixture::new();
    let initial = f.spawn(true, &["--init", "--journal-policy", "delete", "--execute",
        "PRAGMA journal_mode; CREATE TABLE t(id INTEGER PRIMARY KEY); BEGIN EXCLUSIVE; INSERT INTO t VALUES(1); COMMIT;"]).finish();
    initial.success();
    assert_eq!(initial.rows(), vec![json!(["delete"])]);
    f.configure(false);
    let reopened = f.execute(true, "PRAGMA journal_mode; SELECT id FROM t;");
    reopened.success();
    assert_eq!(reopened.rows(), vec![json!(["delete"]), json!([1])]);
    let mismatch = f
        .spawn(
            true,
            &[
                "--init",
                "--journal-policy",
                "wal",
                "--execute",
                "INSERT INTO t VALUES(2);",
            ],
        )
        .finish();
    assert_eq!(mismatch.status.code(), Some(4));
    let mut shell = f.spawn(true, &[]);
    shell.ready();
    shell.statement("BEGIN EXCLUSIVE;");
    shell.statement("INSERT INTO t VALUES(3);");
    shell.finish().success();
    let out = f.execute(false, "PRAGMA journal_mode; SELECT id FROM t;");
    out.success();
    assert_eq!(out.rows(), vec![json!(["delete"]), json!([1])]);
}

fn reserved_transactions_commit_reopen_and_roll_back_on_eof(mode: &str) {
    let mut f = Fixture::new();
    let initial = f.execute(
        true,
        &format!("PRAGMA journal_mode; CREATE TABLE t(id INTEGER PRIMARY KEY); {mode}; INSERT INTO t VALUES(1); COMMIT;"),
    );
    initial.success();
    assert_eq!(initial.rows(), vec![json!(["wal"])]);
    f.configure(false);
    let mut shell = f.spawn(true, &[]);
    shell.ready();
    assert!(!shell.statement(&format!("{mode};")).1);
    shell.statement("INSERT INTO t VALUES(2);");
    shell.finish().success();
    let out = f.execute(
        false,
        &format!("{mode}; SELECT id FROM t ORDER BY id; COMMIT;"),
    );
    out.success();
    assert_eq!(out.rows(), vec![json!([1])]);
}

#[test]
fn first_sql_error_stops_the_batch_and_cleans_up_its_explicit_transaction() {
    let mut f = Fixture::new();
    let out=f.execute(true,"CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES(1); BEGIN; INSERT INTO t VALUES(2); SELECT * FROM absent; INSERT INTO t VALUES(3);");
    assert_eq!(out.status.code(), Some(4));
    assert!(out.stderr.contains("absent"));
    f.configure(false);
    let out = f.execute(false, "SELECT * FROM t;");
    out.success();
    assert_eq!(out.rows(), vec![json!([1])]);
}

#[test]
fn invalid_table_selection_and_arguments_create_no_storage() {
    let mut f = Fixture::new();
    let out = f
        .spawn(
            false,
            &[
                "--table",
                "2",
                "--namespace",
                "00000000000000000000000000000001",
                "--init",
            ],
        )
        .finish();
    assert_eq!(out.status.code(), Some(2));
    assert!(!f.root.join("data").exists());
    assert!(!f.root.join("log").exists());
    let out = f
        .spawn(false, &["--table", "1", "--namespace", "bad", "--init"])
        .finish();
    assert_eq!(out.status.code(), Some(2));
    assert!(!f.root.join("data").exists());
    let out = f
        .spawn(false, &["--resolve", "0:0:1:1", "--execute", "SELECT 1"])
        .finish();
    assert_eq!(out.status.code(), Some(2));
    assert!(!f.root.join("data").exists());
    for args in [
        vec!["--journal-policy", "delete"],
        vec!["--init", "--journal-policy", "invalid"],
    ] {
        let out = f.spawn(true, &args).finish();
        assert_eq!(out.status.code(), Some(2));
        assert!(!f.root.join("data").exists());
        assert!(!f.root.join("log").exists());
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_sql_commit_reply_resolves_after_process_exit_without_replaying() {
    let mut f = Fixture::new();
    let mut shell = f.spawn(true, &["--init"]);
    shell.ready();
    shell.statement("CREATE TABLE t(id INTEGER PRIMARY KEY,value INTEGER);");
    shell.statement("INSERT INTO t VALUES(1,0);");
    shell.statement("BEGIN;");
    shell.statement("UPDATE t SET value=value+1;");
    shell.send(".test_drop_commit_reply\n");
    assert_eq!(shell.next()["type"], "test_hook_armed");
    shell.send("COMMIT;\n");
    let out = shell.finish();
    assert_eq!(out.status.code(), Some(5), "{}", out.stderr);
    let error: Value = out
        .stderr
        .lines()
        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
        .find(|v| v["type"] == "error")
        .unwrap();
    assert_eq!(error["last_storage_error"]["kind"], "UnknownCommit");
    let id = error["last_storage_error"]["transaction"].as_str().unwrap();
    f.configure(false);
    for _ in 0..2 {
        let resolved = f.spawn(false, &["--resolve", id]).finish();
        resolved.success();
        assert_eq!(
            resolved.events,
            vec![json!({"type":"outcome","transaction":id,"outcome":"commit"})]
        );
    }
    let out = f.execute(false, "SELECT value FROM t;");
    out.success();
    assert_eq!(out.rows(), vec![json!([1])]);
}

#[test]
fn resolution_cannot_replace_missing_durable_authority_with_a_new_database() {
    let mut f = Fixture::new();
    let out = f.spawn(false, &["--resolve", "0:0:1:1"]).finish();
    assert!(!out.status.success());
    assert!(!f.root.join("data/CURRENT").exists());
    assert!(!f.root.join("data.mako/CURRENT").exists());
    assert!(!f.root.join("log/log/FORMAT").exists());
    assert!(!out.events.iter().any(|e| e["type"] == "outcome"));
}

#[test]
fn journal_policy_transitions_persist_across_processes_and_refuse_active_transactions() {
    let mut f = Fixture::new();
    let out = f.execute(true, "CREATE TABLE t(v); INSERT INTO t VALUES(1); PRAGMA journal_mode=DELETE; PRAGMA journal_mode=MEMORY;");
    out.success();
    assert_eq!(out.rows(), vec![json!(["delete"]), json!(["memory"])]);
    f.configure(false);
    let out = f.execute(
        false,
        "PRAGMA journal_mode; SELECT v FROM t; PRAGMA journal_mode=WAL; INSERT INTO t VALUES(2);",
    );
    out.success();
    assert_eq!(
        out.rows(),
        vec![json!(["delete"]), json!([1]), json!(["wal"])]
    );
    let out = f.execute(
        false,
        "BEGIN; PRAGMA journal_mode=DELETE; INSERT INTO t VALUES(99);",
    );
    assert_eq!(out.status.code(), Some(4));
    assert!(out
        .stderr
        .contains("cannot change out of wal mode from within a transaction"));
    let out = f.execute(false, "PRAGMA journal_mode; SELECT v FROM t ORDER BY v;");
    out.success();
    assert_eq!(out.rows(), vec![json!(["wal"]), json!([1]), json!([2])]);
}

#[test]
fn journal_off_remains_local_and_keeps_mako_durability_after_process_death() {
    let mut f = Fixture::new();
    let mut shell = f.spawn(true, &["--init"]);
    shell.ready();
    shell.statement("CREATE TABLE t(v);");
    assert_eq!(
        shell.statement("PRAGMA main.journal_mode('o');").0,
        vec![json!(["off"])]
    );
    shell.statement("INSERT INTO t VALUES(1);");
    shell.statement("BEGIN;");
    shell.statement("INSERT INTO t VALUES(99);");
    shell.statement("CREATE TABLE private_schema(v);");
    shell.kill();
    f.configure(false);
    let out = f.execute(false, "PRAGMA journal_mode; SELECT v FROM t; SELECT count(*) FROM sqlite_schema WHERE name='private_schema'; PRAGMA journal_mode='w'; PRAGMA journal_mode=mvcc;");
    out.success();
    assert_eq!(
        out.rows(),
        vec![
            json!(["delete"]),
            json!([1]),
            json!([0]),
            json!(["wal"]),
            json!(["wal"])
        ]
    );
    let out = f.execute(
        false,
        "PRAGMA journal_mode=''; PRAGMA journal_mode=OFF; INSERT INTO t VALUES(2);",
    );
    out.success();
    assert_eq!(out.rows(), vec![json!(["delete"]), json!(["off"])]);
    let out = f.execute(false, "PRAGMA journal_mode; SELECT v FROM t ORDER BY v;");
    out.success();
    assert_eq!(out.rows(), vec![json!(["delete"]), json!([1]), json!([2])]);
}

#[test]
fn constraint_errors_report_extended_codes_and_roll_back_batch_work() {
    let mut f = Fixture::new();
    f.execute(true,"PRAGMA foreign_keys=ON; CREATE TABLE t(id INTEGER PRIMARY KEY,k TEXT UNIQUE,n TEXT NOT NULL,c INTEGER CONSTRAINT positive CHECK(c>0)); INSERT INTO t VALUES(1,'key','n',1); CREATE TABLE marker(v); CREATE TABLE guarded(v); CREATE TRIGGER guard BEFORE INSERT ON guarded BEGIN SELECT RAISE(ABORT,'blocked'); END; CREATE TABLE strict_t(v INTEGER) STRICT; CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE child(v REFERENCES parent);").success();
    f.configure(false);
    let cases = [
        (
            "INSERT INTO t VALUES(1,'new','n',1)",
            1555,
            "UNIQUE constraint failed: t.id",
        ),
        (
            "INSERT INTO t VALUES(2,'key','n',1)",
            2067,
            "UNIQUE constraint failed: t.k",
        ),
        (
            "INSERT INTO t VALUES(2,'new',NULL,1)",
            1299,
            "NOT NULL constraint failed: t.n",
        ),
        (
            "INSERT INTO t VALUES(2,'new','n',0)",
            275,
            "CHECK constraint failed: positive",
        ),
        ("INSERT INTO guarded VALUES(1)", 1811, "blocked"),
        (
            "INSERT INTO strict_t VALUES('text')",
            3091,
            "cannot store TEXT value in INTEGER column strict_t.v",
        ),
        (
            "INSERT INTO child VALUES(42)",
            787,
            "FOREIGN KEY constraint failed",
        ),
    ];
    for (sql, code, message) in cases {
        let out=f.execute(false,&format!("PRAGMA foreign_keys=ON; BEGIN; INSERT INTO marker VALUES('private'); {sql}; COMMIT;"));
        assert_eq!(out.status.code(), Some(4));
        let error = out
            .stderr
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|v| v["type"] == "error")
            .unwrap();
        assert_eq!(error["sqlite_code"], code, "{sql}: {error}");
        assert_eq!(error["message"], message);
        assert!(
            error["last_storage_error"].is_null(),
            "SQL constraint must not invent an uncertain storage outcome"
        );
        let check=f.execute(false,"SELECT count(*) FROM marker; SELECT id,k,n,c FROM t; SELECT count(*) FROM guarded; SELECT count(*) FROM strict_t; SELECT count(*) FROM child;");
        check.success();
        assert_eq!(
            check.rows(),
            vec![
                json!([0]),
                json!([1, "key", "n", 1]),
                json!([0]),
                json!([0]),
                json!([0])
            ]
        );
    }
}

#[test]
fn raw_text_rows_preserve_bytes_and_storage_class_after_restart() {
    let mut f = Fixture::new();
    f.execute(true, "CREATE TABLE t(v TEXT); INSERT INTO t VALUES(CAST(x'610062' AS TEXT)),(CAST(x'61FF0062' AS TEXT)),(CAST(x'EDA0BD' AS TEXT)),('é');").success();
    f.configure(false);
    let out = f.execute(
        false,
        "SELECT v,typeof(v),hex(v),CAST(v AS BLOB) FROM t ORDER BY rowid;",
    );
    out.success();
    assert_eq!(
        out.rows(),
        vec![
            json!(["a\u{0000}b", "text", "610062", {"blob":"610062"}]),
            json!([{"text_hex":"61ff0062"}, "text", "61FF0062", {"blob":"61ff0062"}]),
            json!([{"text_hex":"eda0bd"}, "text", "EDA0BD", {"blob":"eda0bd"}]),
            json!(["é", "text", "C3A9", {"blob":"c3a9"}]),
        ]
    );
}
