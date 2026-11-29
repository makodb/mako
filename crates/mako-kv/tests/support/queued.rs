use super::*;
use mako_kv::queued::{QueuedSession, Ticket};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

pub(super) struct Gate {
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
}
struct Control {
    entered: mpsc::Receiver<()>,
    release: mpsc::SyncSender<()>,
}
impl Gate {
    pub(super) fn wait(self) {
        self.entered.send(()).unwrap();
        self.release
            .recv_timeout(Duration::from_secs(5))
            .expect("test gate release deadline");
    }
}
impl Control {
    fn entered(&self) {
        self.entered
            .recv_timeout(Duration::from_secs(3))
            .expect("test gate entry deadline");
    }
    fn release(self) {
        drop(self);
    }
}
impl Drop for Control {
    fn drop(&mut self) {
        let _ = self.release.try_send(());
    }
}
fn gate() -> (Gate, Control) {
    let (entered, waited) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    (
        Gate {
            entered,
            release: released,
        },
        Control {
            entered: waited,
            release,
        },
    )
}
fn start(model: &Model) -> QueuedSession {
    let (owner, started) =
        QueuedSession::begin(Arc::new(model.clone()), Limits::default()).unwrap();
    assert_eq!(Some(started.wait().unwrap()), owner.transaction_id());
    owner
}

