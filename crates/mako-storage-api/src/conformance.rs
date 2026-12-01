//! The same semantic scenarios run against model and native engines. These
//! test the trusted storage contract separately from distributed protocol proofs.
use super::*;
use std::ops::Bound::Unbounded;
mod catalog_views;
pub mod catalog_aliases;
pub use catalog_views::{bounded_catalog_views, catalog_view_capacity};

fn table(db: &Database) -> Table {
    Session::new(db)
        .create_table(TableConfig::default())
        .unwrap()
}
fn commit(mut p: SessionParticipant<'_>) -> CommitTime {
    p.lock().unwrap();
    let timestamp = p.timestamp().unwrap();
    p.validate().unwrap();
    p.install(timestamp).unwrap();
    p.finish(true).unwrap();
    CommitTime::new(
        timestamp,
        sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
    )
}
fn read(db: &Database, t: &Table, key: &[u8]) -> VersionedValue {
    let mut w = Session::new(db);
    let mut p = w.begin_participant(0).unwrap();
    let v = p.get(t, key).unwrap();
    p.finish(false).unwrap();
    v
}

pub fn private_writes_and_ordered_scans(db: &Database) {
    let t = table(db);
    let mut w = Session::new(db);
    let mut p = w.begin_participant(0).unwrap();
    for k in [b"z".as_slice(), b"\0", b"a"] {
        assert!(p.mutate(&t, 1, Mutation::Insert, k, k, false).unwrap());
    }
    assert!(!p
        .mutate(&t, 1, Mutation::Insert, b"a", b"changed", false)
        .unwrap());
    assert_eq!(
        p.get(&t, b"a").unwrap().value.as_deref(),
        Some(b"a".as_slice())
    );
    let forward = p.scan(&t, Unbounded, Unbounded, false, 10).unwrap();
    assert_eq!(
        forward
            .rows
            .iter()
            .map(|r| r.key.as_slice())
            .collect::<Vec<_>>(),
        vec![b"\0".as_slice(), b"a", b"z"]
    );
    assert_eq!(
        p.scan(&t, Unbounded, Unbounded, true, 1).unwrap().rows[0].key,
        b"z"
    );
    p.finish(false).unwrap();
    assert!(read(db, &t, b"a").value.is_none());
}

pub fn absence_and_range_dependencies(db: &Database) {
    let t = table(db);
    let mut a = Session::new(db);
    let mut b = Session::new(db);
    let mut absent = a.begin_participant(0).unwrap();
    assert!(absent.get(&t, b"missing").unwrap().value.is_none());
    let mut writer = b.begin_participant(0).unwrap();
    writer
        .mutate(&t, 1, Mutation::Put, b"missing", b"v", false)
        .unwrap();
    commit(writer);
    assert!(absent.validate().is_err());
    absent.finish(false).unwrap();
    let mut scan = a.begin_participant(0).unwrap();
    scan.scan(&t, Unbounded, Unbounded, false, 10).unwrap();
    let mut writer = b.begin_participant(0).unwrap();
    writer
        .mutate(&t, 1, Mutation::Put, b"phantom", b"v", false)
        .unwrap();
    commit(writer);
    assert!(scan.validate().is_err());
    scan.finish(false).unwrap();
}

pub fn global_lock_barrier_rejects_write_skew(db: &Database) {
    let t = table(db);
    let mut a = Session::new(db);
    let mut b = Session::new(db);
    let mut first = a.begin_participant(0).unwrap();
    let mut second = b.begin_participant(0).unwrap();
    first.get(&t, b"x").unwrap();
    second.get(&t, b"y").unwrap();
    first
        .mutate(&t, 1, Mutation::Put, b"y", b"1", false)
        .unwrap();
    second
        .mutate(&t, 1, Mutation::Put, b"x", b"1", false)
        .unwrap();
    first.lock().unwrap();
    second.lock().unwrap();
    let one = first.validate();
    let two = second.validate();
    assert!(
        one.is_err() || two.is_err(),
        "write skew passed the global lock barrier"
    );
    first.finish(false).unwrap();
    second.finish(false).unwrap();
}

