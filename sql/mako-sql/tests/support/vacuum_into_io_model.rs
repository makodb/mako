//! Export destination failures through the public I/O registry and real SQL adapter.
use super::*;
use std::collections::BTreeMap;
use std::sync::{atomic::AtomicU64, atomic::Ordering, Mutex};
use turso_core::{
    io::FileSyncType, Buffer, Clock, Completion, CompletionError, File, MonotonicInstant,
    OpenFlags, WallClockInstant, IO,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Main,
    Wal,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Op {
    Open,
    Write,
    Sync,
    Truncate,
}
#[derive(Clone, Copy, Debug)]
enum Failure {
    Start,
    Complete,
    Short,
}
#[derive(Default)]
struct Events {
    counts: BTreeMap<(Kind, Op), usize>,
    fault: Option<(Kind, Op, usize, Failure)>,
    fired: bool,
    defer_writes: bool,
    pending: Vec<(Completion, Result<i32, CompletionError>)>,
}
impl Events {
    fn record(&mut self, kind: Kind, op: Op) -> Option<Failure> {
        let count = self.counts.entry((kind, op)).or_default();
        *count += 1;
        if let Some((k, o, n, failure)) = self.fault {
            if (kind, op, *count) == (k, o, n) {
                self.fired = true;
                return Some(failure);
            }
        }
        None
    }
}
struct ExportIo {
    inner: Arc<dyn IO>,
    path: String,
    events: Arc<Mutex<Events>>,
}
impl Clock for ExportIo {
    fn current_time_monotonic(&self) -> MonotonicInstant {
        self.inner.current_time_monotonic()
    }
    fn current_time_wall_clock(&self) -> WallClockInstant {
        self.inner.current_time_wall_clock()
    }
}
impl IO for ExportIo {
    fn open_file(
        &self,
        path: &str,
        flags: OpenFlags,
        direct: bool,
    ) -> turso_core::Result<Arc<dyn File>> {
        let kind = if path == self.path {
            Kind::Main
        } else if path == format!("{}-wal", self.path) {
            Kind::Wal
        } else {
            return self.inner.open_file(path, flags, direct);
        };
        if self.events.lock().unwrap().record(kind, Op::Open).is_some() {
            return Err(injected_error().into());
        }
        Ok(Arc::new(ExportFile {
            inner: self.inner.open_file(path, flags, direct)?,
            kind,
            events: self.events.clone(),
        }))
    }
    fn remove_file(&self, path: &str) -> turso_core::Result<()> {
        self.inner.remove_file(path)
    }
    fn is_memory(&self) -> bool {
        self.inner.is_memory()
    }
    fn step(&self) -> turso_core::Result<()> {
        self.inner.step()?;
        let pending = std::mem::take(&mut self.events.lock().unwrap().pending);
        for (c, result) in pending {
            match result {
                Ok(n) => c.complete(n),
                Err(error) => c.error(error),
            }
        }
        Ok(())
    }
    fn cancel(&self, completions: &[Completion]) -> turso_core::Result<()> {
        self.inner.cancel(completions)
    }
    fn drain_completions(&self, completions: &[Completion]) -> turso_core::Result<()> {
        self.inner.drain_completions(completions)
    }
    fn file_id(&self, path: &str) -> turso_core::Result<turso_core::io::FileId> {
        self.inner.file_id(path)
    }
}
struct ExportFile {
    inner: Arc<dyn File>,
    kind: Kind,
    events: Arc<Mutex<Events>>,
}
impl ExportFile {
    fn fail(&self, op: Op, completion: &Completion) -> turso_core::Result<bool> {
        match self.events.lock().unwrap().record(self.kind, op) {
            None => Ok(false),
            Some(Failure::Start) => Err(injected_error().into()),
            Some(Failure::Complete) => {
                completion.error(injected_error());
                Ok(true)
            }
            Some(Failure::Short) => {
                completion.complete(0);
                Ok(true)
            }
        }
    }
}
impl File for ExportFile {
    fn lock_file(&self, exclusive: bool) -> turso_core::Result<()> {
        self.inner.lock_file(exclusive)
    }
    fn unlock_file(&self) -> turso_core::Result<()> {
        self.inner.unlock_file()
    }
    fn pread(&self, pos: u64, c: Completion) -> turso_core::Result<Completion> {
        self.inner.pread(pos, c)
    }
    fn pwrite(
        &self,
        pos: u64,
        buffer: Arc<Buffer>,
        c: Completion,
    ) -> turso_core::Result<Completion> {
        if self.fail(Op::Write, &c)? {
            return Ok(c);
        }
        if self.events.lock().unwrap().defer_writes {
            let events = self.events.clone();
            let deferred = c.clone();
            drop(self.inner.pwrite(
                pos,
                buffer,
                Completion::new_write(move |result| {
                    events
                        .lock()
                        .unwrap()
                        .pending
                        .push((deferred.clone(), result));
                }),
            )?);
            return Ok(c);
        }
        self.inner.pwrite(pos, buffer, c)
    }
    fn sync(&self, c: Completion, kind: FileSyncType) -> turso_core::Result<Completion> {
        if self.fail(Op::Sync, &c)? {
            return Ok(c);
        }
        self.inner.sync(c, kind)
    }
    fn truncate(&self, len: u64, c: Completion) -> turso_core::Result<Completion> {
        if self.fail(Op::Truncate, &c)? {
            return Ok(c);
        }
        self.inner.truncate(len, c)
    }
    fn size(&self) -> turso_core::Result<u64> {
        self.inner.size()
    }
}
fn injected_error() -> CompletionError {
    CompletionError::IOError(std::io::ErrorKind::StorageFull, "export fault")
}

struct RegisteredIo(String);
impl RegisteredIo {
    fn new(io: Arc<dyn IO>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let name = format!(
            "export-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        );
        turso_core::io::register_io(&name, io).unwrap();
        Self(name)
    }
    fn sql(&self, path: &Path) -> String {
        format!(
            "VACUUM INTO 'file:{}?vfs={}'",
            path.to_str().unwrap().replace('\'', "''"),
            self.0
        )
    }
}
impl Drop for RegisteredIo {
    fn drop(&mut self) {
        assert!(turso_core::io::unregister_io(&self.0));
    }
}

#[test]
fn export_rejects_unknown_destination_vfs_including_memory_uris() {
    let directory = ExportDirectory::new();
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(42)")
        .unwrap();
    for path in [directory.file("unknown.db"), PathBuf::from(":memory:")] {
        let sql = format!(
            "VACUUM INTO 'file:{}?vfs=mako_export_unknown_vfs'",
            path.display()
        );
        let error = conn.execute(sql).unwrap_err();
        assert!(error.to_string().contains("no such VFS"), "{error:?}");
        assert!(conn.get_auto_commit());
    }
    assert!(!directory.file("unknown.db").exists());
    assert_eq!(integers(&conn, "SELECT v FROM t"), [vec![42]]);
}

#[test]
fn export_uses_registered_destination_io_and_syncs_main_and_wal() {
    let directory = ExportDirectory::new();
    let path = directory.file("selected.db");
    let events = Arc::new(Mutex::new(Events::default()));
    let io = RegisteredIo::new(Arc::new(ExportIo {
        inner: Arc::new(turso_core::io::PlatformIO::new().unwrap()),
        path: path.to_str().unwrap().to_owned(),
        events: events.clone(),
    }));
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(42)")
        .unwrap();
    conn.execute(io.sql(&path)).unwrap();
    for kind in [Kind::Main, Kind::Wal] {
        for op in [Op::Open, Op::Write, Op::Sync] {
            assert!(
                events
                    .lock()
                    .unwrap()
                    .counts
                    .get(&(kind, op))
                    .copied()
                    .unwrap_or(0)
                    > 0,
                "missing {kind:?} {op:?}"
            );
        }
    }
    assert_eq!(
        rows(&open_export(&path), "SELECT v FROM t"),
        [vec![json!(42)]]
    );
    sqlite_check(
        &path,
        "PRAGMA integrity_check",
        json!([{"integrity_check":"ok"}]),
    );
}

#[test]
fn export_rejects_nonempty_file_in_selected_backend() {
    let directory = ExportDirectory::new();
    let path = directory.file("only-in-io.db");
    let io: Arc<dyn IO> = Arc::new(turso_core::MemoryIO::new());
    let open = || {
        turso_core::Database::open_file(
            io.clone(),
            path.to_str().unwrap(),
            Arc::new(turso_sqlite::SqliteDialect),
        )
        .unwrap()
    };
    let target = open();
    let connection = target
        .connect(turso_core::ConnectOpts::new(
            turso_core::SessionRole::Superuser,
        ))
        .unwrap();
    connection
        .execute("CREATE TABLE protected(v); INSERT INTO protected VALUES(99)")
        .unwrap();
    drop(connection);
    drop(target);
    assert!(!path.exists());
    let registered = RegisteredIo::new(io.clone());
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(42)")
        .unwrap();
    let error = conn.execute(registered.sql(&path)).unwrap_err();
    assert!(
        error.to_string().contains("output file already exists"),
        "{error:?}"
    );
    assert!(!path.exists());
    assert!(conn.get_auto_commit());
    let target = open();
    let connection = target
        .connect(turso_core::ConnectOpts::new(
            turso_core::SessionRole::Superuser,
        ))
        .unwrap();
    assert_eq!(
        rows(&connection, "SELECT v FROM protected"),
        [vec![json!(99)]]
    );
    assert_eq!(
        rows(
            &connection,
            "SELECT count(*) FROM sqlite_schema WHERE name='t'"
        ),
        [vec![json!(0)]]
    );
}

#[test]
fn export_drives_the_selected_backends_pending_io() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let directory = ExportDirectory::new();
    let path = directory.file("deferred.db");
    let events = Arc::new(Mutex::new(Events {
        defer_writes: true,
        ..Default::default()
    }));
    let io = Arc::new(ExportIo {
        inner: Arc::new(turso_core::io::PlatformIO::new().unwrap()),
        path: path.to_str().unwrap().to_owned(),
        events,
    });
    let registered = RegisteredIo::new(io.clone());
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(42); CREATE INDEX i ON t(v)")
        .unwrap();
    let sql = registered.sql(&path);
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        tx.send(conn.execute(sql)).unwrap();
    });
    let first = rx.recv_timeout(Duration::from_secs(1));
    let stalled = first.is_err();
    let result = first
        .or_else(|_| {
            // Rescue an undriven target so the failing regression can join its worker.
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                io.step().unwrap();
                if let Ok(result) = rx.recv_timeout(Duration::from_millis(1)) {
                    break Ok(result);
                }
                assert!(
                    Instant::now() < deadline,
                    "export did not finish after driving destination IO"
                );
            }
        })
        .unwrap_or_else(|_: mpsc::RecvTimeoutError| unreachable!());
    worker.join().unwrap();
    result.unwrap();
    assert!(
        !stalled,
        "export required an external caller to drive destination IO"
    );
    assert_eq!(
        rows(&open_export(&path), "SELECT v FROM t"),
        [vec![json!(42)]]
    );
}