#[test]
fn retained_completion_yields_once_and_moves_cursor_into_a_read_only_owner() {
    use mako_kv::{queued::QueuedReader, staged::PageLimits};
    let model = Model::default();
    model.seed(1, b"a", b"base-a");
    model.seed(1, b"b", b"base-b");
    let mut owner = start(&model);
    ready(owner.put(1, b"c".to_vec(), b"own-c".to_vec()).unwrap()).unwrap();
    let mut cursor = Some(
        ready(
            owner
                .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
                .unwrap(),
        )
        .unwrap(),
    );
    let (saved, first) = ready(
        owner
            .page(
                &mut cursor,
                PageLimits {
                    rows: 1,
                    bytes: 1024,
                },
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(first.unwrap().rows[0].key, b"a");
    let (pause, control) = gate();
    model.0.lock().unwrap().export_gate = Some(pause);
    let mut ticket = owner.commit_retaining().unwrap();
    control.entered();
    for _ in 0..100 {
        assert!(ticket.try_poll().is_pending());
    }
    assert_eq!(model.0.lock().unwrap().exports, 1);
    control.release();
    let completion = ready(ticket).unwrap();
    completion.result.unwrap();
    assert_eq!(completion.outcome, Some(Outcome::Commit));
    let mut reader = QueuedReader::new(completion.reader.unwrap()).unwrap();
    assert_eq!(Some(reader.transaction_id()), owner.transaction_id());
    drop(owner);
    model.seed(1, b"b", b"later");
    cursor = Some(saved);
    let (saved, refused) = ready(
        reader
            .page(&mut cursor, PageLimits { rows: 2, bytes: 1 })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(refused.err().unwrap().kind(), ErrorKind::Incomplete);
    cursor = Some(saved);
    let (_, page) = ready(reader.page(&mut cursor, PageLimits::default()).unwrap()).unwrap();
    let page = page.unwrap();
    assert!(page.done);
    assert_eq!(
        page.rows
            .into_iter()
            .map(|row| row.value)
            .collect::<Vec<_>>(),
        [b"base-b".to_vec(), b"own-c".to_vec()]
    );
    drop(reader);
    let state = model.0.lock().unwrap();
    assert_eq!(
        (state.commits, state.aborts, state.dropped_views),
        (1, 0, 1)
    );
}

#[test]
fn abandoned_retained_completion_ticket_keeps_commit_and_releases_reader() {
    let model = Model::default();
    let mut owner = start(&model);
    ready(owner.put(1, b"a".to_vec(), b"committed".to_vec()).unwrap()).unwrap();
    let (pause, control) = gate();
    model.0.lock().unwrap().export_gate = Some(pause);
    let ticket = owner.commit_retaining().unwrap();
    control.entered();
    drop(ticket);
    control.release();
    drop(owner);
    assert_eq!(model.rows()[&(1, b"a".to_vec())], b"committed");
    let state = model.0.lock().unwrap();
    assert_eq!(
        (state.commits, state.aborts, state.dropped_views),
        (1, 0, 1)
    );
}

#[test]
fn retained_queue_refusal_restores_cursor_and_reader_panic_is_not_unknown_commit() {
    use mako_kv::queued::QueuedReader;
    let model = Model::default();
    model.seed(1, b"a", b"base");
    let completion = model.session().commit_retaining();
    completion.result.unwrap();
    let mut reader = QueuedReader::new(completion.reader.unwrap()).unwrap();
    let mut cursor = Some(
        ready(
            reader
                .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
                .unwrap(),
        )
        .unwrap(),
    );
    let (pause, control) = gate();
    model.0.lock().unwrap().read_gate = Some(pause);
    let running = reader.get(1, b"a".to_vec()).unwrap();
    control.entered();
    let queued = reader.get(1, b"a".to_vec()).unwrap();
    assert_eq!(
        reader
            .page(&mut cursor, Default::default())
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Busy
    );
    assert!(cursor.is_some());
    control.release();
    ready(running).unwrap();
    ready(queued).unwrap();
    model.0.lock().unwrap().panic_read = true;
    let error = ready(reader.get(1, b"a".to_vec()).unwrap()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::IOError);
    assert_eq!(error.transaction_id(), Some(reader.transaction_id()));
    drop(reader);
    let state = model.0.lock().unwrap();
    assert_eq!(
        (state.commits, state.aborts, state.dropped_views),
        (1, 0, 1)
    );
}
fn ready<T>(mut ticket: Ticket<T>) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Poll::Ready(result) = ticket.try_poll() {
            return result;
        }
        assert!(Instant::now() < deadline, "queued operation deadline");
        std::thread::sleep(Duration::from_millis(1));
    }
}
struct Wakes(AtomicUsize);
impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn repeated_future_polls_wait_for_one_operation_and_wake_on_completion() {
    let model = Model::default();
    model.seed(1, b"a", b"value");
    let mut owner = start(&model);
    let (pause, control) = gate();
    model.0.lock().unwrap().read_gate = Some(pause);
    let mut ticket = owner.get(1, b"a".to_vec()).unwrap();
    control.entered();
    let calls = Arc::new(Wakes(AtomicUsize::new(0)));
    let waker = Waker::from(calls.clone());
    let mut cx = Context::from_waker(&waker);
    let identity = ticket.operation_id();
    for _ in 0..100 {
        assert!(Pin::new(&mut ticket).poll(&mut cx).is_pending());
        assert_eq!(ticket.operation_id(), identity);
    }
    assert_eq!(model.0.lock().unwrap().reads, 1);
    control.release();
    let deadline = Instant::now() + Duration::from_secs(3);
    while calls.0.load(Ordering::SeqCst) == 0 {
        assert!(
            Instant::now() < deadline,
            "completion did not wake its task"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        matches!(Pin::new(&mut ticket).poll(&mut cx),Poll::Ready(Ok(Some(value))) if value==b"value")
    );
    assert!(
        matches!(ticket.try_poll(),Poll::Ready(Err(error)) if error.kind()==ErrorKind::InvalidArgument)
    );
    assert_eq!(model.0.lock().unwrap().reads, 1);
    ready(owner.rollback().unwrap()).unwrap();
}

#[test]
fn queue_refusal_restores_cursor_and_does_not_queue_a_write_or_completion() {
    let model = Model::default();
    model.seed(1, b"a", b"value");
    let mut owner = start(&model);
    let mut cursor = Some(
        ready(
            owner
                .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
                .unwrap(),
        )
        .unwrap(),
    );
    let (pause, control) = gate();
    model.0.lock().unwrap().read_gate = Some(pause);
    let executing = owner.get(1, b"a".to_vec()).unwrap();
    control.entered();
    let queued = owner.get(1, b"a".to_vec()).unwrap();
    assert_eq!(
        owner
            .page(&mut cursor, Default::default())
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Busy
    );
    assert!(cursor.is_some());
    assert_eq!(
        owner
            .put(1, b"rejected".to_vec(), b"never queued".to_vec())
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Busy
    );
    assert!(owner.write_generation() > 0);
    assert_eq!(owner.commit().err().unwrap().kind(), ErrorKind::Busy);
    control.release();
    ready(executing).unwrap();
    ready(queued).unwrap();
    let page = owner.page(&mut cursor, Default::default()).unwrap();
    assert!(cursor.is_none());
    let (_, page) = ready(page).unwrap();
    let page = page.unwrap();
    assert!(page.done);
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].key, b"a");
    ready(owner.commit().unwrap()).unwrap();
    let state = model.0.lock().unwrap();
    assert_eq!((state.staged, state.commits, state.aborts), (0, 1, 0));
}