pub fn prepare_is_private_frozen_and_retained(db: &Database) {
    let t = table(db);
    let mut a = Session::new(db);
    let mut b = Session::new(db);
    let mut p = a.begin_participant(0).unwrap();
    p.mutate(&t, 1, Mutation::Put, b"key", b"value", false)
        .unwrap();
    p.lock().unwrap();
    let timestamp = p.timestamp().unwrap();
    p.validate().unwrap();
    let rows = p
        .prepared_rows(CommitTime::new(
            timestamp,
            sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
        ))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value.as_deref(), Some(b"value".as_slice()));
    p.retain();
    let mut other = b.begin_participant(0).unwrap();
    match other.get(&t, b"key") {
        Ok(v) => assert!(v.value.is_none(), "Prepare published data"),
        Err(e) => assert_eq!(e.kind, ErrorKind::Conflict),
    }
    other.finish(false).unwrap();
    let mut p = a.resume_participant().unwrap();
    assert_eq!(
        p.prepared_rows(CommitTime::new(
            timestamp,
            sto_core::clock::distributed::DistributedTerm::new(0).unwrap()
        ))
        .unwrap(),
        rows
    );
    p.install(timestamp).unwrap();
    p.finish(true).unwrap();
    assert_eq!(
        read(db, &t, b"key").value.as_deref(),
        Some(b"value".as_slice())
    );
}

pub fn replay_preserves_tombstones_and_versions(db: &Database) {
    let t = table(db);
    let mut w = Session::new(db);
    w.replay(&t, b"key", Some(b"old"), time(10)).unwrap();
    w.replay(&t, b"key", None, time(20)).unwrap();
    for _ in 0..3 {
        w.replay(&t, b"key", Some(b"old"), time(10)).unwrap();
        w.replay(&t, b"key", None, time(20)).unwrap();
    }
    let absent = read(db, &t, b"key");
    assert_eq!(absent.value, None);
    assert_eq!(absent.commit_time, time(20));
    w.replay(&t, b"key", Some(b"new"), time(30)).unwrap();
    assert_eq!(
        read(db, &t, b"key").value.as_deref(),
        Some(b"new".as_slice())
    );
}

pub fn run(db: &Database) {
    private_writes_and_ordered_scans(db);
    absence_and_range_dependencies(db);
    global_lock_barrier_rejects_write_skew(db);
    prepare_is_private_frozen_and_retained(db);
    replay_preserves_tombstones_and_versions(db);
    checkpoint_keeps_committed_state_behind_prepare(db);
    replay_orders_all_hlc_fields_independently_of_epoch(db);
}

pub fn checkpoint_keeps_committed_state_behind_prepare(db: &Database) {
    let t = table(db);
    let mut exporter = Session::new(db);
    exporter
        .replay(&t, b"key", Some(b"committed"), time(10))
        .unwrap();
    exporter.replay(&t, b"deleted", None, time(20)).unwrap();
    let mut owner = Session::new(db);
    let mut prepared = owner.begin_participant(0).unwrap();
    prepared
        .mutate(&t, 1, Mutation::Put, b"key", b"private", false)
        .unwrap();
    prepared
        .mutate(&t, 1, Mutation::Put, b"new", b"private", false)
        .unwrap();
    prepared.lock().unwrap();
    let timestamp = prepared.timestamp().unwrap();
    prepared.validate().unwrap();
    prepared
        .prepared_rows(CommitTime::new(
            timestamp,
            sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
        ))
        .unwrap();
    prepared.retain();
    // No installation occurs while this cut is exported. Prepared protection
    // stays live; snapshot traversal must neither wait for it nor expose intent.
    let mut rows = Vec::new();
    let mut after = None;
    loop {
        let t = t.clone();
        let cursor = after.clone();
        let page = exporter
            .call(move |w| w.checkpoint_page(&t, cursor.as_deref(), 1))
            .unwrap();
        if let Some(last) = page.rows.last() {
            assert!(after.as_ref().is_none_or(|a| a < &last.key));
            after = Some(last.key.clone());
        }
        assert!(page.end || !page.rows.is_empty());
        rows.extend(page.rows);
        if page.end {
            break;
        }
    }
    let deleted = rows.iter().find(|r| r.key == b"deleted").unwrap();
    assert_eq!(
        (deleted.value.as_ref(), deleted.commit_time),
        (None, time(20))
    );
    let key = rows.iter().find(|r| r.key == b"key").unwrap();
    assert_eq!(
        (key.value.as_deref(), key.commit_time),
        (Some(b"committed".as_slice()), time(10))
    );
    assert!(rows
        .iter()
        .all(|r| r.value.as_deref() != Some(b"private".as_slice())));
    owner.resume_participant().unwrap().finish(false).unwrap();
}