#[test]
fn export_selected_backend_does_not_reuse_an_unrelated_host_file() {
    let directory = ExportDirectory::new();
    let path = directory.file("different-backends.db");
    let host = turso_core::Database::open_file(
        Arc::new(turso_core::io::PlatformIO::new().unwrap()),
        path.to_str().unwrap(),
        Arc::new(turso_sqlite::SqliteDialect),
    )
    .unwrap();
    let host_conn = host
        .connect(turso_core::ConnectOpts::new(
            turso_core::SessionRole::Superuser,
        ))
        .unwrap();
    host_conn
        .execute("CREATE TABLE protected(v); INSERT INTO protected VALUES(99)")
        .unwrap();
    let io: Arc<dyn IO> = Arc::new(turso_core::MemoryIO::new());
    let registered = RegisteredIo::new(io.clone());
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(42)")
        .unwrap();
    conn.execute(registered.sql(&path)).unwrap();
    let exported = turso_core::Database::open_file(
        io,
        path.to_str().unwrap(),
        Arc::new(turso_sqlite::SqliteDialect),
    )
    .unwrap();
    let exported = exported
        .connect(turso_core::ConnectOpts::new(
            turso_core::SessionRole::Superuser,
        ))
        .unwrap();
    assert_eq!(rows(&exported, "SELECT v FROM t"), [vec![json!(42)]]);
    assert_eq!(
        rows(&host_conn, "SELECT v FROM protected"),
        [vec![json!(99)]]
    );
    assert_eq!(
        rows(
            &host_conn,
            "SELECT count(*) FROM sqlite_schema WHERE name='t'"
        ),
        [vec![json!(0)]]
    );
}