#[test]
fn capture_identity_precedes_completion_and_failed_start_never_recaptures() {
    let model = Model::default();
    let (pause, control) = gate();
    {
        let mut state = model.0.lock().unwrap();
        state.capture_gate = Some(pause);
        state.capture_failure = Some(Error::new(ErrorKind::Busy, "capture refused"));
        state.lose_abort = true;
    }
    let (mut owner, mut started) =
        QueuedSession::begin(Arc::new(model.clone()), Limits::default()).unwrap();
    control.entered();
    let id = owner.transaction_id().expect("published before capture");
    assert_eq!(started.transaction_id(), Some(id));
    assert!(started.try_poll().is_pending());
    control.release();
    let error = ready(started).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    let error = ready(owner.get(1, b"a".to_vec()).unwrap()).unwrap_err();
    assert_eq!(error.transaction_id(), Some(id));
    ready(owner.rollback().unwrap()).unwrap_err();
    let state = model.0.lock().unwrap();
    assert_eq!(
        (state.sequence, state.captures, state.aborts, state.reads),
        (1, 1, 1, 0)
    );
}

#[test]
fn queued_savepoint_rollback_and_page_budget_retry_preserve_the_same_attempt() {
    use mako_kv::staged::PageLimits;
    let model = Model::default();
    let mut owner = start(&model);
    ready(owner.put(1, b"a".to_vec(), b"earlier".to_vec()).unwrap()).unwrap();
    let mark = ready(owner.savepoint().unwrap()).unwrap();
    ready(
        owner
            .put(2, b"index".to_vec(), b"discard".to_vec())
            .unwrap(),
    )
    .unwrap();
    ready(owner.rollback_to(mark).unwrap()).unwrap();
    ready(owner.release(mark).unwrap()).unwrap();
    let id = owner.transaction_id();
    let mut cursor = Some(
        ready(
            owner
                .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
                .unwrap(),
        )
        .unwrap(),
    );
    let (returned, page) = ready(
        owner
            .page(&mut cursor, PageLimits { rows: 1, bytes: 1 })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(page.err().unwrap().kind(), ErrorKind::Incomplete);
    cursor = Some(returned);
    let (_, page) = ready(owner.page(&mut cursor, PageLimits::default()).unwrap()).unwrap();
    let page = page.unwrap();
    assert_eq!(page.rows[0].value, b"earlier");
    assert!(page.done);
    assert_eq!(owner.transaction_id(), id);
    ready(owner.commit().unwrap()).unwrap();
    assert_eq!(model.rows().len(), 1);
}

#[test]
fn unknown_commit_is_resolved_without_replaying_or_overwriting_the_decision() {
    let model = Model::default();
    let mut owner = start(&model);
    ready(owner.put(1, b"a".to_vec(), b"committed".to_vec()).unwrap()).unwrap();
    model.0.lock().unwrap().lose_commit = true;
    let commit = owner.commit().unwrap();
    assert!(owner.rollback().is_err());
    assert!(owner.put(1, b"a".to_vec(), b"replay".to_vec()).is_err());
    let error = ready(commit).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), owner.transaction_id());
    assert_eq!(owner.resolve().unwrap(), Outcome::Commit);
    drop(owner);
    let state = model.0.lock().unwrap();
    assert_eq!((state.staged, state.commits, state.aborts), (1, 1, 0));
}

#[test]
fn dropping_tickets_and_owner_aborts_private_effects_but_keeps_submitted_commit() {
    for commit in [false, true] {
        let model = Model::default();
        let mut owner = start(&model);
        drop(owner.put(1, b"a".to_vec(), b"value".to_vec()).unwrap());
        // Synchronize without resubmitting the discarded write ticket.
        // The bounded queue may still hold that write until the owner picks it up.
        let deadline = Instant::now() + Duration::from_secs(3);
        let read = loop {
            match owner.get(1, b"a".to_vec()) {
                Ok(ticket) => break ticket,
                Err(error) if error.kind() == ErrorKind::Busy => {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
                Err(error) => panic!("{error}"),
            }
        };
        assert_eq!(ready(read).unwrap(), Some(b"value".to_vec()));
        if commit {
            drop(owner.commit().unwrap());
        }
        drop(owner);
        let state = model.0.lock().unwrap();
        assert_eq!(
            (state.staged, state.commits, state.aborts),
            if commit { (1, 1, 0) } else { (0, 0, 1) }
        );
        assert_eq!(state.rows.len(), usize::from(commit));
    }
}

#[test]
fn worker_unwind_wakes_pending_ticket_and_retains_its_identity() {
    let model = Model::default();
    let mut owner = start(&model);
    let (pause, control) = gate();
    {
        let mut state = model.0.lock().unwrap();
        state.read_gate = Some(pause);
        state.panic_read = true;
    }
    let mut ticket = owner.get(1, b"a".to_vec()).unwrap();
    control.entered();
    let calls = Arc::new(Wakes(AtomicUsize::new(0)));
    let waker = Waker::from(calls.clone());
    assert!(Pin::new(&mut ticket)
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    control.release();
    let error = ready(ticket).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), owner.transaction_id());
    drop(owner);
    assert_eq!(calls.0.load(Ordering::SeqCst), 1);
    assert_eq!(model.0.lock().unwrap().aborts, 1);
}