/// Optional retained-view capability. Call only for an adapter that implements
/// capture/check; the base conformance suite does not assume this capability.
pub fn retained_read_view_survives_later_writes(db: &Database) {
    let first = table(db);
    let second = table(db);
    let mut owner = Session::new(db);
    let mut other = Session::new(db);
    let mut reader = owner.begin_participant(0).unwrap();
    assert!(reader.check_read_view().is_err());
    assert!(reader.seal_read_view().is_err());
    reader.capture_read_view().unwrap();
    assert!(reader.check_read_view().unwrap().is_current());
    assert!(reader.get(&first, b"absent").unwrap().value.is_none());

    let mut writer = other.begin_participant(0).unwrap();
    writer
        .mutate(&second, 2, Mutation::Put, b"unread", b"new", false)
        .unwrap();
    writer.lock().unwrap();
    let pending = reader.check_read_view().unwrap();
    assert!(pending.writers > 0);
    assert!(!pending.is_current());
    let timestamp = writer.timestamp().unwrap();
    writer.validate().unwrap();
    writer.install(timestamp).unwrap();
    writer.finish(true).unwrap();

    let changed = reader.check_read_view().unwrap();
    assert_eq!(changed.writers, 0);
    assert_ne!(changed.captured_generation, changed.current_generation);
    assert!(!changed.is_current());
    // Repeated capture cannot silently replace this attempt's old snapshot.
    reader.capture_read_view().unwrap();
    assert!(!reader.check_read_view().unwrap().is_current());
    assert!(reader.get(&second, b"unread").unwrap().value.is_none());
    assert!(reader
        .scan(&second, Unbounded, Unbounded, false, 2)
        .unwrap()
        .rows
        .is_empty());
    reader.seal_read_view().unwrap();
    assert!(
        reader.get(&first, b"absent").is_err(),
        "sealed views cannot execute"
    );
    reader.lock().unwrap();
    let timestamp = reader.timestamp().unwrap();
    reader.validate().unwrap();
    assert!(reader
        .prepared_rows(sto_core::clock::distributed::CommitTime::new(
            timestamp,
            sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
        ))
        .unwrap()
        .is_empty());
    reader.install(timestamp).unwrap();
    assert_eq!(reader.finish(true).unwrap().disposition, 1);

    let mut fresh = owner.begin_participant(0).unwrap();
    fresh.capture_read_view().unwrap();
    assert!(fresh.check_read_view().unwrap().is_current());
    assert_eq!(
        fresh.get(&second, b"unread").unwrap().value,
        Some(b"new".to_vec())
    );
    fresh
        .mutate(&first, 1, Mutation::Put, b"private", b"value", false)
        .unwrap();
    assert!(fresh.check_read_view().is_err());
    assert!(
        fresh.seal_read_view().is_err(),
        "private writes cannot finish read-only"
    );
    fresh.finish(false).unwrap();
    assert!(read(db, &first, b"private").value.is_none());
}