#[test]
fn export_io_errors_do_not_report_success_and_source_can_export_again() {
    let faults = [
        (Kind::Main, Op::Open, 1),
        (Kind::Wal, Op::Open, 1),
        (Kind::Main, Op::Write, 1),
        (Kind::Main, Op::Write, 2),
        (Kind::Wal, Op::Write, 1),
        (Kind::Wal, Op::Write, 2),
        (Kind::Main, Op::Sync, 1),
        (Kind::Main, Op::Sync, 2),
        (Kind::Wal, Op::Sync, 1),
        (Kind::Wal, Op::Sync, 2),
        (Kind::Wal, Op::Truncate, 1),
    ];
    for (kind, op, occurrence) in faults {
        for failure in [Failure::Start, Failure::Complete, Failure::Short] {
            if matches!(failure, Failure::Short) && op != Op::Write
                || op == Op::Open && !matches!(failure, Failure::Start)
            {
                continue;
            }
            let label = format!("{kind:?}-{op:?}-{occurrence}-{failure:?}");
            eprintln!("export fault {label}");
            let directory = ExportDirectory::new();
            let path = directory.file("failed.db");
            let events = Arc::new(Mutex::new(Events {
                fault: Some((kind, op, occurrence, failure)),
                ..Default::default()
            }));
            let io = RegisteredIo::new(Arc::new(ExportIo {
                inner: Arc::new(turso_core::io::PlatformIO::new().unwrap()),
                path: path.to_str().unwrap().to_owned(),
                events: events.clone(),
            }));
            let (_, db) = database();
            let conn = db.connect().unwrap();
            conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(42); CREATE INDEX i ON t(v)")
                .unwrap();
            let result = conn.execute(io.sql(&path));
            assert!(
                events.lock().unwrap().fired,
                "{label}: injection not reached"
            );
            assert!(
                result.is_err(),
                "{label}: incomplete export reported success"
            );
            assert!(conn.get_auto_commit(), "{label}");
            assert_eq!(integers(&conn, "SELECT v FROM t"), [vec![42]], "{label}");
            conn.execute("INSERT INTO t VALUES(43)").unwrap();
            let fresh = directory.file("fresh.db");
            conn.execute(export_sql(&fresh)).unwrap();
            assert_eq!(
                rows(&open_export(&fresh), "SELECT sum(v) FROM t"),
                [vec![json!(85)]],
                "{label}"
            );
            sqlite_check(
                &fresh,
                "PRAGMA integrity_check",
                json!([{"integrity_check":"ok"}]),
            );
        }
    }
}
