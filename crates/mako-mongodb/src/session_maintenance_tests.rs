use super::*;
use crate::session::Id;

struct Maintenance {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Maintenance {
    fn start(engine: Arc<Engine>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || engine.maintain_sessions(&stopping).unwrap());
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Maintenance {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn id(value: u8) -> Id {
    Id::parse_at(
        &doc! {"id": bson::Binary {subtype: bson::spec::BinarySubtype::Uuid, bytes: vec![value; 16]}}.into(),
        "test",
    )
    .unwrap()
}

fn await_record(store: &Store, worker: &mut Worker, id: &Id, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        if store
            .read_transaction(worker, |tx| {
                tx.get("config", "system.sessions", &id.to_document().into())
            })
            .unwrap()
            .is_some()
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "session was not persisted in time"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn initial_session_refresh_does_not_wait_for_the_default_interval() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let engine = Engine::new(store.clone());
    let mut worker = store.attach_worker().unwrap();
    let session = id(71);
    engine
        .sessions
        .touch(&session, bson::DateTime::now())
        .unwrap();
    let _maintenance = Maintenance::start(engine);
    await_record(&store, &mut worker, &session, Duration::from_secs(3));
}

#[test]
fn delayed_session_refresh_does_not_add_an_interval_after_completion() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let engine = Engine::with_session_options(
        store.clone(),
        crate::session_options::Options {
            refresh_interval: Duration::from_secs(1),
            ..Default::default()
        },
    );
    let mut worker = store.attach_worker().unwrap();
    let first = id(72);
    let second = id(73);
    engine
        .sessions
        .touch(&first, bson::DateTime::now())
        .unwrap();
    // Pause the first cycle after persistence, while it inspects open cursors.
    // Releasing this guard during unwinding must precede joining maintenance.
    let paused = (
        engine.cursors.lock().unwrap(),
        Maintenance::start(engine.clone()),
    );
    await_record(&store, &mut worker, &first, Duration::from_secs(3));
    engine
        .sessions
        .touch(&second, bson::DateTime::now())
        .unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    drop(paused.0);
    await_record(&store, &mut worker, &second, Duration::from_millis(500));
    drop(paused.1);
}

#[test]
fn storage_backed_handshakes_advertise_configured_session_timeout() {
    for timeout in [0, 2, 30] {
        let directory = tempfile::tempdir().unwrap();
        let engine = Engine::with_session_options(
            Store::open(directory.path()).unwrap(),
            crate::session_options::Options {
                timeout_minutes: timeout,
                disable_refresh: true,
                maximum: 0,
                ..Default::default()
            },
        );
        let mut context = Context::new(engine).unwrap();
        for alias in ["hello", "isMaster", "ismaster"] {
            let reply = context.execute(&doc! {alias: 1, "$db": "admin"}, 1);
            assert_eq!(reply.get_i32("logicalSessionTimeoutMinutes"), Ok(timeout));
            let reply = context.execute(&doc! {alias: 1, "$db": "admin", "apiVersion": "2"}, 1);
            assert_eq!(reply.get_f64("ok"), Ok(0.0));
            assert!(!reply.contains_key("logicalSessionTimeoutMinutes"));
        }
        assert!(!context
            .execute(&doc! {"ping": 1, "$db": "admin"}, 1)
            .contains_key("logicalSessionTimeoutMinutes"));
    }
}