/// Separate physical captures retain their own bases and never replace an
/// existing participant or expose its private mutations.
pub fn independent_read_views_preserve_active_participants(db: &Database) {
    let t = table(db);
    let mut writer_owner = Session::new(db);
    let mut seed = writer_owner.begin_participant(0).unwrap();
    seed.mutate(&t, 1, Mutation::Put, b"key", b"old", false).unwrap();
    commit(seed);
    let mut owner = Session::new(db);
    let mut participant = owner.begin_participant(0).unwrap();
    participant.capture_read_view().unwrap();
    let first = db.capture_read_view().unwrap();
    assert!(first.read_view_facts().unwrap().is_current());
    let mut writer = writer_owner.begin_participant(0).unwrap();
    writer.mutate(&t, 1, Mutation::Put, b"key", b"new", false).unwrap();
    commit(writer);
    let second = db.capture_read_view().unwrap();
    assert!(!first.read_view_facts().unwrap().is_current());
    assert!(second.read_view_facts().unwrap().is_current());
    assert_eq!(first.get(&t, b"key").unwrap().value.as_deref(), Some(b"old".as_slice()));
    assert_eq!(second.get(&t, b"key").unwrap().value.as_deref(), Some(b"new".as_slice()));
    assert_eq!(participant.get(&t, b"key").unwrap().value.as_deref(), Some(b"old".as_slice()));
    participant.mutate(&t, 1, Mutation::Put, b"private", b"hidden", false).unwrap();
    let third = db.capture_read_view().unwrap();
    assert_eq!(third.get(&t, b"private").unwrap().value, None);
    assert_eq!(participant.get(&t, b"private").unwrap().value.as_deref(), Some(b"hidden".as_slice()));
    participant.finish(false).unwrap();
    drop(owner);
    drop(writer_owner);
    for (view, expected) in [(first, b"old".as_slice()), (second, b"new"), (third, b"new")] {
        view.check_lifetime().unwrap();
        let rows = view.scan(&t, Unbounded, Unbounded, false, 8).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, b"key");
        assert_eq!(rows[0].value, expected);
    }
}

// Each worker is created and destroyed on its own OS thread. Masstree permits
// only one worker attachment per thread, including across database handles.
// Commands carry owned values; transaction borrows never cross a channel.
type Work = Box<dyn FnOnce(&mut Worker) + Send>;
struct Session {
    send: Option<std::sync::mpsc::Sender<Work>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Session {
    fn new(db: &Database) -> Self {
        let db = db.clone();
        let (send, recv) = std::sync::mpsc::channel::<Work>();
        let thread = std::thread::spawn(move || {
            let mut worker = db.worker().unwrap();
            for work in recv {
                work(&mut worker);
            }
            let _ = worker.abort();
        });
        Self {
            send: Some(send),
            thread: Some(thread),
        }
    }
    fn call<R: Send + 'static>(&self, f: impl FnOnce(&mut Worker) -> R + Send + 'static) -> R {
        let (send, recv) = std::sync::mpsc::sync_channel(1);
        self.send
            .as_ref()
            .unwrap()
            .send(Box::new(move |worker| {
                let _ = send.send(f(worker));
            }))
            .unwrap();
        recv.recv().unwrap()
    }
    fn create_table(&mut self, config: TableConfig) -> Result<Table> {
        self.call(move |w| w.create_table(config))
    }
    fn begin_participant(&mut self, term: u32) -> Result<SessionParticipant<'_>> {
        self.call(move |w| {
            w.begin_participant(term)?.retain();
            Ok(())
        })?;
        Ok(SessionParticipant {
            session: self,
            done: false,
        })
    }
    fn resume_participant(&mut self) -> Result<SessionParticipant<'_>> {
        Ok(SessionParticipant {
            session: self,
            done: false,
        })
    }
    fn replay(&mut self, t: &Table, k: &[u8], v: Option<&[u8]>, tt: CommitTime) -> Result<()> {
        let (t, k, v) = (t.clone(), k.to_vec(), v.map(Vec::from));
        self.call(move |w| w.replay(&t, &k, v.as_deref(), tt))
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.send.take();
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}
struct SessionParticipant<'a> {
    session: &'a Session,
    done: bool,
}
impl SessionParticipant<'_> {
    fn seal_read_view(&mut self) -> Result<()> {
        self.step(|p| p.seal_read_view())
    }
    fn capture_read_view(&mut self) -> Result<()> {
        self.step(|p| p.capture_read_view())
    }
    fn check_read_view(&mut self) -> Result<ReadViewCheck> {
        self.step(|p| p.check_read_view())
    }
    fn step<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Participant<'_>) -> R + Send + 'static,
    ) -> R {
        self.session.call(move |w| {
            let mut p = w.resume_participant().unwrap();
            let r = f(&mut p);
            p.retain();
            r
        })
    }
    fn get(&mut self, t: &Table, k: &[u8]) -> Result<VersionedValue> {
        let (t, k) = (t.clone(), k.to_vec());
        self.step(move |p| p.get(&t, &k))
    }
    fn mutate(
        &mut self,
        t: &Table,
        id: u16,
        m: Mutation,
        k: &[u8],
        v: &[u8],
        lock: bool,
    ) -> Result<bool> {
        let (t, k, v) = (t.clone(), k.to_vec(), v.to_vec());
        self.step(move |p| p.mutate(&t, id, m, &k, &v, lock))
    }
    fn scan(
        &mut self,
        t: &Table,
        lo: Bound<&[u8]>,
        hi: Bound<&[u8]>,
        rev: bool,
        limit: usize,
    ) -> Result<VersionedScan> {
        let t = t.clone();
        let lo = lo.map(Vec::from);
        let hi = hi.map(Vec::from);
        self.step(move |p| {
            p.scan(
                &t,
                lo.as_ref().map(Vec::as_slice),
                hi.as_ref().map(Vec::as_slice),
                rev,
                limit,
            )
        })
    }
    fn lock(&mut self) -> Result<()> {
        self.step(|p| p.lock())
    }
    fn timestamp(&mut self) -> Result<MakoTimestamp> {
        self.step(|p| p.timestamp())
    }
    fn validate(&mut self) -> Result<()> {
        self.step(|p| p.validate())
    }
    fn prepared_rows(&mut self, tt: CommitTime) -> Result<Vec<RedoRow>> {
        self.step(move |p| p.prepared_rows(tt))
    }
    fn install(&mut self, ts: MakoTimestamp) -> Result<()> {
        self.step(move |p| p.install(ts))
    }
    fn finish(mut self, committed: bool) -> Result<ParticipantReport> {
        self.done = true;
        self.session
            .call(move |w| w.resume_participant()?.finish(committed))
    }
    fn retain(mut self) {
        self.done = true;
    }
}
impl Drop for SessionParticipant<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.session.call(|w| w.abort()).unwrap();
        }
    }
}

fn time(p: u64) -> CommitTime {
    CommitTime::new(
        MakoTimestamp::new((1 << 52) + p, 711, 23).unwrap(),
        sto_core::clock::distributed::DistributedTerm::new(100).unwrap(),
    )
}

pub fn replay_orders_all_hlc_fields_independently_of_epoch(db: &Database) {
    use sto_core::clock::distributed::DistributedTerm;
    let table = table(db);
    let mut worker = Session::new(db);
    let timestamp = MakoTimestamp::new((1 << 54) + 91, 700, 20).unwrap();
    let older = CommitTime::new(timestamp, DistributedTerm::new(u32::MAX).unwrap());
    let by_origin = CommitTime::new(
        timestamp.with_origin(21).unwrap(),
        DistributedTerm::new(100).unwrap(),
    );
    let by_logical = CommitTime::new(
        timestamp.checked_successor(1).unwrap(),
        DistributedTerm::new(0).unwrap(),
    );
    for (time, value) in [
        (older, Some(b"one".as_slice())),
        (by_origin, Some(b"two".as_slice())),
        (by_logical, None),
    ] {
        worker.replay(&table, b"key", value, time).unwrap();
        let row = read(db, &table, b"key");
        assert_eq!(row.commit_time, time);
        assert_eq!(row.value.as_deref(), value);
    }
    // Replay the actual earlier version. Engines retaining HLC history reject
    // a different payload at that same timestamp as corruption.
    worker.replay(&table, b"key", Some(b"one"), older).unwrap();
    assert_eq!(read(db, &table, b"key").commit_time, by_logical);
    assert_eq!(read(db, &table, b"key").value, None);
    let mut p = worker.begin_participant(500).unwrap();
    assert_eq!(p.get(&table, b"key").unwrap().commit_time, by_logical);
    p.lock().unwrap();
    let next = p.timestamp().unwrap();
    assert!(next > by_logical.timestamp());
    p.validate().unwrap();
    let time = CommitTime::new(next, DistributedTerm::new(500).unwrap());
    p.prepared_rows(time).unwrap();
    p.install(next).unwrap();
    p.finish(true).unwrap();
}

#[cfg(test)]
mod tests {
    #[test]
    fn model_contract() {
        super::run(&crate::model::database());
    }
}
